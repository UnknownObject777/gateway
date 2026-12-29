# 核心领域 IR、遥测管道与价格目录契约（`core-ir-and-pipeline`）

本契约定义 `gw-core` 的公开接口接缝（Seams）、统一内部表示（IR）、洋葱圈中间件钩子、算力轨道健康注册表、异步非阻塞遥测管道、LiteLLM 4 级价格与上下文查找规则、`gateway.example.yaml` 配置结构与 SQLite 持久化 DDL。

- **决策依据**：[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **一手调研溯源**：[`docs/research/nvidia-nim-and-stream-ir.md`](../research/nvidia-nim-and-stream-ir.md)
- **当前代码锚点**：[`crates/gw-core/src/lib.rs`](../../crates/gw-core/src/lib.rs)、[`configs/gateway.example.yaml`](../../configs/gateway.example.yaml)、[`configs/model_prices_trimmed.json`](../../configs/model_prices_trimmed.json)

---

## 1. 模块边界与不变式（Invariants）

1. **单一公共领域模型（Single Shared Domain Seam）**：
   - `gw-core` 为 `gw-proxy`（**Compute Plane**）、`gw-mcp`（**Control Plane**）与 `gw-cli` 共享的纯领域内核，不直接持有 HTTP Socket 或密钥明文，仅在配置结构中持有 `vault://<key_name>` 引用字符串。
2. **零热路径阻塞（Non-Blocking Hot Path）**：
   - `TrackHealthRegistry` 采用锁读无争用或极短临界区（`RwLock` / `ArcSwap`）更新状态；`TelemetrySink` 必须通过有界 `tokio::sync::mpsc::Sender::try_send` 异步写入后台 SQLite 任务，通道满时递增 `dropped_telemetry_events` 并打日志告警，绝不阻塞 SSE 分片下发。
3. **价格不伪造原则（No Synthetic Pricing）**：
   - `ModelPricingCatalog` 在缺失价格或上下文元数据时返回 `None`（序列化为 JSON `null`），并标记 `unpriced: true`，严禁编造默认美元单价。
4. **严格 `GLOSSARY.md` 词汇**：
   - 领域类型与协议字段统一使用 **Compute Track**、**Workflow Scene**、**Classification Sluice**、**Thin Harness** 等规范术语（参见 [`GLOSSARY.md`](../../GLOSSARY.md)）。

---

## 2. `gw-core` 公开类型与接缝（Public Seams）

### 2.1 M0 已落地基础领域枚举

| 类型 / 签名 | 语义与不变式 |
| :--- | :--- |
| `WorkflowScene` | `Ask` \| `Tutor` \| `Refactor` \| `Review` \| `Migration`；`parse_header(&str)` 大小写敏感精确解析 `snake_case`，未知值返回 `CoreError::InvalidWorkflowScene`（**Fail-Closed**）。`harness_policy()` 映射：`Ask \| Tutor \| Review -> LockFileEdit`，`Refactor \| Migration -> AllowScopedWrite`。 |
| `HarnessPolicy` | `LockFileEdit` (`lock_file_edit`) \| `AllowScopedWrite` (`allow_scoped_write`) \| `SuspendThrashing` (`suspend_thrashing`，M1 保留枚举变体，M2 激活)。 |
| `ProjectClassification` | `PublicL1 = 1` (`public_L1`) `<` `InternalL2 = 2` (`internal_L2`) `<` `SecretL3 = 3` (`secret_L3`)；M1 新增 `parse_header(&str)` 严格失败关闭校验。 |
| `RouteTrustLevel` | `UntrustedRelay` (`untrusted_relay`, `1`) \| `Verified3rd` (`verified_3rd`, `2`) \| `IntranetPrivate` (`intranet_private`, `3`)。**Classification Sluice** 判定（`allows`）：仅允许 `project_classification <= track.trust_level`（`PublicL1` 可路由至任意等级；`InternalL2` 禁止 `UntrustedRelay`；`SecretL3` 仅允许 `IntranetPrivate`）。 |
| `ActiveTier` | `FlagshipMinimal` (`flagship_minimal`) \| `FlashGuided` (`flash_guided`)。 |
| `HealthStatus` | `GET /healthz` 与 `gateway_health` 的基础状态快照（M1 扩展挂载 `tracks` 与 `telemetry` 快照字段）。 |

### 2.2 M1 配置、轨道注册表与 IR 公开结构

1. **配置契约（`GatewayConfig`、`TrackConfig`、`ModelAliasConfig`、`GuardConfig`、`ModelOverrideConfig`、`StreamOptionsMode`）**：
   - `GatewayConfig`：包含 `server`（`bind_addr`）、`storage`（`sqlite_path`）、`vault`（`allow_env_fallback`、`env_mappings`）、`tracks`（`Vec<TrackConfig>`）、`model_aliases`（`BTreeMap<String, ModelAliasConfig>`）、`models`（`BTreeMap<String, ModelOverrideConfig>`）、`pricing_catalog_path`、`skills_dirs`、`middleware`（`reserved_hooks`）以及 `#[serde(default)] guards: GuardConfig`。
   - `TrackConfig`：`id`、`provider`（如 `nvidia_nim`、`openrouter`）、`base_url`、`api_key_ref`（必须为合法 `vault://<key_name>`）、`trust_level: RouteTrustLevel`、`tier: ActiveTier`、`stream_options_mode: StreamOptionsMode`（`Auto | Always | Never`）、`priority: u32`、`baseline_track: Option<String>`（可选成本对比基线轨道）。
   - `ModelAliasConfig`：定义模型别名到 `track` / `upstream_model` 的映射、M2 可选覆盖字段（`#[serde(default)] tier: Option<ActiveTier>`、`#[serde(default)] model_family: Option<String>`）及上下文/定价覆盖字段（`context_window` / `max_input_tokens`、`max_output_tokens`、`input_cost_per_token`、`output_cost_per_token`、`cache_read_input_token_cost`、`output_cost_per_reasoning_token`）。
   - `GuardConfig`：`fold_max_lines`（默认 `200`）、`fold_max_bytes`（默认 `16_384`）、`max_archived_blobs`（默认 `500`）、`max_archived_bytes`（默认 `67_108_864` / `64 MiB`）、`thrashing_lru_capacity`（默认 `512`），均校验为非零值。

2. **算力轨道健康注册表（`TrackHealthRegistry`）**：
   - 线程安全状态表（`RwLock` / `ArcSwap`），供 `gw-proxy`、`gw-mcp` 与 `gw-cli` 共享读取：
     - `TrackCircuitState`：`Healthy` \| `Degraded` \| `Open`
     - `TrackHealth` 字段：`track_id`、`state: TrackCircuitState`、`consecutive_failures: u32`、`cooldown_until: Option<u64>`（Unix epoch ms）、`last_error_code: Option<u16>`、`total_requests: u64`、`failed_requests: u64`、`configured: bool`（凭证就绪状态）。
   - 状态跃迁契约：
     - 连续失败达到阈值（默认 `3` 次 `429`/`5xx`/传输错误）时 `Healthy/Degraded -> Open` 并写入 `cooldown_until`；
     - 冷却窗口到期后首次探测请求按半开（Half-Open）语义放行，成功则复位 `consecutive_failures = 0` 并恢复 `Healthy`，失败则重置冷却窗口；
     - 凭证缺失的轨道在启动时标记 `configured = false`（不崩溃其他已就绪轨道）。

3. **遥测管道与快照（`TelemetrySink`、`TelemetrySnapshot`、`TelemetryEvent`）**：
   - `TelemetrySink`：暴露 `record_non_blocking(&self, event: TelemetryEvent)`（内部调用有界 `mpsc::Sender::try_send`，默认容量 `1024`）及 `snapshot(&self) -> TelemetrySnapshot`、`increment_redactions(&self, delta: u64)`。
   - 后台异步消费者以事务批量/顺序写入内嵌 `rusqlite`（`bundled` + WAL 模式），优雅停机时刷新（drain）有界队列并落盘。
   - `TelemetrySnapshot` 公开字段（供 `/healthz`、`/console`、`gateway_health` 与 `gw report` 共用）：
     - `total_requests: u64`
     - `prompt_tokens: u64`
     - `completion_tokens: u64`
     - `cached_tokens: u64`
     - `estimated_cost_usd: f64`
     - `estimated_savings_usd: f64`
     - `redactions_count: u64`
     - `dropped_telemetry_events: u64`
     - `tracks: Vec<TrackHealth>`

4. **统一请求与流式 IR（`ChatRequestIr`、`StreamChunkIr`）**：
   - `ChatRequestIr`：抽象规范化后的入站聊天请求（`model`、`messages`、`tools`、`stream`、`max_tokens`、`logprobs`、`top_logprobs`、`stream_options`、`workflow_scene`、`project_classification`、`workflow_run_id`），在发往具体 **Compute Track** 前完成厂商差异转换。
   - `StreamChunkIr`：统一流式分片枚举/结构（`TextDelta { choice_index, content }`、`ReasoningDelta { choice_index, content }`、`ToolCallDelta(ToolCallDeltaIr)`（`ToolCallDeltaIr { choice_index, tool_index, id, call_type, name, arguments_fragment }`）、`Usage(UsageIr)`（`UsageIr { prompt_tokens, completion_tokens, cached_tokens, reasoning_tokens, estimated }`）、`Finish { choice_index, reason }`、`Error { message, code }`、`Done`），供 `gw-proxy` 在 SSE 管道中完成归一化、脱敏与字节计量。

5. **Tower 洋葱圈中间件预留接缝（M1 仅保留 Hook Trait，不实现 M2/M3 业务）**：
   - 定义可插拔洋葱圈钩子 Trait（`InboundRequestHook`、`OutboundStreamHook` 与统一标记 Trait `GatewayMiddlewareHook` 及默认 `NoopMiddlewareHook`），按 `middleware.reserved_hooks` 配置顺序挂载，M1 默认为空白透传层（No-Op），为 M2 `Capability-Adaptive Compiler`、`Tool Output Folding`、`Spot Escalation` 与 M3 `Reversible Pseudonymization` 预留零破坏演进接缝（符合 M1 范围边界）。

---

## 3. `ModelPricingCatalog` 4 级查找与省钱公式

### 3.1 4 级字段补全查找（4-Tier Lookup）

由于上游 LiteLLM 目录中 `nvidia_nim/*` 聊天条目普遍缺失定价与 `max_input_tokens` 字段，`ModelPricingCatalog::resolve(model_id, track_provider, aliases, model_overrides)` 按严格优先级合并字段（高优先级未提供的字段可由低优先级补全，同时保留本级能力标记如 `supports_logprobs: false`）：

1. **Tier 1 — `gateway.yaml` 显式覆盖**：匹配 `model_aliases` 或 `models`（`model_overrides`）中配置的别名、上游模型 ID 或 `<provider>/<model>` 覆盖项。
2. **Tier 2 — 精确提供商键名**：在已加载的 `configs/model_prices_trimmed.json` 中匹配 `<track_provider>/<model_id>`（大小写不敏感兜底）。
3. **Tier 3 — 规范 `<org>/<model>` Slug 回退**：剥离 `nvidia_nim/` 或 `openrouter/` 前缀（及可选 `:free` 后缀），尝试 `openrouter/<org>/<model>` 或 `<org>/<model>` / `<model>` 补全缺失的成本与上下文窗口字段。
4. **Tier 4 — `None`（JSON `null`）**：前三级均无对应字段时返回 `None`，并设置 `unpriced = true`；绝不生成伪造的合成价格。

### 3.2 确定性成本与节省计算公式

对单次请求记录：

$$\text{cached\_tokens} = \min(\text{prompt\_tokens},\; \text{prompt\_tokens\_details.cached\_tokens or } 0)$$

$$\text{billable\_input\_tokens} = \text{prompt\_tokens} - \text{cached\_tokens}$$

$$\text{estimated\_cost\_usd} = \text{billable\_input\_tokens} \times r_{\text{in}} + \text{completion\_text\_tokens} \times r_{\text{out}} + \text{reasoning\_tokens} \times r_{\text{reason}} + \text{cached\_tokens} \times r_{\text{cache}}$$

其中 $r_{\text{in}}, r_{\text{out}}$ 缺失时取 `0.0`，$r_{\text{reason}}$ 缺省回退 $r_{\text{out}}$，$r_{\text{cache}}$ 缺省回退 $r_{\text{in}}$。

$$\text{estimated\_savings\_usd} = \text{cached\_tokens} \times \max(0.0,\; r_{\text{in}} - r_{\text{cache}}) + \text{baseline\_delta\_usd}$$

其中 $\text{baseline\_delta\_usd} = \max(0.0,\; \text{baseline\_cost\_usd} - \text{estimated\_cost\_usd})$ **仅在配置了显式 `baseline_track`（或对照参考费率）且单价已知时计算**；否则恒为 `0.0`。

---

## 4. `configs/gateway.example.yaml` 配置模式

正式样本文件位于 `configs/gateway.example.yaml`，目录精简价格表位于 `configs/model_prices_trimmed.json`（均禁止包含任何明文 API Key）：

```yaml
server:
  bind_addr: "127.0.0.1:8787"

storage:
  sqlite_path: "./data/gateway.db"

vault:
  allow_env_fallback: true
  env_mappings:
    nvidia_nim: "NVIDIA_API_KEY"
    openrouter: "OPENROUTER_API_KEY"

pricing_catalog_path: "configs/model_prices_trimmed.json"
skills_dirs:
  - ".agents/skills"

tracks:
  - id: "nvidia_nim"
    provider: "nvidia_nim"
    base_url: "https://integrate.api.nvidia.com/v1"
    api_key_ref: "vault://nvidia_nim"
    trust_level: "verified_3rd"
    tier: "flagship_minimal"
    stream_options_mode: "auto"
    priority: 1

  - id: "openrouter"
    provider: "openrouter"
    base_url: "https://openrouter.ai/api/v1"
    api_key_ref: "vault://openrouter"
    trust_level: "verified_3rd"
    tier: "flash_guided"
    stream_options_mode: "never"
    priority: 2

model_aliases:
  flagship-default:
    track: "nvidia_nim"
    upstream_model: "qwen/qwen4-35b-a3b"
    tier: "flagship_minimal"
  flash-default:
    track: "nvidia_nim"
    upstream_model: "thinkingmachines/inkling-2-mini"
    tier: "flash_guided"
  review-default:
    track: "nvidia_nim"
    upstream_model: "nvidia/nemotron-3.5-super-vl-120b-a12b"
    tier: "flagship_minimal"
  openrouter-flash:
    track: "openrouter"
    upstream_model: "deepseek/deepseek-v4-flash"
    tier: "flash_guided"

models: {}

guards:
  fold_max_lines: 200
  fold_max_bytes: 16384
  max_archived_blobs: 500
  max_archived_bytes: 67108864
  thrashing_lru_capacity: 512

middleware:
  reserved_hooks: []
```

---

## 5. SQLite 持久化 DDL（`telemetry_events`）

内嵌 `rusqlite`（`bundled`）初始化时**先执行 `PRAGMA busy_timeout = 5000;` 再设置 `PRAGMA journal_mode = WAL;`**，以避免并发启动建库瞬间的锁竞争，并执行如下幂等建表语句：

```sql
CREATE TABLE IF NOT EXISTS telemetry_events (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at_ms           INTEGER NOT NULL,
    workflow_run_id         TEXT,
    workflow_scene          TEXT NOT NULL,
    project_classification  TEXT NOT NULL,
    track_id                TEXT NOT NULL,
    route_trust_level       TEXT NOT NULL,
    active_tier             TEXT NOT NULL,
    model                   TEXT NOT NULL,
    status_code             INTEGER NOT NULL,
    prompt_tokens           INTEGER NOT NULL DEFAULT 0,
    completion_tokens       INTEGER NOT NULL DEFAULT 0,
    cached_tokens           INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens        INTEGER NOT NULL DEFAULT 0,
    usage_estimated         INTEGER NOT NULL DEFAULT 0,
    estimated_cost_usd      REAL NOT NULL DEFAULT 0.0,
    estimated_savings_usd   REAL NOT NULL DEFAULT 0.0,
    redactions_count        INTEGER NOT NULL DEFAULT 0,
    latency_ms              INTEGER NOT NULL DEFAULT 0,
    error_code              TEXT
);

CREATE INDEX IF NOT EXISTS idx_telemetry_created_at
    ON telemetry_events (created_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_telemetry_track_id
    ON telemetry_events (track_id, created_at_ms DESC);
```

- `gw report [--db ./data/gateway.db] [--json]` 直接聚合 `telemetry_events` 生成汇总报告，并在无记录或库文件尚未创建时返回全零安全快照而非崩溃。

<!-- code-anchor: crates/gw-core/src/lib.rs -->
<!-- code-anchor: configs/gateway.example.yaml -->
<!-- code-anchor: configs/model_prices_trimmed.json -->
