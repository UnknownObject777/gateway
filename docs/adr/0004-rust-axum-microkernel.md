# 采用 Rust (Axum + Tokio) 构建单二进制双平面网关微内核与编译型胶水架构

网关核心（`Compute Plane` 流式代理、`Control Plane` 本地 `MCP Server` 与 `gw` CLI）统一采用 **Rust** 构建，核心技术栈组合为 `Axum` + `Tokio` + `Tower`（洋葱圈流式中间件）、`Reqwest`（上游连接池）、`rmcp`（官方 Rust MCP SDK）、`Rusqlite`（`bundled` 内嵌 SQLite + FTS5）、`keyring`（操作系统原生钥匙串）、`aho-corasick`（SIMD 流式密钥反向擦除）与 `casbin`（企业版 ABAC）；`companion/dsh-plugin-gateway-bridge` 保持 TypeScript 编写以运行于 `dsh`（Cordis）宿主内。在贯彻“胶水编程”原则上，对原生兼容 OpenAI 流式协议的上游（如 NVIDIA NIM、OpenRouter）由 Rust 微内核直连转发，直接复用 LiteLLM 开源的 `model_prices_and_context_window.json` 维护价格与窗口元数据，并将原版 LiteLLM 容器定位为未来对接非标专有云协议时的可选无状态上游转换 Sidecar。

## Considered Options

- **纯 Python 构建或直接 Fork `BerriAI/litellm` 源码硬改**：虽能快速寄生于现有代理之上，但单进程常驻内存高（350MB+）、高并发长连接 SSE 逐帧扫描与宏降级受 GIL 抖动影响明显，且直接硬改百万行级高频变动上游仓库会导致后续无法无冲突同步新模型适配。
- **采用 Go 构建网关核心**：编译速度快且云原生生态成熟，但缺少代数枚举类型（`enum` + 穷举 `match`）对复杂跨协议流式分片状态机与 `Tool Lowering` 做编译期完备性约束，且 Windows 环境下内嵌 SQLite 向量/全文扩展常受 CGO 工具链牵制，而开发机已具备完整 Rust + MSVC 工具链及 `litellm/rust` MIT 参考实现。

## Consequences

- 个人极客版可交付真正的零外部运行时依赖单二进制（`gw`），在毫秒级首包转发开销与十余 MB 常驻内存下运行流式 `Tool Lowering` 与 `Credential Broker` 擦除。
- 严格遵循“库级拼装 + 标准协议解耦”的编译型胶水边界：不重复造加密、钥匙串、SQLite、MCP 协议帧与模型价格表轮子；M1 客户端联调先收敛锚定于单一 `dsh`（同时验证 `Compute Plane` 与 `Control Plane`），首发上游算力锚定 NVIDIA NIM。
