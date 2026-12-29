# 采用纯 Rust 混合向量检索（SQLite FTS5 + 余弦重排 / pgvector）与零 OpenSSL 企业治理栈

Status: Active (refines [ADR-0002](./0002-single-core-open-core-storage-split.md) local SQLite vector indexing mechanism)

在保持 [ADR-0002](./0002-single-core-open-core-storage-split.md) 单编译微内核 Open-Core 双形态拆分完全有效的前提下，本决策对 [ADR-0002](./0002-single-core-open-core-storage-split.md) 个人极客版的本地 SQLite 向量检索实现机制做出局部细化与修正：为严格遵守工作区 `unsafe_code = "forbid"` 与单二进制跨平台零外部 C 动态库依赖（参见 [`m3-memory-bots-enterprise-and-bench-seams.md`](../research/m3-memory-bots-enterprise-and-bench-seams.md)），弃用需要 C FFI 扩展加载的 `sqlite-vec`，改用 `rusqlite`（`bundled` 默认已开启 `-DSQLITE_ENABLE_FTS5`）内置 `FTS5` 全文检索搭配 L2 归一化 `f32` 小端 BLOB 纯 Rust 余弦重排（混合检索）；企业治理版继续通过统一 `MemoryBackend` 接缝切换至 `tokio-postgres`（对接 `pgvector` `<=>` 算子）+ `redis`（`tokio-comp`）。企业治理与可观测栈统一选用纯 Rust `casbin`、`jsonwebtoken`（`rust_crypto` 后端）、Aho-Corasick 有界滑动窗口 `Reversible Pseudonymization`（严格在流式还原与 JSON 安全转义之后再执行 `Tool Lowering` 参数校验与 Shell 转义）以及基于 `reqwest`（`rustls-tls`）的异步非阻塞 OTLP/HTTP JSON（`/v1/traces`）导出器。

## Considered Options

- **通过 `sqlite3_load_extension` 动态加载或 CGO/FFI 静态桥接 `sqlite-vec` C 扩展（[ADR-0002](./0002-single-core-open-core-storage-split.md) 早期设想）**：可在 SQLite SQL 层直接编写虚拟表向量近邻语法，但动态扩展加载在 Rust 中必须开启 `unsafe` FFI 接口（直接违背工作区 `unsafe_code = "forbid"` 硬约束），且跨平台分发 `.dll`/`.so` 破坏单二进制零依赖体验；对于个人版数千至数万条项目级蒸馏记忆，`FTS5` BM25 召回结合纯 Rust 连续 `f32` 切片余弦计算可在亚毫秒内完成且无任何 FFI 内存风险。
- **引入 `tonic` + `opentelemetry-otlp` gRPC 与 OpenSSL/`aws-lc-rs` 密码学栈**：生态常见，但引入 `protoc` / CMake / NASM / `libssl-dev` 原生构建链会显著拖慢跨平台编译并破坏无 OpenSSL 的轻量 CI 环境，而 Jaeger `1.62+` 原生支持标准 OTLP/HTTP JSON `POST /v1/traces`（端口 `4318`），`jsonwebtoken` 的 `rust_crypto` 后端亦可在纯 Rust 下完成 JWT/JWK 验签。

## Consequences

- 在保持 [ADR-0002](./0002-single-core-open-core-storage-split.md) Open-Core 双形态架构不变的同时，完整保留 `gw` 单二进制在 Windows MSVC 与 Linux 下的零 `unsafe`、零 OpenSSL 系统库依赖和确定性离线测试能力，并通过 `MemoryBackend` 与 `deploy/docker-compose.dev.yml`（`pgvector:pg16`、`redis:7`、`jaeger:1.62`）完整覆盖个人 SQLite 与企业 PostgreSQL + Redis 双形态契约。
- 严格固化入站流式与非流式响应的纵深防御顺序（`SecretRedactor` 密钥擦除 → `StreamingPseudonymRestorer` 占位符还原与工具参数 JSON 字符串转义及槽位 `finish()` 冲刷 → `Tool Lowering` Fail-Closed 参数白名单与单引号转义 → 后置 `SecretRedactor` 复检），防止还原后的业务字符串破坏 JSON 语法或绕过 Shell 参数安全校验。
