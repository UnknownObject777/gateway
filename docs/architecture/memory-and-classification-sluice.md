# 双层分级记忆、并行黑板与密级单向水闸契约（`memory-and-classification-sluice`）

本契约定义 `gw-memory`（领域概念：Gateway L3 长期认知记忆、**Blackboard**、异步睡眠蒸馏 `Sleep Cycle`、动态上下文示例库 `DICL` 与 **Classification Sluice**）的统一存储接缝、个人版 `SQLite (FTS5 + 余弦混合重排)` 与企业版 `PostgreSQL (pgvector) + Redis` 双后端 DDL、单向防泄密判定公式、尾部 `<system-reminder>` 编译注入规则与 MCP 工具契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
- **前置调研溯源**：[`docs/research/m3-memory-bots-enterprise-and-bench-seams.md`](../research/m3-memory-bots-enterprise-and-bench-seams.md)
- **当前代码锚点**：[`crates/gw-memory/src/lib.rs`](../../crates/gw-memory/src/lib.rs)、[`crates/gw-core/src/lib.rs`](../../crates/gw-core/src/lib.rs)、[`deploy/docker-compose.dev.yml`](../../deploy/docker-compose.dev.yml)、[`deploy/init-pgvector.sql`](../../deploy/init-pgvector.sql)

---

## 1. 模块边界与不变式（Invariants）

1. **Classification Sluice 单向水闸硬约束（零越级外流）**：
   - 异步蒸馏或手动写入的每条记忆与 `Blackboard` 广播均强制绑定源会话的 `ProjectClassification`（`public_L1 < internal_L2 < secret_L3`，严禁静默降级）。
   - 任何检索查询、DICL 示例挑选与 `Blackboard` 注入**必须同时满足**：
     $$\text{entry.classification} \le \text{request.project\_classification} \quad \land \quad \text{track.trust\_level.allows}(\text{entry.classification})$$
   - 当 `Compute Plane` 发生多轨道故障切换（Failover）时，必须按**当前实际尝试的目标轨道 `track.trust_level`** 重新过滤记忆与 `Blackboard` 广播；即使企业策略开启 `Reversible Pseudonymization` 允许脱敏后的主请求发往低信任轨道，高于 `track.trust_level` 的历史记忆与 DICL 资产依然**100% 扣留不注入**（遵循 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §4）。
2. **双后端同一深模块接缝（`MemoryBackend` Seam）**：
   - 对外仅通过 `crates/gw-memory` 根模块暴露 `MemoryBackend` 特质、`SqliteMemoryStore`、`PostgresRedisMemoryStore`、`EmbeddingProvider`（默认零网络确定性哈希向量器 `DeterministicHashEmbedder` 与可选 HTTP 向量器）及 `SleepCycleWorker`，将 FTS5 词法分词、余弦融合算分、SQL 事务与 Redis 键失效封装在私有子模块中。
3. **先脱敏后落盘、出站再脱敏（Double Scrubbing）**：
   - 写入与检索输出的所有文本字段（`title`、`trigger_condition`、`error_pattern`、`recommended_fix`、`negative_snippet`、`positive_snippet`、`summary`）均经过 `SecretRedactor::redact` 擦除。
4. **零热路径阻塞与 Prefix Cache 守护**：
   - `SleepCycleWorker` 仅通过有界 `mpsc::Sender::try_send` 接收异步蒸馏任务，绝不阻塞主请求响应；
   - 动态检索出的记忆、DICL 示例与 `Blackboard` 广播仅作为 `<system-reminder>` 追加在最新 `user` 消息尾部，保持前导 `system` 提示词与工具声明字节级恒定。

---

## 2. 公开接口接缝（Public Seams）

| 公开符号 | 核心职责与不变式 |
| :--- | :--- |
| `MemoryBackend` / `MemoryFuture` / `MemoryError` | 异步 dyn-compatible 统一存储特质（`record_memory`、`search_memories`、`mark_stale_memories`、`list_anchor_candidates`、`post_blackboard`、`list_blackboard`、`prune_blackboard`（归档已过期及已完成分支/`worktree_id` 的广播）、`stats`）、装箱 `Send` Future 别名与统一错误类型。 |
| `SqliteMemoryStore` | 个人版默认实现：共享 WAL `./data/gateway.db`（`PRAGMA busy_timeout = 5000;` 先于 `WAL`，写事务 `TransactionBehavior::Immediate`，异步端经 `spawn_blocking` 调用），内置 `FTS5` BM25 + L2 归一化 `f32` 小端向量余弦混合重排。 |
| `PostgresRedisMemoryStore` | 企业版实现：基于 `tokio-postgres`（`pgvector` `<=>` 余弦距离 + 全文检索）持久化，并可选挂载 `redis`（`tokio-comp`）加速 `Blackboard` 跨节点读取与 TTL 失效。 |
| `MemoryKind` | `Pitfall`（历史踩坑避坑规则）\| `DiclExemplar`（同库动态正负样本对）\| `TutorProfile`（教学盲区画像）。 |
| `SluiceWatermark` | 值类型 `SluiceWatermark { pub project_classification: ProjectClassification, pub route_trust_level: RouteTrustLevel }`（提供 `new`、`allows(&self, entry_classification: ProjectClassification) -> bool` 与 `allowed_classifications`），统一封装双水位防泄密上下文，消除跨查询参数的 `Data Clumps`。 |
| `MemoryRecord` / `RecordMemoryInput` / `MemorySearchQuery` / `ScoredMemory` / `MemoryAnchorCandidate` / `MemoryStats` | 记忆读写、源码路径存活锚点扫描与统计契约；`MemorySearchQuery` 强制携带 `watermark: SluiceWatermark`（从类型签名上杜绝绕过 **Classification Sluice** 的裸查）；当 `query.trim().is_empty()` 时跳过 `FTS5 MATCH` 与向量相似度计算，直接按 `updated_at_ms DESC` 返回满足 `watermark` 且 `stale == false` 的最近记录列表（最多 `limit` 条，安全支撑控制台空关键字浏览）。 |
| `BlackboardEntry` / `PostBlackboardInput` / `BlackboardQuery` | 跨 `git worktree` 并行批次高层接口变更广播契约，同样在 `BlackboardQuery` 中强制携带 `watermark: SluiceWatermark`。 |
| `EmbeddingProvider` / `DeterministicHashEmbedder` / `HttpOpenAiEmbedder` | 向量生成接缝；默认 `DeterministicHashEmbedder`（默认 `64` 维 L2 归一化字符/标识符特征哈希）零外部调用、零隐私外发且完全确定可复现；可选 `HttpOpenAiEmbedder` 支持外部 `/v1/embeddings`（如 `384`/`768`/`1536` 维）。 |
| `SleepCycleWorker` / `DistillationEvent` | 旁路异步睡眠蒸馏器：消费看板阶段完结（`CardCompleted`）、审查驳回（`ReviewRejected`）与教学会话总结（`TutorSessionCompleted`）事件，自动提炼继承源密级的 `Pitfall` 与 `TutorProfile` 写入 `MemoryBackend`（注：Stage 2 `Spot Escalation` 破局生成的 `DiclExemplar` 统一归口至 `FlywheelEvalBot` 的 `dicl_promotion` 人工审批门禁，不在此处绕过 `Proposal Ack` 直接落库）。 |

---

## 3. 持久化表结构（SQLite FTS5 & PostgreSQL `pgvector`）

### 3.1 SQLite DDL（`SqliteMemoryStore`）

```sql
PRAGMA busy_timeout = 5000;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS memories (
    id                 TEXT PRIMARY KEY,
    project_id         TEXT NOT NULL DEFAULT 'default',
    classification     TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    kind               TEXT NOT NULL CHECK (kind IN ('pitfall', 'dicl_exemplar', 'tutor_profile')),
    scene              TEXT CHECK (scene IS NULL OR scene IN ('ask', 'tutor', 'refactor', 'review', 'migration')),
    title              TEXT NOT NULL,
    trigger_condition  TEXT NOT NULL,
    error_pattern      TEXT NOT NULL DEFAULT '',
    recommended_fix    TEXT NOT NULL,
    negative_snippet   TEXT,
    positive_snippet   TEXT,
    anchor_paths_json  TEXT NOT NULL DEFAULT '[]',
    stale              INTEGER NOT NULL DEFAULT 0,
    embedding_dim      INTEGER NOT NULL CHECK (embedding_dim > 0),
    embedding_blob     BLOB NOT NULL,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
    memory_id UNINDEXED,
    title,
    trigger_condition,
    error_pattern,
    recommended_fix
);

CREATE TABLE IF NOT EXISTS blackboard_entries (
    id                  TEXT PRIMARY KEY,
    batch_id            TEXT NOT NULL DEFAULT 'default',
    worktree_id         TEXT NOT NULL,
    branch_name         TEXT,
    classification      TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    summary             TEXT NOT NULL,
    affected_paths_json TEXT NOT NULL DEFAULT '[]',
    archived            INTEGER NOT NULL DEFAULT 0,
    expires_at_ms       INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_memories_sluice
    ON memories (classification, stale, kind, updated_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_blackboard_active
    ON blackboard_entries (batch_id, archived, expires_at_ms DESC);
```

### 3.2 PostgreSQL 16 `pgvector` DDL 与 Redis `Blackboard` 缓存契约（`PostgresRedisMemoryStore`）

为同时兼容默认 `64` 维 `DeterministicHashEmbedder` 与 `384`/`768`/`1536` 维 `HttpOpenAiEmbedder` 而不产生固定维度模式冲突，`memories.embedding` 采用无固定维度上限的 `vector NOT NULL` 列配合显式 `embedding_dim INTEGER NOT NULL CHECK (embedding_dim > 0)`，检索时在 SQL `WHERE` 子句同时下推 `embedding_dim = $query_dim` 与 `classification = ANY($allowed_classifications)` 水闸谓词，结合 `<=>` 余弦距离算子与 `to_tsvector('simple', ...)` 混合召回：

```sql
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE IF NOT EXISTS memories (
    id                 TEXT PRIMARY KEY,
    project_id         TEXT NOT NULL DEFAULT 'default',
    classification     TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    kind               TEXT NOT NULL CHECK (kind IN ('pitfall', 'dicl_exemplar', 'tutor_profile')),
    scene              TEXT CHECK (scene IS NULL OR scene IN ('ask', 'tutor', 'refactor', 'review', 'migration')),
    title              TEXT NOT NULL,
    trigger_condition  TEXT NOT NULL,
    error_pattern      TEXT NOT NULL DEFAULT '',
    recommended_fix    TEXT NOT NULL,
    negative_snippet   TEXT,
    positive_snippet   TEXT,
    anchor_paths_json  JSONB NOT NULL DEFAULT '[]'::jsonb,
    stale              BOOLEAN NOT NULL DEFAULT FALSE,
    embedding_dim      INTEGER NOT NULL CHECK (embedding_dim > 0),
    embedding          vector NOT NULL,
    created_at_ms      BIGINT NOT NULL,
    updated_at_ms      BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pg_memories_sluice
    ON memories (project_id, classification, stale, kind, embedding_dim, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_pg_memories_fts
    ON memories USING GIN (
        to_tsvector(
            'simple',
            coalesce(title, '') || ' ' ||
            coalesce(trigger_condition, '') || ' ' ||
            coalesce(error_pattern, '') || ' ' ||
            coalesce(recommended_fix, '')
        )
    );

CREATE TABLE IF NOT EXISTS blackboard_entries (
    id                  TEXT PRIMARY KEY,
    batch_id            TEXT NOT NULL DEFAULT 'default',
    worktree_id         TEXT NOT NULL,
    branch_name         TEXT,
    classification      TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    summary             TEXT NOT NULL,
    affected_paths_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    archived            BOOLEAN NOT NULL DEFAULT FALSE,
    expires_at_ms       BIGINT NOT NULL,
    created_at_ms       BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pg_blackboard_active
    ON blackboard_entries (batch_id, archived, expires_at_ms DESC);
```

- **Redis `Blackboard` 缓存键与失效协议**：
  - **键名格式**：`gw:blackboard:<batch_id>`，值为该 `<batch_id>` 下当前未归档、未过期的 `BlackboardEntry` JSON 数组（读取命中后仍强制按调用方 `watermark.allows(entry.classification)` 与 `entry.expires_at_ms > now_ms` 过滤，严禁跨密级缓存直出）。
  - **TTL 策略**：缓存回填时调用 `PSETEX gw:blackboard:<batch_id> <ttl_ms> <json>`，其中 `<ttl_ms>` 取该批次活跃条目最小剩余有效期 `min_remaining_ttl_ms` 并封顶于 `300_000 ms`（5 分钟）。
  - **确定性写穿失效**：每次执行 `post_blackboard`（针对对应 `batch_id`）或 `prune_blackboard`（针对受影响 `batch_id` 集合）在 PostgreSQL 事务提交后立即执行 `DEL gw:blackboard:<batch_id>`。

---

## 4. `(ActiveTier × WorkflowScene)` 尾部 `<system-reminder>` 编译注入矩阵

`gw-proxy` 在每次按候选轨道尝试编译请求前，以 `SluiceWatermark { project_classification: effective_classification, route_trust_level: target.track.trust_level }` 查询 `MemoryBackend`，并严格按 `(ActiveTier × WorkflowScene)` 矩阵组装传入 `CompileInput.memory_reminders` 的动态尾部条目（默认 `project_id = "default"`、`batch_id = "default"`；所有动态条目仅追加在最新一条 `user` 消息尾部的单一 `<system-reminder>` 块内，前导静态 `system` 提示词与 `tools` 声明保持 100% 字节级恒定）：

| `ActiveTier` | `WorkflowScene` | 自动注入的长期记忆类型（总数 `<= MemoryConfig.top_k`） | 自动注入的并行 `Blackboard` 广播 | 按需拉取通道 |
| :--- | :--- | :--- | :--- | :--- |
| **`FlashGuided`** | `Ask` / `Refactor` / `Review` / `Migration` | `Pitfall` + `DiclExemplar` | 当前 `batch_id` 下活跃且 `entry.worktree_id != request.X-Worktree-Id`（消除自回声）的广播 | `/mcp` `memory_search` / `blackboard_list` |
| **`FlashGuided`** | `Tutor` | `Pitfall` + `DiclExemplar` + `TutorProfile` | 同上（非自身 `X-Worktree-Id` 活跃广播） | `/mcp` `memory_search` / `blackboard_list` |
| **`FlagshipMinimal`** | `Ask` / `Refactor` / `Review` / `Migration` | **不自动注入** `Pitfall` / `DiclExemplar`（保持旗舰最小提示词干预） | 同上（仅注入非自身 `X-Worktree-Id` 活跃契约变更广播） | 由旗舰模型按需调用 `memory_search` MCP 工具 |
| **`FlagshipMinimal`** | `Tutor` | **仅自动注入 `TutorProfile`**（`<= MemoryConfig.top_k`） | 同上（非自身 `X-Worktree-Id` 活跃广播） | `Pitfall` / `DiclExemplar` 按需调用 `memory_search` |

---

## 5. `Control Plane` 按需挂载 MCP 工具、密级上下界护栏与环回 REST 契约

通过 `ControlPlane::with_memory(...)` 按需激活以下 4 个 MCP 工具（未挂载时保持 M1 默认 3 工具不变）。为彻底阻断模型在 `/mcp` 上自报高密级越权套取 `secret_L3` 资产或自报 `public_L1` 静默降级写入，**严禁无条件信任调用参数中的裸 `project_classification`，亦严禁在 `/mcp` 硬编码 `IntranetPrivate`**：

1. **可选 `lease_token` 会话密级绑定**：
   - `memory_search`、`memory_record`、`blackboard_post` 与 `blackboard_list` 均接受可选 `lease_token?: string`。
   - 若传入 `lease_token`：通过已挂载的 `KanbanStore::validate_lease` 校验活跃租约（租约无效/过期/吊销或未挂载看板存储时直接 **Fail-Closed** 返回工具错误），校验通过后绑定 `session_classification = lease.classification`，并将该 `lease_token` 注册至 `SecretRedactor`。
2. **读取密级上限与出口信任绑定（Read Ceiling — `memory_search`、`blackboard_list`）**：
   - 读取密级上限 `ceiling`：持有效租约时取 `lease.classification`，否则取 `MemoryConfig.mcp_max_classification`（默认 `internal_L2`）。
   - 若调用方传入 `project_classification > ceiling`，立即 **Fail-Closed** 拒绝并返回 MCP 工具错误 `classification_ceiling_exceeded`；否则取 `effective_read_classification = requested.unwrap_or(ceiling)`。
   - 水闸信任水位固定取 `route_trust_level = MemoryConfig.mcp_trust_level`（默认 `verified_3rd`），构造 `SluiceWatermark { project_classification: effective_read_classification, route_trust_level }`。在默认配置下，连接公有云官方 CLI（`official_direct`）的 `/mcp` 会话绝无可能读取到 `secret_L3` 记忆（除非管理员在纯内网气隙环境显式配置 `mcp_trust_level: intranet_private` 且租约或 `mcp_max_classification` 允许 `secret_L3`）。
3. **写入密级下限防降级（Write Floor — `memory_record`、`blackboard_post`）**：
   - 写入密级下限 `floor`：持有效租约时取 `lease.classification`，否则取 `MemoryConfig.mcp_min_write_classification`（默认 `internal_L2`）。
   - 若调用方传入 `project_classification < floor`，立即 **Fail-Closed** 拒绝并返回 MCP 工具错误 `classification_downgrade_denied`；否则取 `effective_write_classification = requested.unwrap_or(floor)`，从根源阻断高密级上下文被静默降级落盘为 `public_L1`。
4. **4 个按需激活 MCP 工具签名**：
   - **`memory_search({ query, project_classification?, lease_token?, kind?, scene?, limit? })`**：按 Read Ceiling + `SluiceWatermark` 过滤与混合重排后返回脱敏记忆列表。
   - **`memory_record({ title, trigger_condition, recommended_fix, project_classification?, lease_token?, kind?, scene?, error_pattern?, anchor_paths? })`**：按 Write Floor 校验并经 `SecretRedactor` 擦除后写入记忆。
   - **`blackboard_post({ worktree_id, summary, project_classification?, lease_token?, batch_id?, branch_name?, affected_paths?, ttl_ms? })`**：按 Write Floor 校验并脱敏后广播高层接口契约变更摘要。
   - **`blackboard_list({ project_classification?, lease_token?, batch_id?, include_archived? })`**：按 Read Ceiling + `SluiceWatermark` 过滤返回当前活跃的并行 `Blackboard` 广播。
5. **本地环回控制台 REST 水闸契约（`GET/POST /api/memory/entries`、`GET/POST /api/blackboard/entries`）**：
   - 由于 `/api/*` 属于本地操作员控制台专用的环回管理面（`127.0.0.1`），`GET` 读取构造 `SluiceWatermark { project_classification: query_classification.unwrap_or(ProjectClassification::SecretL3), route_trust_level: RouteTrustLevel::IntranetPrivate }`，允许本地操作员在所请求 `classification` 过滤上限内检视本地记忆与黑板条目，且所有输出字段均经 `SecretRedactor` 脱敏擦除；
   - `POST` 写入要求 JSON 载荷提供合法的 `classification`（未显式传入时默认取 `InternalL2`；非法枚举字符串直接 **Fail-Closed** 返回 `400 Bad Request`），并在落盘前对全部文本字段执行 `SecretRedactor` 脱敏擦除。

<!-- code-anchor: crates/gw-memory/src/lib.rs -->
<!-- code-anchor: crates/gw-core/src/lib.rs -->
<!-- code-anchor: deploy/docker-compose.dev.yml -->
<!-- code-anchor: deploy/init-pgvector.sql -->
