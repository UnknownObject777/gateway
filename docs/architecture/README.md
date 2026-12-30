# 系统架构与子系统契约（`docs/architecture/`）

本目录承载仓库的**活体系统架构契约（Living Architecture Contracts）**，遵循“边界敲定时前置落盘、代码提交时同提交校准、重构棘轮时全局收口”的双向演进机制。

## 文档分层结构

为支持多 `git worktree` 并发实现而互不冲突，同时降低编码与审查 Subagent 的上下文负载，本目录采用 **“双总纲 + 模块化子系统专题契约”** 结构：

1. **全景总纲（保持精炼，在跨模块集成合并或架构债务棘轮时统一校准）**
   - [`architecture-blueprint.md`](./architecture-blueprint.md)：三层拓扑、双平面解耦、能力自适应编译、极薄看板与常驻拾荒 Bot 的总体架构蓝图（配套示意图 [`../assets/architecture-overview.jpg`](../assets/architecture-overview.jpg)）。
   - [`engineering-spec.md`](./engineering-spec.md)：核心子系统职责划分、五大 `Workflow Scene` 状态契约、`Gateway Bridge` HTTP 扩展头与工程目录总索引。
2. **子系统专题契约（`<subsystem>.md`，随 `wayfinder` 决策孵化、随单工单代码同提交反哺）**
   - 已固化专题契约：
     - [`core-ir-and-pipeline.md`](./core-ir-and-pipeline.md)：`gw-core` 领域枚举、IR 模型、Tower 洋葱圈中间件契约、`TrackHealthRegistry`、`TelemetrySink` / `TelemetrySnapshot`、`ModelPricingCatalog` 4 级查找与 `estimated_savings_usd` 公式、YAML 配置与 SQLite DDL。
     - [`credential-broker.md`](./credential-broker.md)：`gw-vault` `vault://` URI 语法、`SecretProvider` 接缝、`keyring` → 环境变量 / `.env` 回退规则、启动预加载与动态重载、以及 `SecretRedactor` SIMD 擦除契约。
     - [`compute-plane-proxy.md`](./compute-plane-proxy.md)：`gw-proxy` HTTP 端点（`/v1/chat/completions`、`/v1/models`、`/healthz`、`/api/kanban/cards*`、`/api/blobs/{blob_id}`、`/api/{memory,blackboard,bots,governance,bench}/*`、`/`、`/console`、`/assets/*`）、严格失败关闭（Fail-Closed）请求头与 `X-Card-Lease` 校验、M2–M3 编译/折叠/防鬼打墙/异构 `review` 与 OIDC/Casbin/Reversible Pseudonymization/OTel/Memory 流水线、有界 SSE IR、`ToolLoweringStream` 及 `build.rs` SPA 内嵌契约。
     - [`control-plane-mcp.md`](./control-plane-mcp.md)：`gw-mcp` `/mcp` Streamable HTTP（`rmcp`）与 `gw mcp-stdio` 桥接协议、M1 基础工具（`gateway_health`、`skills_list`、`skills_read`）、M2 可选挂载工具（`board_*` 看板 5 工具与 `inspect_archived_log`）与 M3 可选挂载工具（`memory_search`、`memory_record`、`blackboard_post`、`blackboard_list`）、单次 `lease_token` 后置注册脱敏顺序及路径逃逸护栏。
     - [`thin-kanban-workflow.md`](./thin-kanban-workflow.md)：`gw-workflow` 极薄看板 SQLite 状态机、租约生命周期与 SHA-256 哈希绑定、`WorkflowScene` 映射与跨模型家族异构 `review` 选择契约。
     - [`capability-compiler.md`](./capability-compiler.md)：`gw-compiler` 能力自适应编译器（`FlagshipMinimal` vs `FlashGuided`）、Prefix Cache 静态前缀锁定、虚拟工具 Schema 与流式/非流式宏降级安全转义契约。
     - [`runtime-guards.md`](./runtime-guards.md)：`gw-guards` 入站超长日志外科手术折叠（`LogArchiveStore` + `blob://`）、三阶 `ThrashingTracker` 与 `Spot Escalation` 状态机及自动阻塞契约。
     - [`gateway-bridge-protocol.md`](./gateway-bridge-protocol.md)：`companion/dsh-plugin-gateway-bridge` Cordis 插件接缝、`@deepseek-ai/dsh-llm-pi-ai/provider` 路由配置、同步请求头缓存（含可选 M2 `X-Card-Lease` / `X-Origin-Model` / `X-Target-Shell`）、作用域 `fetch` 响应头捕获、跨平台物理锁（含 `suspend_thrashing`）及 `gw attach` / `gw report` 契约。
     - [`ui-design-system.md`](./ui-design-system.md)：Open WebUI 同款视觉语言 Token 体系与 `@gateway/ui`（`web/packages/ui`）四层净室组件库及 `@gateway/console` SPA 公开边界契约（随 M2–M3 `web/apps/console/dist` 编译并内嵌至 `gw-proxy`）。
     - [`i18n-localization.md`](./i18n-localization.md)：中英双语（`zh-CN` / `en`）跨层国际化契约，涵盖 `@gateway/ui` `*Labels` 接缝、`@gateway/console` 6 标签页字典与一致性门禁、`gw-cli` `CliLang` 战报与严格非本地化边界。
     - [`memory-and-classification-sluice.md`](./memory-and-classification-sluice.md)：`gw-memory` 双后端 `MemoryBackend`（内置 SQLite `FTS5` + 纯 Rust 余弦重排 vs `PostgreSQL (pgvector)` + `Redis`）、跨 Worktree `Blackboard`、异步 `Sleep Cycle` 蒸馏与 `SluiceWatermark` 双水位 **Classification Sluice** 契约。
     - [`scavenger-bots-and-flywheel.md`](./scavenger-bots-and-flywheel.md)：`gw-bots` 零热路径阻塞事件总线、前台活跃退避 `Scavenger Policy`、五大常驻 **Scavenger Bot** 岗位与 `bot_proposals` / `bot_runs` 四分类人工审批（`gw bot approve` + `ProposalApprovalCard`）契约。
     - [`enterprise-governance-and-dlp.md`](./enterprise-governance-and-dlp.md)：`gw-enterprise` 内嵌 `Casbin` 五元组（含 `egress_mode`）出境与三维配额矩阵、先还原后降维的流式 **Reversible Pseudonymization** 沙箱、`OIDC/SSO` JWT 鉴权、`OpenTelemetry` OTLP/HTTP 追踪导出及 `/api/governance/*` 环回可观测契约。
     - [`agentic-gateway-bench.md`](./agentic-gateway-bench.md)：`gw-bench` **`Agentic-Gateway-Bench`**（实验 A 外骨骼增益、实验 B 混沌上游抗压、实验 C 高并发密级与 **Reversible Pseudonymization** 压测）与 L3/L4 **Shadow Replay** 分流评测契约。

## 契约面边界与分区归属

| 写入本目录并随代码同提交同步（Contract Surface） | 其他内容的权威归属目录 |
| :--- | :--- |
| 模块公开入口签名、核心 Trait / Interface（Seam）与不变式 | 模块私有辅助函数、内部局部结构体与具体算法留在源码实现中 |
| 跨进程通信协议（HTTP 扩展头、SSE 帧归一化状态机、MCP 工具 JSON Schema） | 一手外部源码/协议对比调研归入 [`../research/`](../research/README.md) |
| 持久化存储表结构（SQLite / PostgreSQL DDL）、索引约束与状态机跃迁表 | “为何选 A 放弃 B”的历史方案权衡论证归入 [`../adr/`](../adr/README.md) |
| `configs/` 配置文件结构、`vault://` 引用语法与安全密级水闸判定公式 | 里程碑路线图（`M0–M3`）与待拆卡规划归入 [`../plans/`](../plans/README.md) |

## 双向同步与防漂移机制

1. **前置固化（Wayfinding / Design → Docs）**：在 `wayfinder` 或 `grill-with-docs` 中拍板的模块边界与协议格式，立即写入对应的 `<subsystem>.md`（满足三要件的关键权衡同步记入 [`../adr/`](../adr/README.md)，新领域术语写入 [`../../GLOSSARY.md`](../../GLOSSARY.md)）。
2. **同提交契约反哺（Code → Docs）**：编码过程中调整公开契约面时，在同一提交内同步更新对应 `<subsystem>.md`。每次提交执行的双轴 `code-review`（`Standards` 子 Agent 对照 [`../../CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §5）核验代码与契约文档的一致性：无意偏离在代码中修复，刻意边界演进随契约文档（及必要 ADR）一同提交。
3. **代码锚点机械校验（`pre-push` & CI Gate）**：子系统文档通过 `./` 或 `../` 相对路径链接或 `<!-- code-anchor: relative/path/from/repo/root -->` 绑定真实源码与配置路径。`./scripts/check.ps1` 与 `./scripts/check.sh` 在每次本地校验、`git push` 及 CI 中验证锚点存活，并对触碰契约路径但未更新架构文档的改动输出漂移预警。
