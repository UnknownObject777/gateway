# Milestone 2 前置接缝调研：跨平台 Tool Lowering、Thin Kanban 状态机与 `@gateway/ui` 嵌入契约

- **调研日期**：2026-12-29
- **关联规范与决策**：[`CODING_STANDARDS.md`](../../CODING_STANDARDS.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)、[`ui-design-system.md`](../architecture/ui-design-system.md)
- **前序调研**：[`dsh-gateway-bridge-contract.md`](./dsh-gateway-bridge-contract.md)、[`2026-12-28-open-webui-design-system-extraction.md`](./2026-12-28-open-webui-design-system-extraction.md)

---

## 1. 一手 `dsh` Shell 工具契约与跨平台 `Tool Lowering` 约束

### 1.1 `dsh` 原生 Shell 工具声明对称性

直接核查 `.reference/deepseek-harness` 源码：
- POSIX 平台（`.reference/deepseek-harness/packages/shell/tool-bash/src/index.ts:L477-499`）：注册工具名为 `"bash"`，核心参数为 `{ command: string (required), description?: string, timeoutMs?: number, workdir?: string }`（按配置可选附加 `run_in_background` 与提权字段）。
- Windows `win32` 平台（`.reference/deepseek-harness/packages/shell/tool-pwsh/src/index.ts:L414-438`）：注册工具名为 `"pwsh"`，刻意镜像对称的完全一致参数面 `{ command: string (required), description?: string, timeoutMs?: number, workdir?: string }`。

因此，网关在 `FlashGuided` 档位下不能把虚拟工具硬编码转译为 POSIX `bash`，必须按请求中的工具声明动态判定 `TargetShell`：
1. 若入站 `request.tools` 包含 `"pwsh"` 且不含 `"bash"` → `TargetShell::Pwsh`；
2. 若入站 `request.tools` 包含 `"bash"` → `TargetShell::Bash`；
3. 二者皆无时检查 `X-Target-Shell`（`bash` | `pwsh`），默认回退 `TargetShell::Bash`。

### 1.2 PowerShell 词法陷阱与 Fail-Closed 转义边界

1. **Unicode 智能引号与行分隔符拦截**：PowerShell 将左/右弯曲单引号（`\u{2018}`、`\u{2019}`、`\u{201A}`、`\u{201B}`）同样识别为单引号字符串定界符，而双引号（`\u{201C}`–`\u{201F}`、`\u{2039}`、`\u{203A}`）及 Unicode 行/段分隔符（`\u{0085}`、`\u{2028}`、`\u{2029}`）以及 NUL / CR / LF（`\0`、`\r`、`\n`）均可破坏单行参数边界。因此必须在任何转义之前**先行 Fail-Closed 拒绝**上述字符。
2. **单引号转义差异**：
   - `TargetShell::Bash`：`'` + `s.replace('\'', "'\\''")` + `'`（POSIX 单引号闭合拼接转义）。
   - `TargetShell::Pwsh`：`'` + `s.replace('\'', "''")` + `'`（PowerShell 单引号双写转义，内部不展开 `$var` 或反引号 `` ` ``）。
3. **前缀 Flag 注入与路径穿越阻断**：`path`、`glob`、`filter`、`package` 严格禁止前导 `-`（防止 `--exec` / `--output` 等参数注入）；`path` 禁止绝对路径（`/`、`\`、盘符 `C:`、UNC `\\`）及 `..` 分段。
4. **与 `companion/dsh-plugin-gateway-bridge/src/lib/shell-classifier.ts` 兼容**：
   - `shell-classifier.ts` 在 `ask` / `tutor` / `review` 场景下执行只读 AST/词法白名单判定：允许 `rg`、`git status/diff/log`、`curl`，拒绝管道写入、文件重定向、反引号（`pwsh`）或反斜杠（`bash`）混淆以及未解码的标志注入。
   - `gw-compiler` 产出的降维命令（`rg -n --fixed-strings ...`、`git status --short ... | head -n / Select-Object -First`、`curl -fsS` / `Invoke-RestMethod -Uri` 等）严格落在只读模式与单引号字面量内；注意 `npm test` / `pnpm test` 在 `pwsh` 下采用 `'--'` 传参以规避 PowerShell 参数解析器吞掉裸 `--`，而 `cargo test` 直接传过滤词以避免 `--` 解析歧义。

---

## 2. Open WebUI 净室 `@gateway/ui` 抽离与 Rust 二进制嵌入架构

### 2.1 净室组件边界与设计 Token 纯洁度

结合 [`2026-12-28-open-webui-design-system-extraction.md`](./2026-12-28-open-webui-design-system-extraction.md)、[`ui-design-system.md`](../architecture/ui-design-system.md) 与 [ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)：
- `web/packages/ui`（`@gateway/ui`）必须严格保持零业务逻辑、零网络请求与零第三方 UI 库依赖，对外仅开放 `.`、`./tokens.css`、`./primitives`、`./layout`、`./agentic` 五个入口，内部焦点陷阱、键盘导航与 `flyAndScale` / `slide` 动效封装于 `src/internal/`。
- `scripts/check.ps1` / `scripts/check.sh` 已有 `Invoke-WebDesignTokenPurityCheck` 阻断 `slate-*` / `zinc-*` / `neutral-*` 灰阶泄漏，要求全部表面使用无彩色 OKLCH `base-0..1000` 与 `--app-bg` / `--app-fg` 混色引擎（支持 `light`、`dark`、`oled-dark`、`high-contrast`）。

### 2.2 Vite `base: '/'`、`gw-proxy/build.rs` 嵌入与 CI 无 Node 回退

核查 `.github/workflows/ci.yml` 与 `.github/workflows/cd.yml`：
- `ci.yml` 中 `gateway-rust` 与 `companion-ts` 两个 Job **并行执行**，即 `gateway-rust` 运行 `cargo test` 时磁盘上可能尚未生成 `web/apps/console/dist/`（`dist/` 亦在 `.gitignore` 中排除）。
- 因此 `web/apps/console` 采用 Vite `base: '/'` 构建至 `web/apps/console/dist`，并由 `crates/gw-proxy/build.rs` 实现双模嵌入：
  1. 始终发出 `cargo:rerun-if-changed=../../web/apps/console/dist` 与确定性排序遍历的文件级重编触发器（路径分隔符统一归一化为 `/`）；
  2. 当 `dist/index.html` 存在时将 `index.html` 与 `assets/*` 嵌入 `$OUT_DIR/embedded_console_assets.rs`（`HAS_EMBEDDED_SPA = true`），由 `gw serve` 单二进制零 Node 依赖直接服务 `GET /`、`GET /console` 与 `GET /assets/{*path}`；
  3. 当 `dist/index.html` 缺失时生成 `HAS_EMBEDDED_SPA = false` 回退至零依赖 `CONSOLE_HTML`，确保无 Node 的 `gateway-rust` CI Job 稳定绿灯；同时在 `.github/workflows/cd.yml` 的 `package-and-release` Job 中保证先构建 `web/` 再执行 `cargo build --release --locked`。

---

## 3. M1 代码基线接缝调研（`gw-core`、`gw-proxy`、`gw-mcp`）

逐行核查 M1 现有源码后锁定以下关键工程接缝与必须修正的约束：

1. **`crates/gw-proxy/src/completions.rs` 6 步管线与 `apply_ir_updates_back` 缺陷**：
   - 现有 `handle_chat_completions`（`L34-102`）在 `validate_inbound_chat_request` 后直接运行 `run_inbound_hooks` 并按 `count_prompt_chars(&body_map)` 计算提示长度，再按 `alias_match` 选择轨道。
   - M2 需将其演进为确定性 6 步顺序：`InboundWorkflowHeaders`（含显式头标记）+ `X-Card-Lease` 校验 → `Tool Output Folding` → `ThrashingTracker` 评估（Stage 1/2/3）→ 目标模型/轨道解析（含 `Spot Escalation` 单轮覆盖、`review` 异构家族检查、`Classification Sluice` 与熔断健康表）→ `Capability-Adaptive Compiler` 编译 → 重算 `prompt_chars` 并进入出站转换。
   - 关键缺陷定位：`apply_ir_updates_back`（`L681-702`）仅在 `ir.tools` / `ir.tool_choice` 为 `Some` 时执行 `insert`，若编译器或中间件清空/剥离了 `tools` 或 `tool_choice`，旧键仍会残留在 `body_map` 中（且需同步清理遗留 `functions` 字段）。M2-T5 必须在 `None` 时显式 `remove`。

2. **`crates/gw-proxy/src/sse/normalizer.rs` 与 `tool_calls.rs` 有状态流式降维接缝**：
   - 现有 `run_outbound_hooks`（`normalizer.rs:L671-685`）仅为即发即弃（fire-and-forget）的观察回调，丢弃钩子修改结果，且 `ToolCallTracker`（`tool_calls.rs:L28-160`）会立即透传工具名称和参数分片。
   - 在 `FlashGuided` 模式下，`Tool Lowering` 必须在参数 JSON 完整闭合后才能校验并转义为 `"bash"`/`"pwsh"`。因此需要在 `gw-proxy/src/sse/` 引入有状态 `ToolLoweringStream`（由 `StreamRunner` / `ToolCallTracker` 驱动）：`TextDelta`、`ReasoningDelta` 与原生工具调用零延迟透传，仅按 `(choice_index, tool_index)` 截留虚拟工具的 `name` 与 `arguments` 分片（硬上限 `65_536` 字节 / `64 KiB`），待槽位切换或流结束/完成时统一执行 Fail-Closed 校验与 Shell 转义并下发标准 `"bash"`/`"pwsh"` `tool_calls` 增量，校验失败或超限时下发 `tool_lowering_validation_failed` 错误帧。

3. **`crates/gw-mcp/src/lib.rs` 可选扩展与 `board_claim` 后置脱敏注册**：
   - M1 集成测试 `crates/gw-mcp/tests/mcp_control_plane.rs:L215-218` 严格断言默认 `ControlPlane::from_runtime` 仅暴露 `["gateway_health", "skills_list", "skills_read"]`。
   - M2 必须保持 `ControlPlane::new` 与 `ControlPlane::from_runtime` 签名与默认行为不变，通过建造者方法 `with_kanban(...)`（激活 5 个 `board_*` 工具）和 `with_log_archive(...)`（激活 `inspect_archived_log`）按需注册工具与路由派发。
   - **`board_claim` 脱敏时序**：生成高熵 `Card Lease` 明文 Token 并仅将 SHA-256 哈希写入 SQLite 后，必须先完成卡片其余字段（`title`、`description` 等）脱敏并序列化好一次性返回载荷，再立即调用 `SecretRedactor::register_secret(&raw_token)`。这样调用方在 `board_claim` 当次响应中可拿到一次明文租约，而后续所有 MCP、HTTP、SSE 与日志输出均自动将该 Token 擦除为 `[GATEWAY_REDACTED_SECRET]`。

4. **SQLite 并发初始化顺序与异步互斥锁纪律**：
   - M1 `crates/gw-core/src/telemetry.rs:L339-345` 当前先执行 `PRAGMA journal_mode = WAL;` 再执行 `PRAGMA busy_timeout = 5000;`。当多连接并发访问共享 `./data/gateway.db` 时，切换/确认 WAL 模式若早于 `busy_timeout` 设置，可能直接触发 `SQLITE_BUSY`。
   - M2 所有 SQLite 存储（`gw-workflow` 的 `cards`、`gw-guards` 的 `archived_logs` 以及 M2-T5 校准 `gw-core` `TelemetrySink`）必须严格**先执行 `PRAGMA busy_timeout = 5000;` 再执行 `PRAGMA journal_mode = WAL;`**；写事务统一使用 `TransactionBehavior::Immediate`，且所有来自异步 Axum / `rmcp` Handler 的同步 `rusqlite` 调用均须包裹在 `tokio::task::spawn_blocking` 中，严禁跨 `.await` 持有 `std::sync::Mutex<Connection>`。

5. **`ThrashingTracker` 显式键隔离与 Stage 3 确定性熔断**：
   - 鬼打墙检测器必须使用有界 LRU（容量 `512`），且仅以显式 `workflow_run_id`（`X-Workflow-Run-Id` 或绑定的 `CardLeaseContext.card_id`）作为状态键——缺失两者时跳过有状态累计，防止无标识请求串池污染。
   - 对尾部连续 `role == "tool"` 结果做请求重试去重（基于 `tool_call_id` + 索引/尾部摘要），使网络重试不会虚增失败计数；第 4 次及以上连续同类失败（Stage 3）由网关**本地确定性短路返回**（附带 `X-Harness-Policy: suspend_thrashing` 响应头，兼容 JSON 与单帧 SSE + `[DONE]`），不浪费额外上游算力调用，并在持有有效 `Card Lease` 时同步将关联看板卡片阻塞至 `backlog_ask` 并吊销租约。
