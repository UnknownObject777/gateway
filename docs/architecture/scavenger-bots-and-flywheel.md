# 常驻拾荒数字员工与数据飞轮契约（`scavenger-bots-and-flywheel`）

本契约定义 `gw-bots`（领域概念：**Scavenger Bot**、零阻塞异步事件环形总线、空闲配额退避策略 `Scavenger Policy` 与提案人工确认门禁 `Proposal Ack`）的公开模块接缝、五大自动化岗位职责、`bot_proposals` 持久化表结构、`gw bot` CLI 子命令及控制台提案审批协议。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md)、[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
- **前置调研溯源**：[`docs/research/m3-memory-bots-enterprise-and-bench-seams.md`](../research/m3-memory-bots-enterprise-and-bench-seams.md)
- **当前代码锚点**：[`crates/gw-bots/src/lib.rs`](../../crates/gw-bots/src/lib.rs)、[`crates/gw-core/src/lib.rs`](../../crates/gw-core/src/lib.rs)、[`web/packages/ui/src/agentic/ProposalApprovalCard.svelte`](../../web/packages/ui/src/agentic/ProposalApprovalCard.svelte)

---

## 1. 三大工程铁律与不变式（Invariants）

1. **零热路径阻塞（Non-Blocking Event Ring Tap）**：
   - `Compute Plane` 与 `Control Plane` 热路径仅调用同步 `BotEventBus::publish_non_blocking(GatewayRuntimeEvent)`（底层有界环形通道 `try_send`，默认容量 `2048`）；队列满时仅原子递增 `dropped_events` 计数器，**严禁**在请求或 SSE 流中 `.await` 任何后台 Bot 逻辑。
2. **拾荒式空闲退避（Scavenger Policy）**：
   - `ForegroundActivityTracker` 通过 RAII `ForegroundLoadGuard` 维护实时 `inflight_requests: AtomicUsize` 与 `last_active_ms: AtomicU64`。
   - 只要 `inflight_requests > 0` 或 `now_ms - last_active_ms < idle_quiet_window_ms`（默认 `2,000 ms`），后台定时巡检立即退避让路（显式人工触发的 `gw bot run --force` 或测试受控单步除外）。
3. **统一四分类人工确认门禁（Uniform Proposal Ack Gate）**：
   - 除 `SRE & FinOps Bot` 检测到上游节点返回伪造/损坏金丝雀响应时触发的**紧急轨道降级/熔断**（更新 `TrackHealthRegistry`）外，五大 Bot 产出的全部四类策略与认知变更提案——`skill_patch`、`dicl_promotion`、`pseudonym_rule`、`route_policy`——**一律**写入 `bot_proposals` 候选库（初始状态 `pending`），保持 `Proposal Ack` 门禁 100% 统一无特例。
   - 候选提案必须经过人类显式执行 `gw bot approve <proposal_id>` 或在控制台 `ProposalApprovalCard` 点击 `Approve` 后，按 §3.2 定义的四分类确定性生效契约落地。

---

## 2. 五大 `Scavenger Bot` 岗位契约

| Bot 标识 (`BotKind`) | 订阅事件 / 触发源 | 核心治理动作与产出物 |
| :--- | :--- | :--- |
| **`flywheel_eval`** (`Flywheel & Eval Bot`) | `SpotEscalationRecovered`、历史分流回放触发 | 自动捕获“Flash 鬼打墙 → 借调旗舰单轮破局成功”轨迹，经 `SecretRedactor` 脱敏后起草继承源密级的 `dicl_promotion` 候选提案写入 `bot_proposals`（`pending`），待人类审批通过后正式晋升写入 `MemoryBackend` 的 `DiclExemplar` 库，并支持离线/暗流量回放评测（`Shadow Replay`）。 |
| **`sre_finops`** (`SRE & FinOps Bot`) | 低峰期空闲巡检、`TelemetrySampled`（`TelemetryEvent` 缓存命中比统计） | 向 `untrusted_relay` / 候选轨道发送低成本确定性金丝雀探针（Canary Probe）并核查 `cached_tokens / prompt_tokens` 异常跌落；探针校验失败时**立即**触发 `TrackHealthRegistry` 轨道故障降级/熔断，并生成 `route_policy` 持久调优提案（`pending`）。 |
| **`skill_smith`** (`Skill-Smith Bot`) | `ToolLoweringFailed`、`KanbanReviewRejected` | 聚类高频虚拟工具参数校验报错与 `AI Review` 打回原因，自动起草 Unified Diff 格式的 `skill_patch` 或虚拟工具提示补丁提案（`pending`，待 `approve` 后受控落盘）。 |
| **`secops_auditor`** (`SecOps Auditor Bot`) | `OutboundPromptMirrored`（异步脱敏后镜像） | 异步深度扫描同步正则之外的潜在语义盲区（高熵可疑令牌、内网私有域名、数据库连接串、私钥块特征），记录安全审计告警并生成 `pseudonym_rule` 可逆脱敏词典扩充提案（`pending`）。 |
| **`memory_gardener`** (`Memory Gardener Bot`) | 夜间/空闲周期、`KanbanCardCompleted` | 归档清理已过期或关联工作区（`worktree_id`）/ 分支（`branch_name`）已完结的 `Blackboard` 广播，校验 `memories.anchor_paths_json` 中源码路径在工作区内的存活状态（失效路径标记 `stale = 1`），并产出结构化 `MorningBrief` 晨报落盘至 `bot_runs`。 |

### 2.1 公开接口接缝（`crates/gw-bots` Public Seams）

| 公开符号 | 核心职责与契约 |
| :--- | :--- |
| `BotEventBus` / `GatewayRuntimeEvent` | 有界非阻塞事件总线（默认容量 `2048`）：`publish_non_blocking` 仅执行 `try_send` 并在满载时递增 `dropped_events`，`drain_batch` 供后台周期按批拉取六类运行期事件（`SpotEscalationRecovered`、`ToolLoweringFailed`、`KanbanReviewRejected`、`OutboundPromptMirrored`、`KanbanCardCompleted`、`TelemetrySampled`）。 |
| `ForegroundActivityTracker` / `ForegroundLoadGuard` / `ScavengerPolicy` | `'static` RAII 前台活跃守卫（支持可注入时钟 `now_ms` / `now_ms_i64`）与静默窗口策略（默认 `2,000 ms`），通过 `can_scavenge(&tracker, now_ms)` 约束后台巡检零争抢退避。 |
| `ProposalStore` / `BotProposal` / `BotRunRecord` / `PseudonymRuleKind` | 共享 WAL SQLite 持久化层（`PRAGMA busy_timeout = 5000;` 先于 `WAL`，写事务 `TransactionBehavior::Immediate`，读写双向 `SecretRedactor::redact` 擦除，支持 `with_health_registry` 进程内直连 `TrackHealthRegistry`，内部 DDL 常量保持模块私有封装），重导出 `gw-core` 规范 `PseudonymRuleKind`（`Literal` \| `Domain`）消除与 `ReversiblePseudonymizer` 的跨 crate 枚举漂移，实现四分类 `approve_proposal`、`reject_proposal`、`load_approved_pseudonym_rules`、`load_approved_route_overrides` 与 `latest_morning_brief`。 |
| `ScavengerBotRuntime` / `ScavengerBotConfig` / `BotKind` / `SreFinOpsConfig` / `SkillSmithConfig` / `SecOpsAuditorConfig` / `ShadowReplayHook` / `CanaryTransport` | 统一编排五大 `BotKind`（`flywheel_eval`、`sre_finops`、`skill_smith`、`secops_auditor`、`memory_gardener`）的单步 `run_cycle`（含 `deferred_by_load` 落库）、离线/暗流量回放 `run_shadow_replay`（挂载 `ShadowReplayHook`：`HttpShadowReplayHook` / `MockShadowReplayHook`，产出脱敏 `ShadowReplaySummary` 并按注入时钟记录 `bot_runs`）、金丝雀探针巡检（挂载 `CanaryTransport`：`ReqwestCanaryTransport` / `MockCanaryTransport`，支持对齐 `BotsConfig.canary_prompt` 的可配置 `canary_prompt`，探针失败单步触发 `TrackHealthRegistry::trip_open_at`）与常驻后台循环；内部 5 个 Bot 执行引擎结构体保持 `pub(crate)` 模块内封装。 |
| `DiclPromotionSink` / `PseudonymRuleSink` / `RouteOverrideSink` / `MemoryMaintenanceTarget` | 解耦审批生效与维护特质（附带内存独立适配器，且 `TrackHealthRegistry` 原生实现 `RouteOverrideSink`），在网关组装层对接 `MemoryBackend`、`ReversiblePseudonymizer` 与动态选轨覆盖表。 |

---

## 3. 持久化表结构、四分类审批生效契约与 CLI/REST 协议

### 3.1 SQLite `bot_proposals`、`bot_runs` 与已获批规则表 DDL

```sql
PRAGMA busy_timeout = 5000;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS bot_proposals (
    id               TEXT PRIMARY KEY,
    bot_kind         TEXT NOT NULL CHECK (bot_kind IN (
                         'flywheel_eval', 'sre_finops', 'skill_smith', 'secops_auditor', 'memory_gardener'
                     )),
    category         TEXT NOT NULL CHECK (category IN (
                         'skill_patch', 'route_policy', 'pseudonym_rule', 'dicl_promotion'
                     )),
    title            TEXT NOT NULL,
    summary          TEXT NOT NULL,
    classification   TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    target_path      TEXT,
    proposed_content TEXT,
    diff             TEXT NOT NULL,
    status           TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected')),
    decision_reason  TEXT,
    created_at_ms    INTEGER NOT NULL,
    decided_at_ms    INTEGER
);

CREATE INDEX IF NOT EXISTS idx_bot_proposals_status
    ON bot_proposals (status, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_runs (
    id                 TEXT PRIMARY KEY,
    bot_kind           TEXT NOT NULL CHECK (bot_kind IN (
                           'flywheel_eval', 'sre_finops', 'skill_smith', 'secops_auditor', 'memory_gardener'
                       )),
    started_at_ms      INTEGER NOT NULL,
    completed_at_ms    INTEGER NOT NULL,
    deferred_by_load   INTEGER NOT NULL DEFAULT 0,
    events_processed   INTEGER NOT NULL DEFAULT 0,
    proposals_created  INTEGER NOT NULL DEFAULT 0,
    alerts_raised      INTEGER NOT NULL DEFAULT 0,
    morning_brief_json TEXT,
    summary            TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_runs_kind_started
    ON bot_runs (bot_kind, started_at_ms DESC);

CREATE TABLE IF NOT EXISTS approved_pseudonym_rules (
    id             TEXT PRIMARY KEY,
    proposal_id    TEXT NOT NULL UNIQUE,
    rule_kind      TEXT NOT NULL CHECK (rule_kind IN ('literal', 'domain')),
    pattern        TEXT NOT NULL,
    classification TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    approved_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS approved_route_overrides (
    track_id          TEXT PRIMARY KEY,
    proposal_id       TEXT NOT NULL,
    priority_override INTEGER,
    demoted           INTEGER NOT NULL DEFAULT 0,
    reason            TEXT NOT NULL,
    approved_at_ms    INTEGER NOT NULL
);
```
*（注：提案分类名严格统一为 `skill_patch | route_policy | pseudonym_rule | dicl_promotion`，对齐 [`GLOSSARY.md`](../../GLOSSARY.md) **Reversible Pseudonymization** 术语；所有入库文本字段均先经 `SecretRedactor::redact` 擦除。）*

### 3.2 四分类 `approve_proposal` 确定性生效契约

调用 `approve_proposal(proposal_id)`（无论经由 `gw bot approve` 还是 `POST /api/bots/proposals/{id}/approve`）在 `TransactionBehavior::Immediate` 下校验提案当前为 `pending` 并按 `category` 执行确定性落地（落地失败时整体回滚，不产生幽灵 `approved` 状态）：

1. **`skill_patch`（兼容新建 `<skill_slug>/SKILL.md` 的四步规范化目录禁闭契约）**：
   - 为避免对尚未存在的新技能文件直接调用 `std::fs::canonicalize(target_path)` 触发 `NotFound` 错误，同时彻底封死 `..`、绝对路径、驱动器前缀与符号链接逃逸，严格执行以下四步序列：
     1. **两段式相对路径白名单校验**：要求 `target_path` 必须为恰好两段的相对路径 `<skill_slug>/SKILL.md`，其中 `<skill_slug>` 严格匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`（任何空字符串、`.`、`..`、多余 `/`、`\`、`:` 或 NUL 字节立即 **Fail-Closed** 拒绝）；
     2. **根目录规范化锚定**：选取目标已配置的 `skills_dir`（取自 `GatewayConfig.skills_dirs`，为空时 Fail-Closed），确保该根目录存在后解析 `canon_root = std::fs::canonicalize(skills_dir)`；
     3. **子目录反符号链接创建与禁闭验证**：通过 `std::fs::symlink_metadata` 检查 `candidate_dir = canon_root.join(skill_slug)`——若已存在且为符号链接（`is_symlink()`）立即 **Fail-Closed** 拒绝；若尚不存在则调用 `std::fs::create_dir(&candidate_dir)` 创建，随后验证 `canon_dir = std::fs::canonicalize(&candidate_dir)` 满足 `canon_dir.starts_with(&canon_root)`；
     4. **目标文件反符号链接复核与同目录原子替换**：若 `target_file = canon_dir.join("SKILL.md")` 已存在，先经 `std::fs::symlink_metadata` 拒绝符号链接并验证 `std::fs::canonicalize(&target_file)` 满足 `.starts_with(&canon_root)`；最后在 `canon_dir` 内写入临时文件并原子重命名（atomic rename）覆盖至 `target_file`。
2. **`dicl_promotion`**：解析 `proposed_content` 中的结构化 `DiclExemplar` 载荷，强制继承该提案的 `classification` 写入已挂载的 `MemoryBackend::record_memory`（未挂载时在单机 CLI 模式下打开对应 `SqliteMemoryStore` 写入）。
3. **`pseudonym_rule`**：将获批的非密钥业务敏感标识符或内部域名模式持久化写入 `approved_pseudonym_rules`（校验单行无控制字符）；进程内已挂载 `ReversiblePseudonymizer` 时即时热注册至动态匹配自动机，跨进程执行 `gw bot approve` 时由运行中的 `gw serve` 后台非阻塞轮询任务（`tokio::task::spawn_blocking`）自动热同步注册生效，无需重启网关。
4. **`route_policy`**：将获批的轨道优先级覆盖或降权标记持久化写入 `approved_route_overrides`；进程内已挂载 `TrackHealthRegistry` 时即时调用覆盖接口生效，跨进程执行 `gw bot approve` 时由运行中的 `gw serve` 在启动初始化及后台非阻塞轮询任务（`tokio::task::spawn_blocking` 对账 `TrackHealthRegistry::reconcile_route_overrides`，保持 SSE 热路径零同步 SQLite I/O）自动热更新生效（`demoted == 1` 的轨道排在正常健康轨道之后作为兜底）。
- **`reject_proposal(proposal_id, reason?)`**：将提案状态原子更新为 `rejected`，记录 `decided_at_ms`，并将可选 `reason` 经 `SecretRedactor::redact` 擦除后持久化存入 `bot_proposals.decision_reason`。

### 3.3 `gw bot` CLI 与控制台 REST 接口

- **CLI 子命令**：
  - `gw bot list [--status pending|approved|rejected] [--db <path>] [--json]`
  - `gw bot inspect <proposal_id> [--db <path>] [--json]`
  - `gw bot approve <proposal_id> [--db <path>] [--config <path>]`（原子更新状态为 `approved` 并在受控目录内应用已获批补丁）
  - `gw bot reject <proposal_id> [--reason <text>] [--db <path>]`
  - `gw bot run [--bot <kind|all>] [--force] [--db <path>] [--config <path>] [--json]`（单步执行巡检并输出巡检摘要 / `MorningBrief`）
- **环回 REST 接口（供 `@gateway/console` 提案审批台调用，直接对接 `ProposalItem` 契约）**：
  - `GET /api/bots/status`：返回 5 类 Bot 最近运行统计、环形事件总线丢包计数、前台空闲退避状态与最新 `MorningBrief`。
  - `GET /api/bots/proposals`：返回脱敏后的 `{ "proposals": ProposalItem[] }`。
  - `POST /api/bots/proposals/{id}/approve` 与 `POST /api/bots/proposals/{id}/reject`：执行与 `gw bot approve/reject` 完全同构的审批逻辑，返回脱敏后的 `{ "proposal": ProposalItem }`。
  - `POST /api/bots/run`：触发一次受控后台巡检。

<!-- code-anchor: crates/gw-bots/src/lib.rs -->
<!-- code-anchor: crates/gw-core/src/lib.rs -->
<!-- code-anchor: web/packages/ui/src/agentic/ProposalApprovalCard.svelte -->
