# `docs/` 知识库与历史档案总索引

本目录按 **调研（Research）**、**历史决策（ADR）**、**待实现规划（Plans）** 与 **系统契约及协作支撑（Architecture / Agents / Assets）** 四大职责分区组织，保持每类事实拥有单一权威归属（Single Source of Truth）。

## 目录分区地图

| 分区目录 | 职责定位 | 归档准入规则 | 关联技能与消费者 |
| :--- | :--- | :--- | :--- |
| [`docs/research/`](./research/README.md) | **调研档案**：一手源码剖析、开源参考仓对照（`.reference/*`）、协议与性能调研 | 直接溯源至官方文档、源码路径或可复现实验数据；命名 `YYYY-MM-DD-<slug>.md` | `research`、`wayfinder`（`wayfinder:research`） |
| [`docs/adr/`](./adr/README.md) | **历史决策档案**：关键架构、技术选型、模块接缝与历史替代方案留档 | 同时满足“逆转成本高、脱离背景令人意外、源于真实方案权衡”三项条件；命名 `NNNN-<slug>.md` | `domain-modeling`、`grill-with-docs`、`improve-codebase-architecture`、`triage` |
| [`docs/plans/`](./plans/README.md) | **待实现展开规划**：里程碑路线图（`M0–M3`）、待拆卡特性规划、架构重构债务台账 | 尚未完全转化为已关闭工单的演进路线、阶段规划与架构深化巡检台账 | `wayfinder`、`to-spec`、`to-tickets`、`improve-codebase-architecture` |
| [`docs/architecture/`](./architecture/README.md) | **系统架构与子系统契约**：双平面全景总纲 + 按模块拆分的 `<subsystem>.md` 活体契约规格 | 边界拍板即落盘、公开契约变更于同一提交由代码反哺；聚焦模块公开契约面与状态机边界 | `wayfinder`、`grill-with-docs`、`implement-spec`、`code-review`、`improve-codebase-architecture` |
| [`docs/agents/`](./agents/workflow.md) | **Agent 工程协作契约**：Matt 研发流、Issue 追踪、标签状态机与领域文档规范 | 供编码与审查 Agent 按需加载的工具链与流程标准 | `setup-matt-pocock-skills`、`implement-spec`、`code-review`、`triage` |
| [`docs/assets/`](./assets/README.md) | **静态图表与媒体资产**：全景架构图、状态流转图与评测可视化文件 | 被 Markdown 文档以相对路径引用的图片或矢量图资产 | 各 Markdown 文档 |

## 文档流转生命周期

1. **调研先行**：面对未知协议或外部组件，通过 `research` 技能产出一手调研报告，落盘至 [`docs/research/`](./research/README.md)。
2. **拍板留档与契约固化**：在 `grill-with-docs`、`wayfinder` 或 `improve-codebase-architecture` 中敲定的关键权衡写入 [`docs/adr/`](./adr/README.md)，新领域词汇同步写入 [`GLOSSARY.md`](../GLOSSARY.md)，已敲定的模块接缝与协议规格沉淀至 [`docs/architecture/`](./architecture/README.md) 下的子系统契约文档。
3. **规划拆卡**：宏观路线图（`M0–M3`）与阶段规划维护在 [`docs/plans/`](./plans/README.md)；进入实施前通过 `to-spec` 与 `to-tickets` 拆解为 GitHub Issues 垂直切片并打上 `ready-for-agent`。
4. **交付反哺与重构棘轮**：按 [`docs/agents/workflow.md`](./agents/workflow.md) 自动认领前沿工单、执行 `implement-spec` 与每次提交双轴 `code-review`——改动模块公开契约面时在同一提交同步更新对应 `docs/architecture/<subsystem>.md`（由 `Standards` 审查子 Agent 与 `scripts/check` 代码锚点门禁双重校验）；每累计 5–10 个非合并提交且非文档/非锁文件代码变更达 2,000 行以上时触发 `improve-codebase-architecture`，并在专用台账提交中推进 [`docs/plans/architecture-debt-ledger.md`](./plans/architecture-debt-ledger.md) 的 `BASELINE_COMMIT`。
