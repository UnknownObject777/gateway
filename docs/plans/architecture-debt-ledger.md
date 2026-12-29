# 架构重构债务棘轮台账（Architecture Debt Ratchet Ledger）

本台账配合 `improve-codebase-architecture` 技能与本地/CI 棘轮门禁（`scripts/check.ps1` / `scripts/check.sh`）运作，持续深化模块边界并控制高并发 Agent 落码过程中的架构熵增。

## 触发与门禁规则

统计自下方 **`BASELINE_COMMIT`**（须为当前 `HEAD` 的有效祖先提交）起至 `HEAD` 的**非合并提交数**（`git rev-list --no-merges --count <BASELINE_COMMIT>..HEAD`）与**非文档/非显式锁文件代码变更行数**（排除 `docs/**`、`*.md`、`Cargo.lock`、`package-lock.json`、`pnpm-lock.yaml`、`yarn.lock`、`bun.lock`、`bun.lockb` 后的 `insertions + deletions`）：

- **预警窗口（5–9 个非合并提交 且 代码变更 ≥ 2,000 行）**：门禁脚本输出显式预警；当前集成任务收尾后暂停认领新功能 Issue，执行 `improve-codebase-architecture`。
- **硬性阻断（≥ 10 个非合并提交 且 代码变更 ≥ 2,000 行）**：本地门禁与 GitHub CI 阻断推送，直至完成一次 `improve-codebase-architecture` 巡检并落地模块深化重构（或拆出高优深化重构工单闭环）、归档必要的 ADR。
- **基线推进协议（Dedicated Ledger Commit）**：架构深化重构代码提交落盘后，紧随其后创建一个**独立的台账更新提交**，将下方 `BASELINE_COMMIT` 更新为该已完成重构提交的完整 Commit SHA 并追加巡检记录，使本次重构自身的变更行数不计入下一轮 5–10 提交窗口。

<!-- 机器可读基线标记：每次完成架构深化重构提交后，在紧随其后的专用台账提交中更新为该重构提交的 SHA -->
`BASELINE_COMMIT: 19d9ff150045bf1aa9177aaef5fe655f99a2db57`

## 历史架构深化巡检记录

| 日期 | 基线区间 | 代码变更规模 | 核心发现与模块深化决策 | 关联 ADR / Issues |
| :--- | :--- | :--- | :--- | :--- |
| 2026-12-28 | `b94d888..cdc638b` | 初始化基线（0 行源码） | 确立双平面微内核边界、深模块标准与 5–10 非合并提交 / 2,000 行重构棘轮门禁 | [ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md), [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md) |
| 2026-12-28 | `cdc638b..06951a3` | 5,868 行非文档变更（10 个非合并提交） | 完成 M0 骨架（`gw-{core,vault,proxy,mcp,cli}` + `dsh-plugin-gateway-bridge`）与 M1 Wayfinder 契约审计：各包均保持极小根入口、私有内部实现与显式依赖注入（`SecretProvider` 保留测试/钥匙串接缝，拒绝过早将 `serde_json` 引入 `gw-core`/`gw-vault`），同步修正 `'tools/pre-execute'` 事件名与子系统契约引用 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), [ADR-0004](../adr/0004-rust-axum-microkernel.md) |
| 2026-12-28 | `06951a3..34f7e84` | 16,885 行非文档变更（含 M1 T1..T4 15,050+ 行，15 个非合并提交） | 完成 M1 核心与伴侣桥接（`#7`–`#10`）合并后的深化巡检：将 `crates/gw-proxy/src/sse.rs`（1,351 行）拆分为私有子模块 `sse/{mod,splitter,think,tool_calls,normalizer}.rs`（封装 `ToolCallTracker` 与 `id` 轮转尾冲刷）；将 `companion/dsh-plugin-gateway-bridge/src/lib/shell-classifier.ts`（1,015 行）拆分为词法扫描（`shell-lex.ts`）与命令策略（`shell-classifier.ts`）；加固 `gw-vault::SecretResolution` 的 `Debug` 实现以脱敏 `[REDACTED]` 明文值 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), #7, #8, #9, #10 |
| 2026-12-28 | `34f7e84..5d11678` | 7,214 行非文档变更（含 M1 T5/T6 与 Gate 2 加固，10 个非合并提交） | 完成 M1 CLI/E2E（`#11`–`#12`）与 Gate 2 深度加固：重构 `gw-vault::StreamingRedactor` 为未脱敏 `pending` 单扫描模型并实现 `SecretRedactor` 对已有 `[GATEWAY_REDACTED_SECRET]` 标记的幂等跳过与防前缀/移位泄露；在 `gw-proxy` 消除非 JSON 上游错误二次擦除；全面加固 `dsh-plugin-gateway-bridge`（`case...in` 与 `pwsh` 注释词法解析、环境变量执行钩子拦截、`sed` POSIX 括号类与 `awk` 转义解码、严格 `git` 只读白名单及 `pwsh` 缩写参数/`curl` 别名检查），并同步全量 M1 架构总纲与子系统契约 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), #11, #12 |
| 2026-12-29 | `5d11678..b2ea676` | 18,231 行非文档变更（含 M2 Wave 1 `#14`–`#17` 及深化重构，11 个非合并提交） | 完成 M2 Wave 1（`#14`–`#17`）模块深化巡检：保持 `gw-workflow`、`gw-compiler`、`gw-guards` 根入口与 `@gateway/ui` 公开契约 100% 不变；将 `crates/gw-workflow/src/db.rs`（1,202 行）拆分为私有 `db/{mod,schema,queries,transitions}.rs`；将 `crates/gw-compiler/src/virtual_tools.rs`（815 行）拆分为私有 `virtual_tools/{mod,schemas,lowering,accumulator}.rs`；将 `crates/gw-guards/src/thrashing.rs`（634 行）拆分为私有 `thrashing/{mod,fingerprint,verdict}.rs`；将 `web/apps/console/src/App.svelte`（856 行）拆分为 `lib/theme-state.ts` 与 `components/{TelemetryGrid,KanbanTab,TracksTab,ModelsMcpTab,CardDialogs}.svelte`，保持零禁用灰度类名与零内部深层导入 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), [ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md), #14, #15, #16, #17 |
| 2026-12-29 | `b2ea676..745f03a` | 5,713+ 行非文档变更（含 M2 Wave 2 `#18` 及深化重构，5 个非合并提交） | 完成 M2 Wave 2（`#18`）模块深化巡检：保持 `gw-proxy`、`gw-mcp` 根入口与 HTTP/SSE/MCP 契约 100% 不变；将 `crates/gw-proxy/src/completions.rs`（1,561 行）拆分为私有 `completions/{mod,pipeline,guards_and_lease,routing,lowering,upstream}.rs` 并统一 `attach_gateway_headers`；将 `crates/gw-mcp/src/tools.rs`（598 行）拆分为私有 `tools/{mod,kanban,logs_and_skills}.rs`；核验 `gw-proxy/src/api.rs` 与 `docs/architecture/{compute-plane-proxy,control-plane-mcp}.md` 零边界泄漏、零生产 `.unwrap()`/`.expect()`/`panic!()`，同步更新 `tools/mod.rs` 代码锚点 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), [ADR-0004](../adr/0004-rust-axum-microkernel.md), #18 |
| 2026-12-30 | `745f03a..19d9ff1` | 16,100+ 行非文档变更（含 M2 收尾及 M3 Wave 1 `#22`–`#24` 与深化重构，9 个非合并提交） | 完成 M3 Wave 1（`#22` `gw-memory`、`#23` `gw-bots`、`#24` `gw-enterprise`）模块深化巡检：消除跨包枚举漂移，将 `PseudonymRuleKind`（`Literal` 兼容 `"identifier"` 别名、`Domain`）上提至共享领域内核 `gw-core` 并由 `gw-bots` 与 `gw-enterprise` 统一重导出；将 `crates/gw-bots/src/bots/flywheel_eval.rs`（556 行）拆分为私有 `bots/{shadow_replay,flywheel_eval}.rs`，将 `sre_finops.rs`（514 行）拆分为私有 `bots/{canary_transport,sre_finops}.rs`，将 `BOTS_SCHEMA_SQL` 收窄为 `pub(crate)` 隐藏原始 DDL，并将 `gw-memory` 测试适配器抽离至 `postgres_redis_fake.rs`（全部源码文件 `< 480` 行），同步校准 `docs/architecture/engineering-spec.md` 全景目录锚点 | [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md), [ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md), #22, #23, #24 |
