# 第二期（Phase 2 / M4–M5）总体蓝图：Bifrost 级生产网关 + Agentic 原生护城河

- **制定日期**：2026-12-30
- **定位宣言**：**“拥有 Bifrost 级生产网关五件套（负载均衡、故障转移、语义缓存、预算控制、集中鉴权 MCP Gateway），同时具备独有的 Harness 感知双平面护城河——全部跑在一个零运行时膨胀的 Rust 单二进制里（`unsafe_code = "forbid"`）。”**
- **调研支撑**：
  - [`docs/research/2026-12-30-bifrost-architecture-and-takeaways.md`](../research/2026-12-30-bifrost-architecture-and-takeaways.md)
  - [`docs/research/2026-12-30-heimdall-architecture-and-takeaways.md`](../research/2026-12-30-heimdall-architecture-and-takeaways.md)
  - [`docs/research/2026-12-30-beyla-observability-and-telemetry-design.md`](../research/2026-12-30-beyla-observability-and-telemetry-design.md)
- **关联路线图**：[`docs/plans/roadmap-milestones.md`](./roadmap-milestones.md)、[`docs/plans/contributor-growth-roadmap.md`](./contributor-growth-roadmap.md)。

---

## 1. 第二期全景架构愿景（M4–M5）

```mermaid
flowchart LR
    subgraph Clients["多宿主客户端与 Agent"]
        C1["Claude Code / Codex / Gemini CLI / Cursor / OpenCode / agy"]
        C2["dsh + Thin Harness Bridge"]
        C3["CI Bots & 自主外部 Agents"]
    end

    subgraph Auth["统一入口与零信任门禁"]
        HYG["HTTP 卫生护栏 (#68)<br/>重复头400 / trusted_proxies / 限体限并发"]
        VK["OIDC + Virtual Keys (#56)<br/>分级预算 (#80) + Casbin 五元组"]
    end

    subgraph Compute["Compute Plane: 高可用多协议算力网关"]
        PROTO["/v1/chat/completions + /v1/messages (#48) + /v1/responses (#49)"]
        CACHE["双层缓存<br/>Prefix Cache (#57) + 密级隔离语义缓存 (#78)"]
        LB["自适应负载均衡 (#77)<br/>多 Key 权重 + EWMA 延迟感知"]
        FO["智能故障转移 (#64) + 参数兼容门 (#65)<br/>FailureClass 语义分类 + 跨厂商回退"]
        GUARD["运行期护栏<br/>流式擦除 + 日志折叠 + 鬼打墙 + 提示注入拦截 (#54)"]
    end

    subgraph Control["Control Plane: 集中鉴权联邦 MCP Gateway"]
        MCPGW["联邦 MCP 聚合网关 (#79)<br/>统一 /mcp + 工具命名空间 + 按 Key 最小授权"]
        VAULT["Credential Broker 集中代填<br/>上游 MCP Token 零暴露给 Agent"]
        EXT["MCP Tasks (#51) + A2A Card (#50) + 社区目录 (#60)"]
    end

    subgraph Obs["L0-L3 可观测与埋点底座"]
        TEL["W3C traceparent (#72) + TTFT/TPOT (#71)<br/>MetricDef 溢出桶 (#73) + Prometheus (#59) + OTLP (#75)"]
    end

    C1 --> HYG
    C2 --> HYG
    C3 --> HYG
    HYG --> VK
    VK --> PROTO --> CACHE --> LB --> FO --> GUARD
    VK --> MCPGW --> VAULT
    MCPGW --> EXT
    GUARD --> TEL
    MCPGW --> TEL
```

---

## 2. 六大核心支柱诚实对照表（已交付 vs 已拆卡 vs 远期愿景）

> 坚持工程诚实原则：公开“画大饼”的同时，严格标注每项能力当前真实状态，让贡献者与用户一眼看清从哪块砖开始添。

| 第二期支柱 | M0–M3 已交付底座 | 当前开放垂直切片（立即可认领） | 远期演进（M5+ 待社区拉动） |
| :--- | :--- | :--- | :--- |
| **1. 负载均衡（Load Balancing）** | 优先级顺序 `Compute Track` 轨道池、`TrackHealthRegistry` 基础健康度 | **[#77](https://github.com/UnknownObject777/ratatoskr/issues/77)** 加权多 Key 池（`WeightedKeySelector`）+ 单 Key 冷却 + EWMA 延迟感知选轨、[#58](https://github.com/UnknownObject777/ratatoskr/issues/58) System-1 Prefill 前置路由 | 跨地域多活集群权重同步（Redis） |
| **2. 智能故障转移（Semantic Failover）** | `verified_3rd` / `untrusted_relay` 熔断切换、跨厂商 SSE 归一化、畸形帧修复 | **[#64](https://github.com/UnknownObject777/ratatoskr/issues/64)** 跨厂商语义 `FailureClass`（识别 `529`/额度/`400` 坏 Key/`CallerFault` 不误熔断）、[#65](https://github.com/UnknownObject777/ratatoskr/issues/65) 参数兼容门、[#48](https://github.com/UnknownObject777/ratatoskr/issues/48)/[#49](https://github.com/UnknownObject777/ratatoskr/issues/49) 多协议入口、[#39](https://github.com/UnknownObject777/ratatoskr/issues/39) 畸形回放集 | 首 Token 前无感流式重试、多上游并发对冲（Hedging） |
| **3. 双层缓存（Prefix + Semantic Cache）** | 静态 `(tier × scene)` 前缀桶 locking + 尾部 `<system-reminder>` 追加 | **[#57](https://github.com/UnknownObject777/ratatoskr/issues/57)** 显式 `cache_control` 断点规划与防碰撞 `X-Prefix-Cache-Key`、**[#78](https://github.com/UnknownObject777/ratatoskr/issues/78)** 密级与角色严格隔离的语义缓存（精确哈希 + 复用 `gw-memory` 余弦相似度） | 分布式共享语义缓存（`pgvector` / Redis） |
| **4. 预算控制与零信任鉴权（Budgets & Auth）** | `OIDC/SSO` JWT、`CasbinGovernor` 五元组、`QuotaLedger`（SQLite/Redis Lua 滚动窗口）、`Reversible Pseudonymization`、`vault://` | **[#56](https://github.com/UnknownObject777/ratatoskr/issues/56)** Scoped Virtual Keys、**[#80](https://github.com/UnknownObject777/ratatoskr/issues/80)** `Org → Team → Key` 分级预算 + 软告警与硬熔断（依赖 `#56`）、[#55](https://github.com/UnknownObject777/ratatoskr/issues/55) ZDR 强制头、[#68](https://github.com/UnknownObject777/ratatoskr/issues/68) HTTP 卫生护栏、[#69](https://github.com/UnknownObject777/ratatoskr/issues/69) Casbin/JWKS 原子热重载 | 细粒度租户账单导出与异常烧钱自动冻结 Webhook |
| **5. 联邦集中鉴权 MCP Gateway** | 内置本地 `/mcp` 与 `mcp-stdio`（`skills_*`、`board_*`、`inspect_archived_log`、`memory_*`、`blackboard_*`） | **[#79](https://github.com/UnknownObject777/ratatoskr/issues/79)** 上游 HTTP/STDIO MCP 聚合网关 + `vault://` 集中代填鉴权 + 空列表永不回退默认放行的 `McpToolPolicy`、[#54](https://github.com/UnknownObject777/ratatoskr/issues/54) 工具投毒拦截、[#51](https://github.com/UnknownObject777/ratatoskr/issues/51) MCP Tasks、[#60](https://github.com/UnknownObject777/ratatoskr/issues/60) 社区 MCP 目录、[#67](https://github.com/UnknownObject777/ratatoskr/issues/67) `mcpchaos` 测试服务端 | 面向 50+ 工具集群的沙箱 Code Mode（`executeToolCode`）与网关侧延迟工具搜索 |
| **6. 四层埋点与开源 DX 飞轮** | `TelemetrySink`（SQLite WAL）、`OtelTracer` 环形快照、`gw report`、6 页签双语控制台、`gw-bench` | [#71](https://github.com/UnknownObject777/ratatoskr/issues/71)–[#76](https://github.com/UnknownObject777/ratatoskr/issues/76) L0–L3 全套埋点、[#59](https://github.com/UnknownObject777/ratatoskr/issues/59) Prometheus `/metrics`、[#61](https://github.com/UnknownObject777/ratatoskr/issues/61) 贡献者套件、[#62](https://github.com/UnknownObject777/ratatoskr/issues/62) `MockRule`、[#63](https://github.com/UnknownObject777/ratatoskr/issues/63) `gw validate`、[#66](https://github.com/UnknownObject777/ratatoskr/issues/66) `gw launch` | 预编译 `npx` 一键分发包装器与 Grafana Dashboard JSON 模板 |

---

## 3. Ratatoskr 相比纯 LLM 网关的差异化护城河

第二期并非简单追平 Bifrost，而是把上述生产级能力与 Ratatoskr 原生独有的 Agentic 能力深度融合：
- **双平面保号策略**：官方编码 CLI（Claude Code / Codex / Gemini CLI）保留原生订阅登录态直连厂商，只接入集中鉴权 MCP Control Plane；自动化 Harness 走 Compute Plane 负载均衡与语义缓存。
- **物理级工作流安全锁**：`WorkflowScene`（`ask`/`tutor`/`review`/`refactor`/`migration`）+ `Thin Kanban` 租约 + `dsh-plugin-gateway-bridge` 在客户端物理锁写操作。
- **密级单向水闸贯穿缓存与记忆**：无论是 `gw-memory` 检索、`Compute Track` 选轨，还是第二期的**语义缓存（`#78`）**与**联邦 MCP 聚合（`#79`）**，一律强制执行 `secret_L3` 绝不串租户/绝不泄露低信任通道。
- **能力自适应编译器**：根据模型档位自动下发极简/强 SOP 提示词与虚拟工具 `Tool Lowering`，并在降级时保持工具调用合法。
- **全离线可验证的开源协作**：41 个结构化垂直切片工单（`#39`–`#69`、`#71`–`#80`），零付费 API Key 即可跑通完整 CI 同构验证。

---

## 4. 建议推进节奏

- **Milestone 4（M4 — 生产路由、安全护栏与 L0–L3 埋点底座）**：优先合入 `#60`/`#61`（吸引首批贡献者）、`#64`（`FailureClass`）、`#77`（加权/自适应负载均衡）、`#65`（参数兼容门）、`#68`/`#69`（HTTP 护栏与热重载）、`#56`（Virtual Keys）、`#59` + `#71`–`#76`（埋点体系）、`#48`/`#49`（多协议入口）、`#62`/`#63`/`#66`（零 Key 体验三件套）。
- **Milestone 5（M5 — 联邦 MCP Gateway、密级语义缓存与分级预算控制）**：聚焦合入 `#79`（联邦集中鉴权 MCP 网关，配 `#67` `mcpchaos` 与 `#54` 投毒拦截）、`#78`（密级隔离语义缓存，配 `#57` Prefix 指纹）、`#80`（`Org → Team → Key` 分级预算，承接 `#56`）与 `#51`/`#50`（MCP Tasks 与 A2A Agent Card）。
