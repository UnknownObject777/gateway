# Thin Harness 伴侣桥接协议与接入契约（`gateway-bridge-protocol`）

本契约定义 `companion/dsh-plugin-gateway-bridge`（领域概念：**Gateway Bridge**）在 `deepseek-harness`（`dsh`，即 **Thin Harness**）Cordis 微内核中的公开插件接缝、`@deepseek-ai/dsh-llm-pi-ai/provider` 路由配置、同步请求头注入、作用域 `globalThis.fetch` 响应头捕获、跨平台物理读写锁、`mcp-manager` 非覆盖挂载，以及 `gw attach` / `gw report` CLI 编排契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **一手调研溯源**：[`docs/research/dsh-gateway-bridge-contract.md`](../research/dsh-gateway-bridge-contract.md)
- **当前代码锚点**：[`companion/dsh-plugin-gateway-bridge/src/index.ts`](../../companion/dsh-plugin-gateway-bridge/src/index.ts)、[`companion/dsh-plugin-gateway-bridge/package.json`](../../companion/dsh-plugin-gateway-bridge/package.json)、[`crates/gw-cli/src/main.rs`](../../crates/gw-cli/src/main.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **极薄深模块边界**：
   - `companion/dsh-plugin-gateway-bridge` 仅通过 `src/index.ts` 导出最小公开接口（Cordis 插件元数据 `name`、`Config`、`apply` 以及无宿主依赖的纯核心工厂 `createGatewayBridge(config)`），内部头状态缓存、URL 作用域 `fetch` 包装与跨平台 Shell 命令分类器全部封装在 `src/lib/` 私有模块中。
2. **禁止覆写现有路由与 MCP 字典**：
   - 严禁覆盖 `llm-pi-ai.config.providers` 或 `mcp-manager.config.servers`；所有挂载均使用独立行（`@deepseek-ai/dsh-llm-pi-ai/provider`、`@deepseek-ai/dsh-mcp-manager/server` / `ctx.mcpManager.register`）或原子读改写合并（Read-Modify-Write）。
3. **热路径零异步阻塞**：
   - `'llm-pi-ai/request-headers'` 为严格同步 Waterfall 钩子，仅允许执行 `O(1)` 内存快照读取，严禁在钩子内执行异步 I/O 或派生 `git` 子进程。

---

## 2. `dsh-plugin-gateway-bridge` Cordis 插件与核心接缝

### 2.1 公开导出契约（`src/index.ts`）

- **纯核心接口（已于 M0 落地，M1 扩展并保持向后兼容）**：
  - `name = 'gateway-bridge'`
  - `inject = []`（顶层保持空数组以确保缺少 `mcpManager` 的极简组合仍可激活；运行时通过可选 `ctx.inject(['mcpManager'], ...)` 或 `ctx.get?.('mcpManager')` 挂载 MCP）
  - `createGatewayBridge(config: BridgeConfig): GatewayBridge`（除 `buildRequestHeaders(diagnostics?, request?)` 与 `evaluateToolGuard(toolName, policy, input?)` 外，提供 `updateDiagnostics`、`setScene`、`setClassification`、`setRunId`、`setWorktreeId`、`setCardLease`、`setOriginModel`、`setTargetShell`、`getState`、`getPolicyState`、`attach(ctx)` 控制方法）
- **Cordis 运行时插件入口（M1/M2 扩展导出）**：
  - `Config`（Standard Schema V1 校验器）：
    - `gatewayUrl: string`（默认 `'http://127.0.0.1:8787'`，自动规范化去除末尾 `/`）
    - `scene: WorkflowScene`（默认 `'refactor'`）
    - `classification: ProjectClassification`（默认 `'internal_L2'`）
    - `worktreeId?: string`
    - `runId?: string`
    - `cardLease?: string`（可选 M2 `X-Card-Lease` 租约令牌）
    - `originModel?: string`（可选 M2 `X-Origin-Model` 异构审查来源模型）
    - `targetShell?: 'bash' | 'pwsh'`（可选 M2 `X-Target-Shell` 宏降级目标壳提示）
    - `registerMcp?: boolean`（默认 `true`，仅在已加载 `mcpManager` 且未重复注册时注册 `'gateway'`）
  - `apply(ctx, config?)`：注册以下四项运行时能力并通过 `ctx.effect` 管理清理生命周期，同时在支持 `ctx.provide` 时注册 `'gatewayBridge'` 控制器服务并监听 `gateway-bridge/*` 与 `diagnostics/update` / `lsp/diagnostics` 事件以异步维护内存缓存。

### 2.2 `@deepseek-ai/dsh-llm-pi-ai/provider` 独立路由行契约

挂载在 `$DSH_HOME/cordis.patch.yml` 的独立 `provider` 行配置必须满足以下精确约束：

| 字段 | 强制契约值 | 原因与不变式 |
| :--- | :--- | :--- |
| `provider` | `'gateway'` | 非空路由标识 |
| `api` | `'openai-completions'` | 对应 `gw-proxy` `/v1/chat/completions` |
| `baseURL` | `'http://127.0.0.1:8787/v1'`（或 `<gateway-url>/v1`） | 未收录路由必须显式指定 `baseURL` |
| `models` | 显式非空模型对象数组 `[{ id: 'flagship-default', ... }]` | `dsh` 对未收录路由禁止空 `models` 或 `modelOverrides` |
| `retryPolicy` | `{ mode: 'normal', maxRetries: 0 }` | 关闭 `dsh-llm-retry` 客户端盲目重试，交由 `gw-proxy` 熔断器统一调度 |
| `apiKeyEnv` | **必须省略（`undefined`）** | 防止 `llm-pi-ai` 在本地环回无环境变量时提前抛出 `MISSING_CREDENTIAL`；真实密钥由 `gw-vault` 代填 |

### 2.3 同步 `'llm-pi-ai/request-headers'` 与诊断缓存

- **挂钩条件**：仅当 `request.provider === 'gateway'` 或 `request.baseURL` 前缀匹配配置的 `<gatewayUrl>/v1` 时注入扩展头；随后调用 `return next()`，不保留 `Headers` 引用，异常时避免向 `Headers` 写入含 `\r`/`\n` 的非法字符。
- **注入头字段**：
  - `X-Workflow-Run-Id`（来自内存运行映射或 `config.runId`）
  - `X-Workflow-Scene`（`ask | tutor | refactor | review | migration`）
  - `X-Project-Classification`（`public_L1 | internal_L2 | secret_L3`）
  - `X-Worktree-Id`（可选）
  - `X-Card-Lease`（可选 M2 卡片租约令牌）
  - `X-Origin-Model`（可选 M2 源编码模型/家族提示，用于 `review` 异构排异）
  - `X-Target-Shell`（可选 M2 `bash | pwsh`）
  - `X-Local-Diagnostics`（格式化为 `lsp_errors=<int>;git_dirty=<true|false>`）
- **`DiagnosticsCache` 异步刷新机制**：
  - 在插件初始化及后续工具执行完成（如 `'tools/result'`）或后台定时/诊断回调中**异步更新**内存中的 `{ lspErrors, gitDirty }` 快照；`'llm-pi-ai/request-headers'` 仅同步读取当前缓存快照。

### 2.4 作用域 `globalThis.fetch` 响应头捕获

因 `PiAiAdapter` 的 `StreamChunk` 与 `'llm/stream'` 不暴露 HTTP 响应头，插件在 `ctx.effect` 内安装 URL 作用域 `fetch` 包装器：

1. **URL 前缀作用域**：解析 `input`（`string | URL | Request`）的完整 URL；若不以规范化 `gatewayUrl`（去除末尾 `/`）开头，零分配直接透传 `originalFetch(input, init)`。
2. **无损读取响应策略头**：对命中网关前缀的响应，在返回原始 `Response` 对象（**绝不读取或克隆 `response.body` SSE 流**）前，提取：
   - `X-Harness-Policy`（校验属于 `lock_file_edit | allow_scoped_write | suspend_thrashing` 后更新插件策略缓存）
   - `X-Active-Tier`
   - `X-Route-Trust-Level`
3. **确定性还原**：`ctx.effect` 清理回调在插件卸载/重载时恢复原始 `globalThis.fetch`。

### 2.5 `'tools/pre-execute'` 跨平台物理读写锁

插件在 `'tools/pre-execute'`（Waterfall 钩子）中依据当前有效 `scene` 与最近捕获的 `X-Harness-Policy` 返回允许（委托 `next()`）或硬拒绝（`{ kind: 'deny', reason, info: { name: 'GatewayPolicyLockError', code: 'GATEWAY_LOCK_DENIED' } }`）：

| 触发条件 | 覆盖工具（名称小写归一化） | 物理阻断行为 |
| :--- | :--- | :--- |
| **`scene ∈ {'ask', 'tutor', 'review'}`** 或 **`policy ∈ {'lock_file_edit', 'suspend_thrashing'}`** | `edit`、`write`、`apply_patch` | 一律物理拒绝，禁止任何文件落盘修改 |
| **`scene === 'review'`** | `bash`（Linux/macOS）与 **`pwsh`**（Windows `win32`） | **`edit: deny` 且 `shell: deny`**：无条件拒绝所有 Shell 调用（包括只读命令） |
| **`scene ∈ {'ask', 'tutor'}`** 或 **`policy ∈ {'lock_file_edit', 'suspend_thrashing'}`** | `bash` 与 Windows **`pwsh`** | 放行明确只读命令及 `2>&1` / `>&2` / `1>&2` 描述符复制；**Fail-Closed 拒绝**：空命令、串联管线/子壳夹带写操作、输出重定向（`>`、`>>`、`1>`、`2>`、`*>`）、`tee`/`Tee-Object`、POSIX 变更命令（`rm`/`mv`/`cp`/`mkdir`/`rmdir`/`touch`/`chmod`/`chown`/`ln`/`dd`/`truncate`/`install`/`sed -i`/`perl -i`/`git add|commit|checkout|reset|clean|rebase|merge|cherry-pick|apply|push`/`npm|pnpm|yarn|cargo install|add|remove`）及 PowerShell 变更 Cmdlet/别名（大小写不敏感：`Set-Content`/`sc`、`Out-File`、`Add-Content`/`ac`、`Remove-Item`/`rm`/`del`/`ri`/`rd`、`Move-Item`/`mv`/`mi`、`Copy-Item`/`cp`/`ci`、`New-Item`/`ni`/`md`/`mkdir`、`Clear-Content`/`clc`、`Rename-Item`/`ren`/`rni`、`Tee-Object`/`tee`、`[System.IO.File]::Write*|Append*|Delete*`、`cmd /c`/`powershell -Command` 等） |
| **`scene ∈ {'refactor', 'migration'}`** 且 `policy === 'allow_scoped_write'` | 以上全部 | 放行给 `next()` |

### 2.6 `mcp-manager` 非覆盖挂载

- **方式 A（插件动态注册，推荐默认）**：在插件内通过可选依赖注入 `ctx.inject(['mcpManager'], ...)` 调用 `mcpManager.register('gateway', { transport: 'streamable-http', url: '<gatewayUrl>/mcp' })`（若 `'gateway'` 已在配置中声明则幂等跳过，避免冲突报错）。
- **方式 B（配置声明行或安全合并）**：在 `cordis.patch.yml` 使用 `@deepseek-ai/dsh-mcp-manager/server` 独立行，或以读改写合并 `mcp-manager.servers.gateway`；禁止直接覆盖整张 `mcp-manager.config.servers` 字典。

---

## 3. `gw attach` 与 `gw report` CLI 契约

### 3.1 `gw attach --detect [--dry-run] [--apply] [--dsh-home <path>] [--gateway-url http://127.0.0.1:8787] [--plugin-path <path>] [--db <path>]`

| 目标客户端 | 探测路径 | `--apply` 原子写入行为（Temp File + Atomic Rename，保留原有配置） |
| :--- | :--- | :--- |
| **`dsh`（Thin Harness）** | `--dsh-home` -> `$DSH_HOME` -> `~/.dsh` | 解析/初始化顶级 YAML 数组文件 `$DSH_HOME/cordis.patch.yml`；幂等 Upsert：<br>1. 本地插件条目 `id: gateway-bridge`（解析到 `companion/dsh-plugin-gateway-bridge/dist/index.js` 的绝对路径 / `file://` URL）；<br>2. 独立路由行 `id: llm-pi-ai-gateway`（`@deepseek-ai/dsh-llm-pi-ai/provider`，包含 `provider: 'gateway'`、`api: 'openai-completions'`、`baseURL: '<gateway-url>/v1'`、非空 `models`、`retryPolicy: { mode: 'normal', maxRetries: 0 }`，**无 `apiKeyEnv`**）；<br>3. 按非覆盖模式确保 `gateway` MCP（`streamable-http` `<gateway-url>/mcp`）可用且不冲突。 |
| **Claude Code** | `~/.claude.json` | 安全读改写合并 `mcpServers.gateway`（`type: "http"` 或适配 `gw mcp-stdio`），保留现有 `mcpServers` 条目。 |
| **Codex CLI** | `~/.codex/config.toml` | 使用 `toml_edit` 无损保留注释与现有 `[mcp_servers.*]` 表，合并 `[mcp_servers.gateway]`（指向 `<gateway-url>/mcp` 或 `gw mcp-stdio`）。 |
| **Gemini CLI** | `~/.gemini/settings.json` | 安全读改写合并 `mcpServers.gateway`，保留用户现有配置。 |

- `--dry-run` 仅计算并打印预期变更摘要，不修改磁盘文件。

### 3.2 `gw report [--db ./data/gateway.db] [--json] [--lang <en|zh>]` 与 `gw serve [--lang <en|zh>]`

- 从 SQLite `telemetry_events` 读取汇总（与 `TelemetrySnapshot` 对齐）：`total_requests`、`prompt_tokens`、`completion_tokens`、`cached_tokens`、`estimated_cost_usd`、`estimated_savings_usd`、`redactions_count` 以及按 `track_id` 聚合的请求/失败分布。
- **双语终端战报与 `GW_LANG` 回退**：`gw report` 与 `gw serve` 均接受 `--lang <en|zh>`（同时兼容 `en-US`/`en_us`、`zh-CN`/`zh_cn`，忽略大小写与首尾空白）并读取 `GW_LANG` 环境变量，按 `--lang` > `GW_LANG` > `en` 解析；显式传入空值或未识别语言代码时按 Fail-Closed 语义返回 `CliError::InvalidArgument`（`gw serve` 在绑定 TCP 端口前完成校验）。
- **机器输出与脱敏不变式**：指定 `--json` 时输出稳定单对象 JSON（在 `--lang en` / `--lang zh` / `GW_LANG=zh-CN` 下字节级完全一致）；人类可读终端战报及 `gw serve` 收到 `Ctrl+C` 优雅停机打印的同构终端战报均统一经过 `SecretRedactor`（`[GATEWAY_REDACTED_SECRET]`）脱敏。

<!-- code-anchor: companion/dsh-plugin-gateway-bridge/src/index.ts -->
<!-- code-anchor: companion/dsh-plugin-gateway-bridge/package.json -->
<!-- code-anchor: crates/gw-cli/src/main.rs -->
<!-- code-anchor: crates/gw-cli/src/cli.rs -->
<!-- code-anchor: crates/gw-cli/src/report.rs -->
<!-- code-anchor: crates/gw-cli/src/serve.rs -->
