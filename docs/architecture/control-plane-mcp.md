# 资产与控制平面契约（`control-plane-mcp`）

本契约定义 `gw-mcp`（领域概念：**Control Plane**）的 Streamable HTTP `/mcp` 服务端（基于 `rmcp`）、`gw mcp-stdio` 本地标准输入输出桥接协议，以及 Milestone 1 暴露的三个标准 MCP 工具契约与安全护栏。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **一手调研溯源**：[`docs/research/dsh-gateway-bridge-contract.md`](../research/dsh-gateway-bridge-contract.md)
- **当前代码锚点**：[`crates/gw-mcp/src/lib.rs`](../../crates/gw-mcp/src/lib.rs)、[`crates/gw-cli/src/main.rs`](../../crates/gw-cli/src/main.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **双传输统一核心（Single `ControlPlane` Seam）**：
   - `ControlPlane`（通过 `ControlPlane::new` 或 `ControlPlane::from_runtime(bind_addr, skills_dirs, track_health, telemetry, redactor)` 构造，保持 M1 默认仅注册 `gateway_health`、`skills_list`、`skills_read` 三工具；M2 通过 `.with_kanban(Arc<KanbanStore>)` 与 `.with_log_archive(Arc<LogArchiveStore>)` 渐进式挂载；M3 通过 `.with_memory(Arc<dyn MemoryBackend>, MemoryMcpPolicy)`、`.with_bot_events(Arc<BotEventBus>)` 与 `.with_sleep_worker(SleepCycleWorker)` 按需挂载）持有共享配置、只读 `TrackHealthRegistry`、`TelemetrySink` 快照访问器、受限 `skills_dirs` 根目录列表以及共享 `Arc<SecretRedactor>`；通过 `mcp_router(&ControlPlane) -> axum::Router` 挂载 `/mcp`，与 `run_mcp_stdio(url, stdin, stdout, client)` 共享同一套 JSON-RPC 工具语义。
2. **全量脱敏、阻塞隔离与路径禁闭**：
   - 所有 MCP 工具返回文本、结构化 JSON 与错误字符串在序列化出站前**必须**经过 `SecretRedactor::redact` 擦除为 `[GATEWAY_REDACTED_SECRET]`；
   - **`board_claim` 一次性令牌脱敏顺序不变式**：先擦除卡片其余字段，构造并序列化包含原始 `lease_token` 的一次性响应，**随后立即**调用 `redactor.register_secret(&raw_token)` 注册至运行时擦除器，确保客户端首次认领能拿到有效令牌而后续所有日志/回显均自动擦除该令牌；
   - 所有同步 `rusqlite` 操作（`KanbanStore`、`LogArchiveStore`）统一通过 `tokio::task::spawn_blocking` 执行，不阻塞异步 Tokio 工作线程；
   - `skills_read` 必须执行严格规范化路径校验，阻断一切目录穿越（`..`、符号链接逃逸、绝对路径越界）。
3. **M1–M3 渐进挂载范围边界**：
   - 默认实例（未调用 `.with_kanban` / `.with_log_archive` / `.with_memory`）严格保持暴露 3 个 M1 核心工具（`gateway_health`、`skills_list`、`skills_read`）；
   - 挂载 `with_kanban` 后额外暴露 5 个 **Thin Kanban** 工具（`board_list_ready`、`board_claim`、`board_move`、`board_block`、`board_complete`）；
   - 挂载 `with_log_archive` 后额外暴露 `inspect_archived_log(blob_id, start_line, end_line)`；
   - 挂载 `with_memory(Arc<dyn MemoryBackend>, MemoryMcpPolicy)` 后额外暴露 4 个 M3 认知记忆与 **Blackboard** 工具（`memory_search`、`memory_record`、`blackboard_post`、`blackboard_list`）；同时挂载 `with_bot_events` / `with_sleep_worker` 时，`board_move`（`review_rejected == true`）与 `board_complete` 自动非阻塞发布 `GatewayRuntimeEvent::{KanbanReviewRejected, KanbanCardCompleted}` 与 `DistillationEvent::{ReviewRejected, CardCompleted}`。

---

## 2. Streamable HTTP `/mcp` 与 `gw mcp-stdio` 桥接协议

### 2.1 Streamable HTTP 端点（`ANY /mcp`）

- 由 `gw-mcp` 基于 `rmcp::transport::streamable_http_server` 构建并挂入 `gw serve` 共享 Axum 路由的 `/mcp` 路径，默认随服务绑定 `http://127.0.0.1:8787/mcp`。
- 支持标准 MCP 会话初始化（下发与校验 `Mcp-Session-Id`）、`tools/list` 与 `tools/call`，响应形态兼容 `application/json` 与 `text/event-stream` SSE 事件流。

### 2.2 `gw mcp-stdio` 转发协议（`crates/gw-cli` + `crates/gw-mcp`）

供仅支持 `stdio` MCP 传输或配置回退的客户端（如部分官方 CLI 或 `dsh` stdio 回退项）通过 `gw mcp-stdio [--url http://127.0.0.1:8787/mcp]` 接入共享的 `/mcp` 实例：

1. **逐行读取与 HTTP 请求头**：
   - 从 `stdin` 逐行读取单行 JSON-RPC 请求帧，向目标 `--url` 发起 HTTP `POST`，请求头强制携带：
     - `Content-Type: application/json`
     - `Accept: application/json, text/event-stream`
2. **`Mcp-Session-Id` 捕获与持久化**：
   - 捕获首个成功响应（特别是 `initialize` 响应）中的 `Mcp-Session-Id` HTTP 响应头并在进程生命周期内持久化缓存；后续所有经由 `stdio` 转发的 `POST` 请求（如 `notifications/initialized`、`tools/list`、`tools/call`）自动附加 `Mcp-Session-Id: <id>` 请求头。
3. **SSE `data:` 到 NDJSON 解包（Unwrapping）**：
   - 若服务端返回 `Content-Type: application/json`，将 JSON 主体压缩为单行 NDJSON 写入 `stdout`；
   - 若服务端返回 `Content-Type: text/event-stream`，按 WHATWG SSE 规范解析事件块，将每条完整事件内连续的 `data:` 负载拼接后作为单行 JSON-RPC 帧写入 `stdout`（忽略注释心跳与空块），并立即刷新 `stdout`。
4. **会话清理与不可达传输失败行为（Fail-Loud JSON-RPC Error）**：
   - `stdin` 正常到达 EOF 且已建立 `Mcp-Session-Id` 时，尽最大努力向 `--url` 发送 `DELETE`（携带 `Mcp-Session-Id`）释放服务端会话；
   - 当目标 `/mcp` 端口未启动、连接被拒绝、超时或返回非预期 HTTP 传输错误时：
     - 向 `stdout` 输出合法的单行 JSON-RPC 2.0 错误对象（`{"jsonrpc":"2.0","id":<req_id_or_null>,"error":{"code":-32000,"message":"<transport_error>"}}`）；
     - 同步向 `stderr` 记录精简诊断并以**非零退出码**退出进程，避免客户端静默挂死。

---

## 3. Milestone 1 MCP 工具契约与 JSON Schema

### 3.1 `gateway_health`

返回网关实时健康快照（含轨道状态与遥测统计），所有字符串字段经 `SecretRedactor` 擦除。

- **Input Schema**:
  ```json
  {
    "type": "object",
    "properties": {},
    "additionalProperties": false
  }
  ```
- **Output Payload**（`structuredContent` / JSON 文本）：
  ```json
  {
    "status": "ok",
    "service": "agentic-ai-gateway",
    "bind": "127.0.0.1:8787",
    "version": "0.1.0",
    "active_tier": "flagship_minimal",
    "route_trust_level": "verified_3rd",
    "harness_policy": "allow_scoped_write",
    "tracks": [
      {
        "track_id": "nvidia_nim",
        "state": "healthy",
        "configured": true,
        "consecutive_failures": 0,
        "total_requests": 12,
        "failed_requests": 0
      }
    ],
    "telemetry": {
      "total_requests": 12,
      "prompt_tokens": 4800,
      "completion_tokens": 1200,
      "cached_tokens": 600,
      "estimated_cost_usd": 0.0,
      "estimated_savings_usd": 0.0,
      "redactions_count": 0,
      "dropped_telemetry_events": 0
    }
  }
  ```

### 3.2 `skills_list`

扫描配置的 `skills_dirs`（默认 `[".agents/skills"]`），发现包含 `SKILL.md` 的技能目录并返回索引摘要（名称、简短描述与相对路径），支持按关键字不区分大小写过滤。

- **Input Schema**:
  ```json
  {
    "type": "object",
    "properties": {
      "filter": {
        "type": "string",
        "description": "Optional case-insensitive substring filter applied to skill name and description."
      }
    },
    "additionalProperties": false
  }
  ```
- **Output Payload**:
  ```json
  {
    "skills": [
      {
        "name": "tdd",
        "description": "Test-driven development...",
        "relative_path": "tdd/SKILL.md"
      }
    ]
  }
  ```
- **不变式**：若配置目录不存在则跳过返回空列表而不崩溃；绝不读取或暴露非技能目录文件；所有字段经 `SecretRedactor` 擦除。

### 3.3 `skills_read`

按技能名称（或受控相对路径）读取单个 `SKILL.md` 全文并经 `SecretRedactor` 擦除后返回。

- **Input Schema**:
  ```json
  {
    "type": "object",
    "properties": {
      "name": {
        "type": "string",
        "minLength": 1,
        "description": "Canonical skill directory name (e.g., 'tdd')."
      }
    },
    "required": ["name"],
    "additionalProperties": false
  }
  ```
- **Output Payload**:
  ```json
  {
    "name": "tdd",
    "relative_path": "tdd/SKILL.md",
    "content": "---\nname: tdd\n---\n...",
    "truncated": false
  }
  ```
- **路径穿越、容量上限与越界护栏（Path-Traversal & Bounded Read Guard）**：
  1. 拒绝包含 `..`、`/`、`\`、`\0`、盘符（`:`）或空字符串的 `name`（仅接受严格单段安全名称 `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`）；
  2. 对每个已配置的 `skills_dir` 执行 `std::fs::canonicalize` 得到规范根目录 `canon_root`，拼接 `<name>/SKILL.md` 后执行 `std::fs::canonicalize` 得到 `canon_file`，**强制校验 `canon_file.starts_with(&canon_root)`**，彻底拦截符号链接越界读取；
  3. 强制执行 `MAX_SKILL_BYTES`（`256 KiB` / `262144` 字节）有界读取上限，超出时在有效 UTF-8 边界安全截断并置 `truncated: true`；
  4. 非法名称、越界路径或不存在的技能统一返回带 `isError: true` 与结构化 `{ "error": ..., "kind": ... }` 的 MCP 工具错误（所有返回正文与错误消息均经 `SecretRedactor` 擦除）。

## 4. Milestone 2 按需挂载 MCP 工具契约

1. **Thin Kanban 工具集（需 `ControlPlane::with_kanban(Arc<KanbanStore>)`，详细状态机见 [`thin-kanban-workflow.md`](./thin-kanban-workflow.md)）**：
   - `board_list_ready({ scene?, include_blocked? })`：返回 `cards`、`blocked_count` 与 `blocked_cards`（全量经 `SecretRedactor` 擦除且不含 `lease_token_hash`）。
   - `board_claim({ card_id, worktree_id, origin_model_family?, lease_ttl_ms? })`：`worktree_id` 为必填非空字符串；原子认领卡片并签发一次性 `lease_token`，严格遵循 **先构造序列化响应、后 `redactor.register_secret(&raw_token)`** 顺序。
   - `board_move({ card_id, target_column, lease_token?, origin_model_family?, review_rejected?, reason? })`：校验卡片租约及状态机跃迁；进入 `done` 时自动吊销租约。
   - `board_block({ card_id, question, choices, allow_freeform?, reason?, lease_token? })`：转入 `backlog_ask` 并写入结构化 `AskBlocker`，同时吊销活跃租约。
   - `board_complete({ card_id, lease_token?, summary? })`：校验测试/Diff 完结门禁并将卡片移入 `done` 并吊销租约，可选 `summary` 经 `SecretRedactor` 擦除后随响应返回。
2. **归档日志分页工具（需 `ControlPlane::with_log_archive(Arc<LogArchiveStore>)`，详见 [`runtime-guards.md`](./runtime-guards.md)）**：
   - `inspect_archived_log({ blob_id, start_line, end_line })`：`start_line` 与 `end_line` 为必填 1-based 整数；按行区间读取本地折叠归档日志，输出内容与路径消息经 `SecretRedactor` 擦除，越界范围或缺失 `blob_id` 返回结构化 `isError: true`。

## 5. Milestone 3 认知记忆、`Blackboard` 与 `[C1]` MCP 密级水闸契约

当调用 `ControlPlane::with_memory(memory: Arc<dyn MemoryBackend>, policy: MemoryMcpPolicy)`（`MemoryMcpPolicy { mcp_max_classification, mcp_min_write_classification, mcp_trust_level }`，默认 `(InternalL2, InternalL2, Verified3rd)`，支持 `From<&MemoryConfig>`）后，额外暴露 4 个 MCP 工具（详细领域语义见 [`memory-and-classification-sluice.md`](./memory-and-classification-sluice.md) §5）：

1. **工具签名**：
   - `memory_search({ query, project_classification?, lease_token?, kind?, scene?, limit? })`
   - `memory_record({ title, trigger_condition, recommended_fix, project_classification?, lease_token?, kind?, scene?, error_pattern?, negative_snippet?, positive_snippet?, anchor_paths? })`
   - `blackboard_post({ worktree_id, summary, project_classification?, lease_token?, batch_id?, branch_name?, affected_paths?, ttl_ms? })`
   - `blackboard_list({ project_classification?, lease_token?, batch_id?, include_archived? })`
2. **`[C1]` MCP Classification Sluice 强制校验**：
   - **可选 `lease_token` 绑定**：若提供 `lease_token`，通过已挂载 `KanbanStore::validate_lease`（`spawn_blocking`）校验；若 `KanbanStore` 未挂载或租约无效/过期/吊销，立即 **Fail-Closed** 返回 `structured_tool_error("invalid_card_lease", ...)`；校验通过后立即向 `SecretRedactor` 注册该令牌并绑定 `lease_classification = Some(lease.classification)`。
   - **严格枚举解析**：`project_classification`、`kind`（`MemoryKind`）、`scene`（`WorkflowScene`）未知字符串均返回 `structured_tool_error("invalid_argument", ...)`。
   - **Read Ceiling（`memory_search`、`blackboard_list`）**：`ceiling = lease_classification.unwrap_or(policy.mcp_max_classification)`；若 `requested_classification > ceiling`，拒绝越权读取并返回 `structured_tool_error("classification_ceiling_exceeded", ...)`；检索水位线构造为 `SluiceWatermark::new(requested_classification.unwrap_or(ceiling), policy.mcp_trust_level)`（绝不硬编码 `IntranetPrivate`）。
   - **Write Floor（`memory_record`、`blackboard_post`）**：`floor = lease_classification.unwrap_or(policy.mcp_min_write_classification)`；若 `requested_classification < floor`，拒绝降密外泄并返回 `structured_tool_error("classification_downgrade_denied", ...)`；落盘密级取 `requested_classification.unwrap_or(floor)`。
   - **全量脱敏**：所有入站写负载与出站响应 JSON 全量经 `SecretRedactor` 擦除。

<!-- code-anchor: crates/gw-mcp/src/lib.rs -->
<!-- code-anchor: crates/gw-mcp/src/tools/mod.rs -->
<!-- code-anchor: crates/gw-mcp/src/tools/memory.rs -->
<!-- code-anchor: crates/gw-memory/src/lib.rs -->
<!-- code-anchor: crates/gw-bots/src/lib.rs -->
<!-- code-anchor: crates/gw-workflow/src/lib.rs -->
<!-- code-anchor: crates/gw-guards/src/lib.rs -->
<!-- code-anchor: crates/gw-cli/src/main.rs -->
