# 调研档案（`docs/research/`）

本目录存放针对外部协议、上游开源实现、算力网关竞品及底层运行时的**一手调研报告**（由 `research` 技能或 `wayfinder:research` 工单产出）。

## 归档规范

1. **一手信源锚定**：每项结论直接锚定源码文件路径与行号、官方协议规范（如 MCP SEP、OpenAI/Anthropic/Gemini 流式协议文档）或可复现基准数据。
2. **命名格式**：常规临时或专题调研报告采用 `YYYY-MM-DD-<topic-slug>.md`（例如 `2026-12-29-cordis-dsh-hook-lifecycle.md`）；由里程碑规划显式锁定的规范契约级调研报告可使用无日期前缀的稳定 Slug 文件名（如 `dsh-gateway-bridge-contract.md`、`nvidia-nim-and-stream-ir.md`），以保证跨文档与规格引用的稳定锚定。
3. **事实与决策分层**：调研报告专注呈现客观事实、边界约束与候选方案实测对比；最终拍板的关键架构取舍另立 ADR 归档至 [`docs/adr/`](../adr/README.md)，并在 ADR 中反向链接对应调研报告。

## 本地参考源码仓（`.reference/`）调研索引

仓库根目录 `.reference/`（已配置于 `.gitignore`）存放供 Agent 离线查阅的一手开源仓库克隆，调研相关子系统时直接核验其源码并在此目录沉淀报告：

| 本地参考路径 | 调研对标领域 |
| :--- | :--- |
| `.reference/cordis` | `dsh` 底层微内核插件机制、依赖注入与生命周期钩子 |
| `.reference/deepseek-harness` | 本地 Harness 四件套（LSP、受控 PTY/Bash、路径沙箱、Git 快照）与 `'tools/pre-execute'` 拦截点 |
| `.reference/orca` / `.reference/emdash` | 顶层 ADE 多 `git worktree` 并行编排与人类注意力防火墙交互形态 |
| `.reference/litellm` / `.reference/llm-gateway` / `.reference/sub2api` | 跨厂商流式 SSE 协议互转、`reasoning_content` / `thinking signature` 归一化、配额熔断与防掺水探针 |
| `.reference/open-webui` | Open WebUI 无彩色 OKLCH / Oklab 视觉 Token 体系、无障碍交互原语与许可证合规边界 |
| `.reference/bifrost` | 高性能单二进制 LLM+MCP+A2A 网关、严格洋葱插件管线、Starlark Code Mode、跨厂商 `FailureClass`、社区 MCP 目录与开源贡献者增长漏斗（`sparse-checkout`） |
| `.reference/heimdall` | 云原生 Zero-Trust PEP、隐式阶段化规则流水线、Header 分类学与可信代理校验、域隔离长度前缀缓存键、`fswatch` 防抖合并及离线 `validate` 安全夹具 |
| `.reference/beyla` | Grafana eBPF 零侵入可观测性（及上游 OpenTelemetry `OBI` 演进）、低基数防爆、`limit - 1` 溢出桶、百分号解码脱敏、`SigilExport` GenAI 追踪与网关 4 层埋点体系设计 |

## 已归档调研列表

- [`2026-12-28-open-webui-design-system-extraction.md`](./2026-12-28-open-webui-design-system-extraction.md)：Open WebUI (`v0.14.3`) 视觉语言剖析、许可证合规审计与 `@gateway/ui` 净室组件库抽离调研。
- [`dsh-gateway-bridge-contract.md`](./dsh-gateway-bridge-contract.md)：`deepseek-harness` (`dsh`) 与 `cordis` 一手源码调研，锁定 `@deepseek-ai/dsh-llm-pi-ai/provider`、同步 `'llm-pi-ai/request-headers'`、作用域 `fetch` 响应头捕获、跨平台 `'tools/pre-execute'` 物理读写锁及 `mcp-manager` 非覆盖挂载契约。
- [`nvidia-nim-and-stream-ir.md`](./nvidia-nim-and-stream-ir.md)：NVIDIA NIM (`https://integrate.api.nvidia.com/v1/chat/completions`) 参数规范化、LiteLLM 流式 SSE 分帧与 Stream IR 不变式、以及 `model_prices_and_context_window.json` 裁剪与 4 级价格回退调研。
- [`m2-compiler-kanban-and-ui-seams.md`](./m2-compiler-kanban-and-ui-seams.md)：M2 前置接缝调研，锁定 `dsh` `bash`/`pwsh` 跨平台工具契约与 PowerShell 引号/分隔符转义边界、Open WebUI 净室 `@gateway/ui` 与 `build.rs` 双模嵌入、以及 `gw-proxy` / `gw-mcp` / SQLite WAL / `ThrashingTracker` 接缝。
- [`m3-memory-bots-enterprise-and-bench-seams.md`](./m3-memory-bots-enterprise-and-bench-seams.md)：M3 前置接缝调研，锁定 `unsafe_code = "forbid"` 下内置 SQLite `FTS5` + 纯 Rust 向量余弦混合检索与 `PostgreSQL (pgvector)` + `Redis` 双后端接缝、按候选轨道动态过滤的 `Classification Sluice`、零阻塞 `Scavenger Bot` 事件抽头与提案门禁、以及 `Casbin` / 流式 `Reversible Pseudonymization` 先还原后 `Tool Lowering` 的安全时序。
- [`2026-12-30-ecosystem-trends-and-agent-roadmap.md`](./2026-12-30-ecosystem-trends-and-agent-roadmap.md)：2026 Agentic AI Gateway 五大生态趋势调研（多协议原生互操作、多宿主 Coding Agent 纳管、零信任安全护栏、Prompt Caching 与 System-1 路由、可观测性与 Agent-Friendly 开源协作路线）。
- [`2026-12-30-bifrost-architecture-and-takeaways.md`](./2026-12-30-bifrost-architecture-and-takeaways.md)：`maximhq/bifrost`（`74ee83a`）一手源码调研，剖析永不关闭 `ProviderQueue` + CAS 交接、跨厂商语义 `FailureClass`、Starlark Code Mode、`MCPToolAccumulator` 空列表安全不变式及 6 层开源贡献者增长漏斗。
- [`2026-12-30-heimdall-architecture-and-takeaways.md`](./2026-12-30-heimdall-architecture-and-takeaways.md)：`dadrus/heimdall`（`b2e9ff2`）一手源码调研，剖析隐式阶段化规则流水线、Header 分类学与 `trusted_proxies`、`cachekey.Builder` 长度前缀防碰撞、`fswatch/coalescer`、瞬时错误卸载规则的反面警示及离线 `validate` 负向安全夹具。
- [`2026-12-30-beyla-observability-and-telemetry-design.md`](./2026-12-30-beyla-observability-and-telemetry-design.md)：`grafana/beyla`（`4de6b46`，含 `OBI` 子模块边界说明）一手调研与 Ratatoskr 网关 L0–L3 四层埋点体系设计，涵盖 `TTFT`/`TPOT`/阶段开销、低基数与 `otel_metric_overflow`、百分号解码脱敏及 Linux 可选 Beyla/OBI Sidecar 旁路策略。
