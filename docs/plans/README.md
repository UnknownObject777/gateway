# 待实现与展开的规划（`docs/plans/`）

本目录集中管理**尚未完全转化为已关闭工单的演进路线图、阶段实施计划、特性展开草案与架构重构债务台账**。

## 目录文件说明

- [`roadmap-milestones.md`](./roadmap-milestones.md)：项目四大阶段里程碑（`Milestone 0`–`Milestone 3`，即 `M0–M3`）及 `M2.5` 双语国际化里程碑的单一权威路线图、核心交付物与 `Agentic-Gateway-Bench` 验收实验规划。
- [`i18n-localization-spec.md`](./i18n-localization-spec.md)：**M2.5 中英双语（`zh-CN` / `en`）国际化与本地化规范**，定义 `@gateway/ui` `*Labels` 接缝、`@gateway/console` 字典与一致性门禁、`gw-proxy` 回退观测台、`gw-cli` 终端战报、严格非本地化区及 4-PR 交付矩阵。
- [`acceptance-spec.md`](./acceptance-spec.md)：基于 2026 真实 Agent 会话语料的 **L0–L4 分层验收规范**与本地只读数据飞轮（`scripts/flywheel_ingest.py` → `data/flywheel/`）操作说明。
- [`architecture-debt-ledger.md`](./architecture-debt-ledger.md)：**架构重构债务棘轮台账**，记录每次运行 `improve-codebase-architecture` 的基线 Commit SHA（`BASELINE_COMMIT`）、非合并提交与代码变更规模统计、采纳的模块深化方案及关联工单/ADR。
- [`contributor-growth-roadmap.md`](./contributor-growth-roadmap.md)：**开源贡献者吸引与第二批垂直切片路线图**，沉淀自 `maximhq/bifrost` 与 `dadrus/heimdall` 调研，按“5 分钟非 Rust 贡献者 → DX/Agent 玩家 → 硬核 Rust 系统贡献者”三层漏斗组织 10 个零付费 Key 可离线验证的开放工单。
- [`phase2-bifrost-class-gateway-blueprint.md`](./phase2-bifrost-class-gateway-blueprint.md)：**第二期（M4–M5）总体蓝图**，规划 Bifrost 级生产五件套（自适应负载均衡、语义故障转移、密级隔离语义缓存、分级预算控制、联邦集中鉴权 MCP Gateway）与 Ratatoskr 独有 Agentic 护城河的诚实对照矩阵及开放切片索引（`#39`–`#80`）。

## 从规划到执行的展开流程

1. **模糊大方向展开**：跨多个会话的复杂特性先通过 `wayfinder` 在 GitHub Issues 创建 `wayfinder:map` 决策地图，逐项消解迷雾（Fog of War），关键结论沉淀至 [`docs/adr/`](../adr/README.md) 与 [`docs/architecture/`](../architecture/README.md)。
2. **特性规格化**：当前会话已收敛的设计通过 `to-spec` 发布为结构化父级 Spec Issue。
3. **垂直切片拆卡**：通过 `to-tickets` 将规划拆解为端到端可独立验证的 Tracer-Bullet 叶子工单，建立原生 `blocked_by` 依赖边并由 `triage` 标记 `ready-for-agent`。
4. **规划归档收口**：当某份专项规划文档对应的全部 GitHub Issues 均合并关闭后，将其稳定契约合入 [`docs/architecture/`](../architecture/README.md) 或 [`docs/adr/`](../adr/README.md)，清理已完成的过程性草稿以保持目录精炼。
