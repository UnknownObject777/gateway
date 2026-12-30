# 2026 Agentic AI Gateway 生态趋势调研与开放协作路线（M4 社区演进方向）

- **调研日期**：2026-12-30
- **调研范围**：Model Context Protocol (MCP) 2026 规范演进、Agent2Agent (A2A) 互操作标准、多协议 LLM 网关（Anthropic `/v1/messages` 与 OpenAI `/v1/responses`）、Prompt Caching 治理、Agent 安全护栏（MCP Tool-Poisoning / ZDR / Virtual Keys）以及自主编码 Agent 开源协作模式（Agent-Friendly Repositories）。
- **关联文档**：[`docs/architecture/architecture-blueprint.md`](../architecture/architecture-blueprint.md)、[`docs/architecture/engineering-spec.md`](../architecture/engineering-spec.md)、[`docs/plans/roadmap-milestones.md`](../plans/roadmap-milestones.md)。

---

## 1. 五大核心行业趋势与 Ratatoskr 能力映射

### 趋势一：多协议原生互操作（Compute 多协议 + MCP 2026 + A2A）

1. **Compute Plane 不再只有 `/v1/chat/completions`**：
   - Claude Code 等主流宿主深度依赖 Anthropic 原生 **Messages API（`/v1/messages`）**（含 `system` 块、`anthropic-version`、`tool_use`/`tool_result` 与显式 `cache_control`）；
   - OpenAI 新一代推理与 Codex 工作流向 **Responses API（`/v1/responses`）** 迁移（结构化 `input` 项与 `response.output_text.delta` SSE 事件）。
   - **Ratatoskr 演进点**：在 `crates/gw-proxy/` 内基于既有 `ChatRequestIr` / `StreamChunkIr` 扩展 `/v1/messages` 与 `/v1/responses` 入口适配器，复用同一套 `SecretRedactor`、`AdaptiveCompiler`、`ThrashingTracker` 与 `TelemetrySink`。
2. **MCP 向无状态 Streamable HTTP + 模块化官方扩展演进**：
   - MCP 已转交 Linux Foundation 下 Agentic AI Foundation 托管，传输层收敛至无状态 Streamable HTTP，长耗时异步作业沉淀为官方 **Tasks Extension**（创建、轮询进度、取消、持久化句柄）。
   - **Ratatoskr 演进点**：在 `crates/gw-mcp/` 落地轻量化 MCP Tasks 异步任务状态机，为长耗时 OCR、`gw bench` 回放与后台 Bot 提案执行提供非阻塞标准协议面。
3. **A2A（Agent2Agent）成为跨框架 Agent 发现标准**：
   - 同样进入 Linux Foundation 生态的 A2A 规范定义了 `GET /.well-known/agent-card.json`（Agent Card）发现端点，实现跨宿主 Agent 能力自描述。
   - **Ratatoskr 演进点**：暴露零敏感信息泄漏的只读 `/.well-known/agent-card.json`，声明 Ratatoskr 的控制面能力（Thin Kanban、Skills、Memory Sluice、MCP 端点）。

### 趋势二：多宿主 Coding Agent 生态纳管（Harness Agnostic Control Plane）

- 2026 年开发者日常并行使用多种本地编码 Agent CLI（`dsh`、Claude Code、Codex CLI、Antigravity `agy`、Gemini CLI、OpenCode、Cursor）。
- **核心痛点**：每个宿主的 MCP 配置文件路径、JSON/TOML Schema 与合并规则各不相同，手动配置极易覆盖原有配置或误写入明文 API Key。
- **Ratatoskr 演进点**：以 `gw attach --host <target> --dry-run` 为统一入口，补齐 Gemini CLI、OpenCode、Cursor 等主流宿主的非破坏性幂等合并生成器，并统一由跨宿主兼容性矩阵测试守门。

### 趋势三：同步路径安全护栏与零信任治理（Agent Security & Zero-Trust）

- **MCP Tool-Poisoning 与间接提示词注入（Indirect Prompt Injection）**：外部工具描述或工具回显中隐藏的不可见 Unicode 指令与越权提示已成为自主 Agent 的头号供应链风险。
- **Zero Data Retention（ZDR）硬合规校验**：企业和隐私敏感开发者要求网关对中高密级请求强制校验上游 ZDR 声明并注入合规路由头，严禁误落入 `untrusted_relay`。
- **Scoped Virtual Keys（受限虚拟凭证）**：面对越来越多的自主 Agent 与 CI Bot，直接暴露主 Key 或无限制环回代理存在失控烧钱与越权写盘风险；网关需提供仅存哈希的轻量 Virtual Key，绑定模型白名单、只读场景锁（如 `ask`/`review`）与日预算硬顶。

### 趋势四：Prompt Caching 治理与 System-1 前置路由

- **显式前缀缓存规划**：结合 Ratatoskr 已有的静态前缀桶 + 尾部 `<system-reminder>` 设计，进一步提供确定性前缀指纹（`X-Prefix-Cache-Key`）与 Anthropic `cache_control: {"type": "ephemeral"}` 断点规划，量化追踪跨轮次缓存命中率与意外前缀漂移。
- **System-1 毫秒级前置路由**：落实 [`architecture-blueprint.md`](../architecture/architecture-blueprint.md) §2.3 规划的 Prefill-only 轻量决策路由器接缝（兼容本地 `Strands Decider` / `AnyJev` / `vLLM` sidecar），配严格超时预算（默认 50ms）与不可绕过的 `Fail-Open` 降级机制。

### 趋势五：生产级可观测性与 Agent-Friendly 开源协作底座

- **标准可观测出口**：暴露符合 OpenMetrics / Prometheus 规范的只读 `GET /metrics`（严格零高基数敏感标签），便于个人与团队直接接入 Grafana 监控延迟、Prefix Cache 命中率、密钥擦除次数与节省费用。
- **面向野生自主 Agent 的协作工程化（Agent-Friendly Repo）**：
  - 每个开放 Issue 保持**单一垂直切片、零付费 API Key、纯离线可验证、明确列出起点文件与验收命令**；
  - 统一通过赛道标签（`track/protocols`、`track/adapters`、`track/security`、`track/compiler-cache`、`track/eval-dx`）+ `ready-for-agent` + `agent-friendly` 分诊，降低探索 Token 成本，提高一次 PR 合入率。

---

## 2. 赛道标签与开放任务矩阵

| 赛道标签 | 关注方向 | 对应主要 Crates / 目录 |
| :--- | :--- | :--- |
| `track/protocols` | Anthropic `/v1/messages`、OpenAI `/v1/responses`、MCP Tasks、A2A Agent Card | `crates/gw-proxy/`、`crates/gw-mcp/` |
| `track/adapters` | Claude Code、Codex CLI、Antigravity、Gemini CLI、OpenCode、Cursor 宿主纳管 | `crates/gw-cli/`、`companion/` |
| `track/security` | MCP Tool-Poisoning/注入检测、ZDR 策略强校验、Scoped Virtual Keys、脱敏回归 | `crates/gw-guards/`、`crates/gw-enterprise/`、`crates/gw-vault/` |
| `track/compiler-cache` | 显式 Prompt Cache 断点规划、Prefix 指纹遥测、System-1 Fail-Open 路由钩子 | `crates/gw-compiler/`、`crates/gw-core/`、`crates/gw-proxy/` |
| `track/eval-dx` | SSE 畸形回放集、双语评测集、`gw doctor`、Prometheus `/metrics`、Docker/systemd/launchd | `crates/gw-bench/`、`crates/gw-cli/`、`crates/gw-proxy/`、`deploy/` |
