# 静态图表与架构可视化资产（`docs/assets/`）

本目录集中存放被仓库架构蓝图、工程规范与调研报告引用的静态示意图、拓扑图及评测结果可视化文件。

## 资产清单

| 文件名 | 用途说明 | 主要引用文档 |
| :--- | :--- | :--- |
| [`architecture-overview.jpg`](./architecture-overview.jpg) | 三层协同拓扑（`ADE` → `Thin Harness` → 双平面网关 `Control Plane` + `Compute Plane`）全景架构图 | [`AGENTS.md`](../../AGENTS.md)、[`docs/architecture/architecture-blueprint.md`](../architecture/architecture-blueprint.md) |
| `e2e/` | 端到端可视化测试快照与 UI 验收截图归档目录 | 前端与网关端到端验收记录 |

## 维护约定

1. **语义化命名**：按 `<domain-or-subsystem>-<diagram-type>.<ext>`（小写 `kebab-case`，优先使用 `.svg`、`.png` 或 `.jpg`）命名新增图表，并登记至上方资产清单。
2. **相对路径引用**：在 Markdown 文档中统一通过 `./` 或 `../` 相对路径引用本目录资产，由 `./scripts/check.ps1` 与 `./scripts/check.sh` 自动校验引用存活。
