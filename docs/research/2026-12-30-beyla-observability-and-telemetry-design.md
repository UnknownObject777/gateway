# `grafana/beyla` 一手调研与 Ratatoskr 网关四层埋点体系设计

- **调研日期**：2026-12-30
- **参考仓库**：`grafana/beyla`（Apache-2.0，本地稀疏浅克隆 `.reference/beyla`，commit `4de6b46`，跳过 `vendor/` 与媒体二进制资源）
- **子模块边界说明**：`.reference/beyla/.obi-src` 为未初始化子模块（指向 `https://github.com/open-telemetry/opentelemetry-ebpf-instrumentation.git`，commit `a60d283`）。文中全部引用均核验自 Beyla 自身目录树（`pkg/`、`bpf/`、`cmd/`、`docs/`、`devdocs/`、`ops/`），不臆测子模块内部实现。
- **关联文档**：[`docs/architecture/core-ir-and-pipeline.md`](../architecture/core-ir-and-pipeline.md)、[`docs/architecture/enterprise-governance-and-dlp.md`](../architecture/enterprise-governance-and-dlp.md)、[`docs/architecture/compute-plane-proxy.md`](../architecture/compute-plane-proxy.md)、[`docs/plans/contributor-growth-roadmap.md`](../plans/contributor-growth-roadmap.md)。

---

## 1. 核心判断：网关原生埋点 vs eBPF（Beyla / OBI）零侵入观测

面对“作为一个 Agentic AI Gateway，我们该怎么建埋点体系”这一问题，结论非常明确：**网关原生进程内埋点必须是单一权威事实源，eBPF（Beyla / OBI）只作为 Linux 生产环境与“影子 CLI 旁路流量”的可选伴生 Sidecar**。

| 对比维度 | 网关原生进程内埋点（`gw-core` / `gw-proxy` / `gw-enterprise`） | eBPF 零侵入旁路（`Beyla` / `OBI`） |
| :--- | :--- | :--- |
| **操作系统与权限** | Windows / macOS / Linux 全平台；普通权限单二进制（`unsafe_code = "forbid"`） | 仅限 Linux 内核 ≥ 5.8 + BTF；需 `CAP_SYS_ADMIN` / `CAP_NET_ADMIN` |
| **TLS / HTTP/2 / 代理** | 直接观测明文 IR 与 SSE 分块，天然穿透多路复用 | 依赖 `libssl3` uprobe；TCP Option 传播无法跨代理且禁用 HTTP/2 与 gRPC（`controlling-instrumentation.md:54`） |
| **AI 语义与治理埋点** | **唯一事实源**：`prompt_tokens`、`cached_tokens`、`reasoning_tokens`、`TTFT`、`TPOT/ITL`、`estimated_savings_usd`、`WorkflowScene`、`ProjectClassification`、`egress_mode`、`SecretRedactor` 命中、`ThrashingTracker` 破局、`Tool Lowering` 失败、Prefix Cache 漂移 | **天然盲区**：看不到网关策略决策、脱敏擦除、虚拟工具降级、成本公式与 token 级流式时序（Beyla 自身树无 TTFT/TPOT 指标） |
| **eBPF 不可替代的补充价值** | 无法观测绕过 `gw-proxy` 直连厂商的流量与内核 TCP 细节 | (1) Linux 生产侧零代码采集 DNS/TCP 重传、RTT、TLS 握手延迟与进程 I/O；(2) 被动发现**保持原生登录态、绕过网关算力面的官方编码 CLI 影子 AI / MCP 流量**（开启 `ebpf.payload_extraction.http.genai.*`） |

> **双开防双算原则**（借鉴 `docs/sources/introduction/beyla-and-opentelemetry-sdks.md:22-92`）：若用户在 Linux 上同时运行 Ratatoskr 与 Beyla/OBI，须在 Ratatoskr 的 OTel Resource 上标记 `span.metrics.skip=true`，并让 Beyla 跳过对 `gw serve` 生成重复的应用层 Span Metrics。

---

## 2. `grafana/beyla` 可吸收的六大工程亮点

1. **Beyla → OBI 架构演进与扩展分层**：Beyla 已将核心 eBPF 引擎捐赠给 CNCF OpenTelemetry（`OBI`），自身在其上叠加 Grafana Cloud 鉴权、进程/GPU/Host 指标、**Sigil GenAI 导出器**（`pkg/export/otel/sigil_export.go:31-133`，`gen_<uuid>`）、`survey_watcher.c`（**权威 `BPF_MAP_TYPE_HASH` + 通知 `RINGBUF`**：队列满了绝不丢事实）与 K8s 注入 Webhook。
2. **单一指标定义派生双命名**：`beylaMetric()`（`pkg/beyla/config_obi.go:175-185`）与 `gpumetrics/metrics.go:39-158` 由一张 `metricDef` 表自动生成 OTel 点号名与 Prometheus 下划线名，杜绝双份维护漂移。
3. **默认防基数爆炸与 `limit - 1` 溢出桶**：
   - 路由默认 `unmatched: low-cardinality`（段子项超 `10` 自动折叠为 `*`）；
   - HTTP Server 直方图默认剔除 `server.address` / `server.port`（仅保留在 Span 上，`pkg/internal/pipe/application_metrics.go:15-63`）；
   - 每项指标硬顶 `limit - 1` 条常规序列，超出部分折叠进 **`otel_metric_overflow="true"`** 唯一溢出序列（`internal-metrics-reporter.md:63-71`）；
   - 实测警示（`docs/sources/metrics/cardinality.md:101-103,336-343`）：理论笛卡尔积远高于真实基数，应以实测驱动治理。
4. **默认零采集 + 百分号解码脱敏**：`ebpf.buffer_sizes.http` 默认 `0`，`headers`/`body` 默认全拒（`exclude`），`gen_ai.{input,output}.messages` 默认全关；`sensitive_query_params`（38 个敏感键）在匹配前**先做百分号解码**，防止 `?X-Amz-Signatur%65=v` 绕过脱敏！
5. **零后端调试体验与 Schema-as-Code**：`trace_printer: text|json|json_indent|counter`（`pkg/beyla/config.go:139`）让开发者不开 Jaeger 也能在终端秒看埋点；`cmd/beyla-schema/main.go` 从源码注释自动生成 `docs/config-schema.json`。
6. **自观测与死人告警（Deadman Alerts）**：独立 `/internal/metrics` 路径，`ops/beyla-mixin/alerts/alerts.libsonnet` 对导出错误率 >2%/5% 与“有受控目标但 10 分钟零遥测产出”触发告警。

---

## 3. Ratatoskr 现状体检（已验证的具体缺口）

| 模块 | 当前锚点 | 已有能力 | 待补缺口 |
| :--- | :--- | :--- | :--- |
| `TelemetrySink` / `telemetry_events` | `crates/gw-core/src/telemetry.rs:15-125` | 有界 `mpsc`（1024）非阻塞入队、SQLite WAL、`dropped_telemetry_events` | 仅有总耗时 `latency_ms`（缺 `ttft_ms`、`tpot_ms`、`gw_overhead_us`）；缺 `trace_id`/`span_id`/`card_id`/`egress_mode`/`failure_class`；无直方图、无留存清理 |
| `OtelTracer` / `TraceContext` | `crates/gw-enterprise/src/otel.rs:15-169`、`otel_export.rs:130-187` | 严格 W3C `traceparent` 解析生成、128 条脱敏环形缓冲、剥离 Prompt 属性、OTLP/HTTP JSON `/v1/traces` | 强绑 `enterprise.enabled && otel.enabled`（个人版默认零追踪）；无 `/v1/metrics`；全部属性强转 `stringValue`；硬编码 `kind: 2`（`SERVER`）；无采样器、无 `tracestate`、无 `gen_ai.*` 语义约定 |
| Compute Plane 流水线 | `crates/gw-proxy/src/completions/pipeline.rs:63-71,209-215` | 解析/回显 `traceparent`，输出单层扁平 Span（8 个 `gw.*` 属性） | `429 QuotaExceeded` 漏打 Span；未向 `gw-mcp`、`dsh-plugin-gateway-bridge`、`BotEventBus`/`SleepCycleWorker` 传播 `traceparent`；缺阶段子 Span |
| SSE 流式遥测 | `crates/gw-proxy/src/sse/telemetry.rs:23-175`、`normalizer.rs:45-61` | 记录 `started_at`、`completion_chars`、`redactions_count` | 未记录 `first_token_at` / `last_token_at` / `token_chunk_count`，`TTFT` 与 `TPOT` 完全失明 |
| 导出端点 | `crates/gw-proxy/src/router.rs:28-121` | `/healthz`、`/api/governance/{status,traces}`、`gw report` | 无 `GET /metrics`（开放工单 `#59`）、无 `/internal/metrics`、无 `--trace-printer` |

---

## 4. 面向 Ratatoskr 的四层埋点体系架构（L0–L3）

```mermaid
flowchart TB
    subgraph Clients["客户端与宿主"]
        CLI["官方原版编码 CLI (原生登录, 绕过代理)"]
        DSH["Thin Harness (dsh-plugin-gateway-bridge)"]
    end

    subgraph L0["L0: 全链路上下文与关联（默认常开、零密钥）"]
        CTX["W3C traceparent / tracestate + workflow_run_id + card_id + track_id + scene"]
    end

    subgraph GW["Ratatoskr 单二进制进程 (Axum + Tokio)"]
        PROXY["gw-proxy (算力平面 + SSE)"]
        MCP["gw-mcp (控制平面)"]
        WORKERS["异步后台 (SleepCycleWorker / BotEventBus)"]
        subgraph L1["L1: 低基数指标与流式时序"]
            MREG["统一 MetricDef 注册表 (OTel + Prom 双命名)"]
            HIST["原子计数 + TTFT / TPOT / 阶段开销直方图"]
            CAP["attributes.select + limit-1 Overflow 溢出桶"]
        end
        subgraph L2["L2: 事件台账与脱敏飞行记录仪"]
            LEDGER["异步 SQLite WAL telemetry_events + 留存清理"]
            RING["脱敏 Span 环形缓冲 + --trace-printer 终端输出"]
            SAMP["采样器 (always_on / traceidratio / error_always)"]
        end
    end

    subgraph L3["L3: 生态导出与可选 Linux eBPF Sidecar"]
        PROM["GET /metrics (#59) + /internal/metrics + Exemplars"]
        OTLP["OTLP/HTTP (/v1/traces + /v1/metrics, 类型化属性, gzip)"]
        BEYLA["可选 Linux Beyla/OBI Sidecar (TCP RTT + 影子 CLI 观测)"]
    end

    DSH --> CTX --> PROXY
    DSH --> CTX --> MCP
    PROXY --> WORKERS
    MCP --> WORKERS
    PROXY --> HIST --> MREG --> CAP
    PROXY --> SAMP --> RING
    PROXY --> LEDGER
    WORKERS --> MREG
    WORKERS --> LEDGER
    CAP --> PROM
    CAP --> OTLP
    RING --> OTLP
    RING --> PROM
    CLI -. "TLS 旁路 (仅 Linux)" .-> BEYLA
    BEYLA --> OTLP
```

### 4.1 四层职责与安全红线

- **L0（上下文关联）**：将 `TraceContext` 从 `enterprise.enabled` 解耦为默认常开，在 `gw-proxy`、`gw-mcp`、`dsh-plugin-gateway-bridge` 与后台事件总线间无损传递。**安全红线**：向上游 `untrusted_relay` 严禁透传内部 `workflow_run_id` / `card_id` / `scene`；`traceparent` 仅对 `intranet_private` 或显式配置放行。
- **L1（低基数指标与流式时序）**：单一 `MetricDef` 表同时生成 OTel 与 Prometheus 名称；记录 `TTFT`、`TPOT/ITL` 与**网关内部阶段耗时**（`parse_lease`、`guard_fold`、`memory`、`compile_pseudo`、`sse_redact`、`tool_lower`）；配 `attributes.select` 与 `limit - 1` 溢出桶（`otel_metric_overflow="true"`）。
- **L2（事件台账与脱敏飞行记录仪）**：渐进扩展 `telemetry_events`（新增 `trace_id`、`span_id`、`ttft_ms`、`tpot_ms`、`gw_overhead_us`、`egress_mode`、`pseudonym_replacements`、`failure_class`），配备 `retention_days` / `max_rows` 自动清理、`traceidratio` + `error_always`（`4xx`/`5xx`/脱敏/鬼打墙 100% 保留）及零后端 `--trace-printer text|json|counter`。
- **L3（生态导出与可选 eBPF Sidecar）**：对接 `#59` Prometheus `/metrics` + 独立 `/internal/metrics` + OpenMetrics Exemplars；升级 OTLP/HTTP 支持类型化属性与 `/v1/metrics`；并在 `deploy/observability/` 提供可选 Linux Beyla/OBI Sidecar 配方与死人告警规则。

### 4.2 核心埋点指标与隐私边界表

> **全层统一红线**：严禁将原始 Prompt、模型输出、`messages`、`tool_calls` 参数、`Authorization`、API Key、未脱敏 Query String 或本机绝对路径写入任何指标、Span 或 `telemetry_events`。

| 信号（OTel · Prom） | 类型 | 允许的低基数标签 | 严禁写入的高基数/PII 字段 | 建议桶 / 备注 |
| :--- | :--- | :--- | :--- | :--- |
| `gen_ai.client.operation.duration` · `gen_ai_client_operation_duration_seconds` | Histogram | `track_id`, `provider`, `active_tier`, `workflow_scene`, `status_class`, `failure_class`, `stream` | `workflow_run_id`, `card_id`, `user_id`, `prompt`, 原始报错 | `[0.01, 0.02, ..., 81.92]` s |
| `gen_ai.server.time_to_first_token` · `gw_llm_ttft_seconds` | Histogram | `track_id`, `active_tier`, `workflow_scene`, `route_trust_level` | 无界 `model` 别名、`prompt` | `[0.05..30]` s（流式） |
| `gen_ai.server.time_per_output_token` · `gw_llm_tpot_seconds` | Histogram | `track_id`, `active_tier`, `workflow_scene` | `workflow_run_id`、输出正文 | `[0.002..0.5]` s/token |
| `gw.proxy.overhead.duration` · `gw_proxy_overhead_seconds` | Histogram | `phase`, `active_tier` | `track × scene × model` 笛卡尔积 | `[0.0001..0.5]` s |
| `gen_ai.client.token.usage` · `gen_ai_client_token_usage_tokens` | Histogram/Counter | `track_id`, `active_tier`, `workflow_scene`, `token_type`, `estimated` | `prompt`, `messages` | `[1, 4, 16, ..., 1048576]` |
| `gw.cost.usd` / `gw.savings.usd` | Counter | `track_id`, `workflow_scene`, `active_tier`, `project_classification`, `unpriced` | `user_id`、未限流 `tenant_id` | 遵循价格不伪造不变式 |
| `gw.security.redactions` | Counter | `stage`, `kind` (`secret`\|`pseudonym`\|`query_param`) | 命中的密钥或标识符原文 | 仅计数 |
| `gw.guards.events` | Counter | `guard` (`log_fold`\|`thrash_s1..3`\|`spot_escalate`\|`tool_lower_fail`\|`casbin_deny`\|`quota_429`) | 原始命令、文件路径 | 量化护栏效果 |
| `gw.track.circuit_state` | Gauge | `track_id`, `route_trust_level`, `configured` | URL Query、凭证详情 | `0=open, 1=degraded, 2=healthy` |
| `gw.internal.dropped_events` | Counter | `pipeline` (`sqlite_telemetry`\|`otel_spans`\|`bot_bus`\|`sleep_queue`) | — | 配 `export_errors` 与 `series_overflow` |

---

## 5. 已创建的 6 个全新埋点工单切片（`#71`–`#76`，与 `#39`–`#70` 零重叠）

| Issue | 切片 | 标签建议 | 灵感与价值 |
| :--- | :--- | :--- | :--- |
| [#71](https://github.com/UnknownObject777/ratatoskr/issues/71) | 流式 `TTFT`、`TPOT`/`ITL` 与网关阶段开销（`gw_overhead_us`）接入 `TelemetryEvent` 与 `gw report` | `good first issue`, `track/eval-dx` | 补齐 Beyla 也缺失的流式 Token 时序，含 SQLite 渐进迁移 |
| [#72](https://github.com/UnknownObject777/ratatoskr/issues/72) | 将 W3C `traceparent`/`tracestate` 关联从 `enterprise.enabled` 解耦并贯通双平面、桥接插件与 `429` Span | `help wanted`, `track/protocols` | 个人版默认可追踪；严禁向 `untrusted_relay` 泄露内部头 |
| [#73](https://github.com/UnknownObject777/ratatoskr/issues/73) | 统一 `MetricDef` 注册表、`limit - 1` `otel_metric_overflow` 溢出桶与 `attributes.select` 过滤器 | `help wanted`, `track/eval-dx` | 单一指标定义底座，直接服务 `#59` 与 OTLP `/v1/metrics` |
| [#74](https://github.com/UnknownObject777/ratatoskr/issues/74) | 零后端 `--trace-printer text\|json\|counter` 与 `telemetry_events` 留存自动清理 | `good first issue`, `track/eval-dx` | 复用 Beyla 零后端调试爽点，防止本地 SQLite 无限膨胀 |
| [#75](https://github.com/UnknownObject777/ratatoskr/issues/75) | OTLP 类型化属性、`gen_ai.*` 映射、`traceidratio` + `error_always` 采样器与 `/v1/metrics` 导出 | `help wanted`, `track/protocols` | 修复 `stringValue`/`kind: 2`，强剥离 `gen_ai.{input,output}.messages` |
| [#76](https://github.com/UnknownObject777/ratatoskr/issues/76) | 百分号解码 Query/Header 脱敏器与可选 Linux Beyla/OBI Sidecar 配置包（`deploy/observability/`） | `good first issue`, `track/security` | 堵住 `%65` 编码绕过脱敏，并提供死人告警与 `span.metrics.skip=true` 配方 |
