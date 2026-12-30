# 单编译微内核 Open-Core 双形态演进策略

Status: Active (local SQLite vector indexing refined by [ADR-0006](./0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md))

网关核心采用单一编译型高性能异步微内核（Rust 或 Go 洋葱圈流式中间件流水线），通过存储与策略适配器（Seam）分化出两种交付形态：**个人极客开源版**采用单二进制零外部依赖启动（内嵌 `SQLite` + `FTS5` + `sqlite-vec` 与系统原生钥匙串，默认绑定 `127.0.0.1`）；**小团队/企业治理版**复用同一套流式数据面，切换至 `PostgreSQL (pgvector)` + `Redis` + `Casbin` 三维密级配额矩阵与流式 SSE 可逆脱敏沙箱。

## Considered Options

- **基于 Python 构建核心流式代理网关**：生态丰富，但在数千并发长耗时 SSE 流式解析、Aho-Corasick 实时密钥擦除与滑动窗口脱敏还原场景下，运行时内存与 P99 首包附加延迟开销偏高。
- **个人版与企业版维护两套独立代码分支**：极易在协议归一化与上下文编译器迭代中产生行为漂移与双倍维护成本。

## Consequences

- 存储层（`memory` / `kanban`）、凭证层（`vault`）与权限层必须在模块接口处保持高深度（Deep Module）抽象，使测试可通过内存或 SQLite 适配器覆盖核心行为，而本地开发可通过 `deploy/docker-compose.dev.yml` 一键拉起 Postgres/pgvector、Redis 与 Jaeger 验证企业级适配器。
