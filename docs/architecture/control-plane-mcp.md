# 资产与控制平面契约（`control-plane-mcp`）

本契约定义 `gw-mcp`（领域概念：**Control Plane**）的 Streamable HTTP `/mcp` 服务端（基于 `rmcp`）、`gw mcp-stdio` 本地标准输入输出桥接协议，以及 Milestone 1 暴露的三个标准 MCP 工具契约与安全护栏。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **一手调研溯源**：[`docs/research/dsh-gateway-bridge-contract.md`](../research/dsh-gateway-bridge-contract.md)
- **当前代码锚点**：[`crates/gw-mcp/src/lib.rs`](../../crates/gw-mcp/src/lib.rs)、[`crates/gw-cli/src/main.rs`](../../crates/gw-cli/src/main.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **双传输统一核心（Single `ControlPlane` Seam）**：
   - `ControlPlane`（通过 `ControlPlane::new` 或 `ControlPlane::from_runtime(bind_addr, skills_dirs, track_health, telemetry, redactor)` 构造）持有共享配置、只读 `TrackHealthRegistry`、`TelemetrySink` 快照访问器、受限 `skills_dirs` 根目录列表以及共享 `Arc<SecretRedactor>`；通过 `mcp_router(&ControlPlane) -> axum::Router` 挂载 `/mcp`，与 `run_mcp_stdio(url, stdin, stdout, client)` 共享同一套 JSON-RPC 工具语义。
2. **全量脱敏与路径禁闭**：
   - 所有 MCP 工具返回文本、结构化 JSON 与错误字符串在序列化出站前**必须**经过 `SecretRedactor::redact` 擦除为 `[GATEWAY_REDACTED_SECRET]`；
   - `skills_read` 必须执行严格规范化路径校验，阻断一切目录穿越（`..`、符号链接逃逸、绝对路径越界）。
3. **M1 范围边界**：
   - M1 仅交付 `gateway_health`、`skills_list`、`skills_read` 三个核心工具；**Thin Kanban**（`board_*`）、`Blackboard`、长期记忆与多模态 OCR 工具（`vision/understand`、`ocr/document-parse`）归属 M2/M3，不在 M1 注册。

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

<!-- code-anchor: crates/gw-mcp/src/lib.rs -->
<!-- code-anchor: crates/gw-cli/src/main.rs -->
