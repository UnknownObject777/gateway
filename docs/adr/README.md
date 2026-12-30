# 历史决策档案（`docs/adr/`）

本目录是仓库所有关键架构、技术选型、模块接缝与研发治理决策的**唯一历史档案库**（Architecture Decision Records），直接对齐 `domain-modeling`、`improve-codebase-architecture`、`triage`、`to-spec` 等技能的 `docs/adr/` 检索约定。

## 留档准则

1. **三要件准入阈值（全部满足时留档）**：仅当一项决策**同时满足**以下三项条件时新建 ADR：
   - **逆转成本高（Hard to reverse）**：后续推翻重来的迁移或重构代价显著（如核心语言/运行时、存储引擎、公开协议头、核心模块 Seam、密级边界）；
   - **脱离背景令人意外（Surprising without context）**：未来的阅读者在缺少当时约束背景时会疑惑“为什么这样做”；
   - **源于真实方案权衡（Result of a real trade-off）**：存在多个真实可行的候选方案，且基于明确理由做出了取舍。
2. **编号与双向索引**：按严格递增的唯一四位序号命名 `NNNN-<kebab-case-slug>.md`（如 `0004-rust-axum-microkernel.md`），并在下方索引表建立双向一致的相对链接（由 `./scripts/check.ps1` 与 `./scripts/check.sh` 机械校验）。
3. **永久留档与演进替代（Permanent Archive & Superseding）**：所有已落盘 ADR 均作为永久历史档案保留在 `docs/adr/` 与下方总表中。当后续演进需要推翻某项既有 ADR 时，先显式标注冲突（`Contradicts ADR-NNNN`），经确认后新建后续编号 `ADR-MMMM` 阐明新背景与替代权衡，并在旧 ADR 顶部标注 `Status: Superseded by ADR-MMMM`（保留原文件与总表索引记录）。

## 历史决策总表

| 编号 | 决策标题 | 核心结论摘要 |
| :--- | :--- | :--- |
| [ADR-0001](./0001-dual-plane-gateway-and-thin-harness.md) | 双平面网关解耦与极薄本地 Harness 协同架构 | 拆分为本地标准 `MCP Server` 控制/资产平面与无状态 `LLM Proxy API` 算力路由平面；官方 CLI 直连保号仅挂 MCP，后台主力复用裁剪版 `dsh` + 薄桥接插件。 |
| [ADR-0002](./0002-single-core-open-core-storage-split.md) | 单编译微内核 Open-Core 双形态演进策略 | 共用同一高并发编译型流式数据面，通过配置与存储适配器分化个人零依赖版（内嵌 SQLite）与企业治理版（PostgreSQL + Redis + Casbin ABAC）。 |
| [ADR-0003](./0003-matt-workflow-ci-gate-and-architecture-ratchet.md) | Matt 工程闭环、前置 CI/CD 门禁与架构债务重构棘轮 | 确立四道硬性质量制动器：(1) Matt Issue 全链路与无阻塞 `ready-for-agent` 自动认领（`implement-spec`）；(2) 前置 CI/CD 同构门禁与双轴 `code-review` 零问题循环；(3) 真实浏览器 E2E 实机验收附 `https://` 截图并经 `close-issue` 受控关单；(4) 每 5–10 非合并提交且变更 ≥ 2,000 行触发 `improve-codebase-architecture` 棘轮。 |
| [ADR-0004](./0004-rust-axum-microkernel.md) | 采用 Rust (Axum + Tokio) 构建单二进制双平面网关微内核与编译型胶水架构 | 锁定 Rust (`Axum` + `Tokio` + `rmcp` + `Rusqlite` + `keyring` + `aho-corasick`) 构建网关核心，复用 LiteLLM 价格元数据与可选协议 Sidecar，M1 首发锚定 `dsh` 单客户端与 NVIDIA NIM 上游。 |
| [ADR-0005](./0005-open-webui-design-system-and-component-library.md) | 统一采用 Open WebUI 风格视觉语言并自建净室前端组件库（`@gateway/ui`） | 所有可视化前端界面统一采用 Open WebUI 同款无彩色 OKLCH / Oklab 设计语言，在 `web/packages/ui` 下净室自建零业务逻辑耦合的 `@gateway/ui` 组件库，规避上游品牌许可证传染风险。 |
| [ADR-0006](./0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md) | 采用纯 Rust 混合向量检索（SQLite FTS5 + 余弦重排 / pgvector）与零 OpenSSL 企业治理栈 | 在 `unsafe_code = "forbid"` 下以内置 SQLite `FTS5` + 纯 Rust `f32` 余弦混合检索与 `tokio-postgres` (`pgvector`) + `redis` 实现双后端 `MemoryBackend`，并以纯 Rust `casbin`、`jsonwebtoken (rust_crypto)`、先还原后降维的流式可逆脱敏与 OTLP/HTTP JSON 导出器构建企业治理层。 |
