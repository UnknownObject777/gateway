# 极薄看板与工作流状态机契约（`thin-kanban-workflow`）

本契约定义 `gw-workflow`（领域概念：**Thin Kanban** 与 **Card Lease**）的持久化 SQLite `cards` 存储模型、列状态跃迁矩阵、依赖拓扑解锁、SHA-256 `Card Lease` 生命周期以及 `review` 场景异构模型族路由契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **前置调研溯源**：[`docs/research/m2-compiler-kanban-and-ui-seams.md`](../research/m2-compiler-kanban-and-ui-seams.md)
- **当前代码锚点**：[`crates/gw-workflow/src/lib.rs`](../../crates/gw-workflow/src/lib.rs)

---

## 1. 公开模块接缝（Public Seam）与脱敏边界

`crates/gw-workflow` 仅在根模块暴露最小契约面，将 SQL 查询、租约令牌生成/哈希与图遍历封装在私有子模块中：

- **存储与状态机入口**：`KanbanStore`（`open`、`open_in_memory`、`current_time_ms`、`create_card`、`get_card`、`is_ready_unblocked`、`list_ready`、`board_snapshot`、`claim_card`、`validate_lease`、`move_card`、`block_card`、`resolve_block`、`complete_card`）。
- **核心领域类型**：`KanbanColumn`、`KanbanCard`、`CardPublicView`、`CardLeaseContext`、`AskChoice`、`AskBlocker`、`AskResolution`、`ReadyCardsList`、`BoardSnapshot`。
- **输入契约类型**：`CreateCardInput`、`ClaimCardInput`、`MoveCardInput`、`BlockCardInput`、`ResolveBlockInput`、`CompleteCardInput`。
- **错误与异构路由入口**：`KanbanError`、`LeaseError`、`HeterogeneousCandidate`、`extract_model_family`、`select_heterogeneous_candidate`、`select_heterogeneous_model`。
- **零明文哈希边界**：`CardPublicView` 与 `KanbanCard` 严禁包含 `lease_token_hash` 或原始租约令牌；`CardPublicView::scrubbed(&SecretRedactor)` 与 `BoardSnapshot::scrubbed(&SecretRedactor)` 用于在非 `claim_card` 路径输出前擦除用户文本字段。

---

## 2. SQLite `cards` 表结构与并发不变式

`KanbanStore` 与 `TelemetrySink`、`LogArchiveStore` 共享 WAL 模式 `./data/gateway.db`。连接初始化严格执行 **`PRAGMA busy_timeout = 5000;` 先于 `PRAGMA journal_mode = WAL;`**；所有写事务强制使用 `TransactionBehavior::Immediate`。

```sql
CREATE TABLE IF NOT EXISTS cards (
    id                    TEXT PRIMARY KEY,
    title                 TEXT NOT NULL,
    description           TEXT NOT NULL DEFAULT '',
    column_state          TEXT NOT NULL CHECK (column_state IN (
                              'backlog_ask', 'ready', 'in_progress', 'ai_review', 'human_gate', 'done'
                          )),
    scene                 TEXT NOT NULL CHECK (scene IN (
                              'ask', 'tutor', 'refactor', 'review', 'migration'
                          )),
    classification        TEXT NOT NULL CHECK (classification IN (
                              'public_L1', 'internal_L2', 'secret_L3'
                          )),
    depends_on_json       TEXT NOT NULL DEFAULT '[]',
    review_rejections     INTEGER NOT NULL DEFAULT 0,
    max_review_rejections INTEGER NOT NULL DEFAULT 3,
    ask_blocker_json      TEXT,
    ask_resolution_json   TEXT,
    origin_model_family   TEXT,
    lease_token_hash      TEXT,
    lease_worktree_id     TEXT,
    lease_expires_at_ms   INTEGER,
    lease_revoked_at_ms   INTEGER,
    created_at_ms         INTEGER NOT NULL,
    updated_at_ms         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cards_column_state ON cards (column_state, updated_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_cards_lease_hash ON cards (lease_token_hash);
```

---

## 3. `KanbanColumn` 状态机、依赖解锁与审查打回上限

### 3.1 合法列跃迁矩阵（`KanbanColumn::is_legal_transition`）

| 源列（`from`） | 允许目标列（`to`） | 核心不变式 |
| :--- | :--- | :--- |
| `backlog_ask` | `ready` | 若存在未解决 `ask_blocker`，禁止经 `move_card` 跳过 `resolve_block` |
| `ready` | `in_progress`、`backlog_ask` | 严禁 `ready -> done` 跳过执行；`claim_card` 要求 `depends_on` 全部 `done` |
| `in_progress` | `ai_review`、`backlog_ask`、`ready` | MCP 迁出强制校验 `lease_token`；退回 `ready` 或 `backlog_ask` 时立即吊销租约 |
| `ai_review` | `human_gate`、`in_progress`、`backlog_ask`、`done` | `ai_review -> in_progress` 视为审查打回并累加 `review_rejections` |
| `human_gate` | `done`、`in_progress`、`backlog_ask` | 迁往 `done` 时立即吊销租约并触发依赖自动晋升 |
| `done` | **无（终态）** | `done -> *` 严格禁止（`KanbanError::TerminalState`） |

### 3.2 依赖有向无环校验与自动解锁

1. **建卡校验（`create_card`）**：拒绝空标题、非 `backlog_ask`/`ready` 初始列、`max_review_rejections == 0`、自依赖（`SelfDependency`）、缺失前置 ID（`UnknownDependency`）以及基于全表 `depends_on_json` 三色 DFS 检出的依赖环（`CycleDetected`）。
2. **就绪与认领门禁**：`is_ready_unblocked` 仅在卡片处于 `ready` 且所有 `depends_on` 处于 `done` 时返回 `true`；`list_ready` 仅返回已解锁卡片并统计 `blocked_count`；`claim_card` 对存在未完成前置依赖的卡片返回 `DependencyBlocked`。
3. **自动晋升（Auto-Promote）**：任意卡片进入 `done` 时，同一事务自动将所有满足 `column_state == 'backlog_ask'`、`ask_blocker_json IS NULL`、非空 `depends_on` 且所有前置均已 `done` 的卡片晋升至 `ready`（保留无依赖人工探索卡与被 `AskBlocker` 阻塞的卡片）。

### 3.3 AI 审查打回上限（`max_review_rejections`，默认 `3`）

当卡片从 `ai_review -> in_progress` 时，`review_rejections` 递增 `1`；一旦 `review_rejections >= max_review_rejections`，事务内原子将其路由至 `backlog_ask`，写入含选项 `["reset_and_retry", "move_to_human_gate", "archive"]` 的结构化 `AskBlocker`，并立即设置 `lease_revoked_at_ms = now_ms`。人工调用 `resolve_block` 选中 `reset_and_retry` 时同步将 `review_rejections` 清零。

---

## 4. SHA-256 `Card Lease` 协议

1. **签发（`claim_card`）**：
   - `lease_ttl_ms` 合法范围 `1..=86_400_000`（默认 `3_600_000`）。
   - 生成 `gw_lease_<uuid_v4_simple><uuid_v4_simple>` 随机令牌，仅将小写 SHA-256 十六进制摘要存入 `lease_token_hash`，明文令牌仅通过返回值 `(CardPublicView, raw_lease_token)` 单次返回给认领方（由 `gw-mcp` 在构造响应后立即向 `SecretRedactor` 注册）。
2. **校验（`validate_lease`）**：
   - 按 SHA-256 摘要查询 `cards`：无匹配返回 `LeaseError::Invalid`，已吊销或已 `done` 返回 `LeaseError::Revoked`，`lease_expires_at_ms <= now_ms` 返回 `LeaseError::Expired`。
   - 有效租约返回 `CardLeaseContext`，其中当 `column_state == AiReview` 时强制 `effective_scene = WorkflowScene::Review`，否则继承 `card.scene`。
3. **跨卡错配与算子覆写**：
   - 非 `operator_override` 模式下，`move_card` 迁出 `in_progress`/`ai_review`、`block_card` 迁出 `in_progress`/`ai_review`、`complete_card` 迁出 `ai_review`，以及任何持有未吊销租约记录（`lease_token_hash IS NOT NULL AND lease_revoked_at_ms IS NULL`，含已过期但未吊销租约）卡片的 `block_card` / `complete_card`，均必须携带匹配本卡且未过期的 `lease_token`（省略返回 `KanbanError::LeaseRequired`，过期返回 `LeaseError::Expired`，携带他卡有效令牌返回 `LeaseError::CardMismatch`）。
   - Console 运维入口通过 `operator_override: true` 免除 `lease_token`，但仍受终态 `done` 与合法跃迁矩阵约束；卡片一旦进入 `done`、`backlog_ask` 或从 `in_progress` 退回 `ready`，均在同一事务内立即写入 `lease_revoked_at_ms = now_ms`。

---

## 5. 异构 `review` 模型族提取与路由

- `extract_model_family(model_id)`：小写化并剥离赛道前缀（`nvidia_nim/`、`openrouter/`）与组织命名空间，将已知模型前缀映射为规范族名（`qwen`、`deepseek`、`llama`、`mistral`、`nemotron`、`claude`、`gemini`、`gpt`、`gemma`、`kimi`、`minimax`、`glm`、`step`），未知模型按首连字符段或组织名干净回退。
- `select_heterogeneous_candidate(origin_family, candidates)` / `select_heterogeneous_model`：在给定健康候选列表中过滤出 `family != origin_family` 且优先级最高（`priority` 数值最小）的候选；若无异构可用候选，严格失败关闭并返回 `KanbanError::HeterogeneousReviewUnavailable`。

<!-- code-anchor: crates/gw-workflow/src/lib.rs -->
