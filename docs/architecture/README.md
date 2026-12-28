# 系统架构与子系统契约（`docs/architecture/`）

本目录承载仓库的**活体系统架构契约（Living Architecture Contracts）**，遵循“边界敲定时前置落盘、代码提交时同提交校准、重构棘轮时全局收口”的双向演进机制。

## 文档分层结构

为支持多 `git worktree` 并发实现而互不冲突，同时降低编码与审查 Subagent 的上下文负载，本目录采用 **“双总纲 + 模块化子系统专题契约”** 结构：

1. **全景总纲（保持精炼，在跨模块集成合并或架构债务棘轮时统一校准）**
   - [`architecture-blueprint.md`](./architecture-blueprint.md)：三层拓扑、双平面解耦、能力自适应编译、极薄看板与常驻拾荒 Bot 的总体架构蓝图（配套示意图 [`../assets/architecture-overview.jpg`](../assets/architecture-overview.jpg)）。
   - [`engineering-spec.md`](./engineering-spec.md)：核心子系统职责划分、五大 `Workflow Scene` 状态契约、`Gateway Bridge` HTTP 扩展头与工程目录总索引。
2. **子系统专题契约（`<subsystem>.md`，随 `wayfinder` 决策孵化、随单工单代码同提交反哺）**
   - 已固化专题契约：
     - [`ui-design-system.md`](./ui-design-system.md)：Open WebUI 同款视觉语言 Token 体系与 `@gateway/ui`（`web/packages/ui`）四层净室组件库公开边界契约。
   - 后续按微内核模块边界独立成篇（如 `core-ir-and-pipeline.md`、`compute-plane-proxy.md`、`control-plane-mcp.md`、`credential-broker.md`、`gateway-bridge-protocol.md` 等）；实现或修改某子系统的工单仅需加载与更新所属的 `<subsystem>.md`。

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
