# 核心领域 IR、遥测管道与价格目录契约（`core-ir-and-pipeline`）

本契约定义 `gw-core` 的公开接口接缝（Seams）、统一内部表示（IR）、洋葱圈中间件钩子、算力轨道健康注册表、异步非阻塞遥测管道、LiteLLM 4 级价格与上下文查找规则、`gateway.example.yaml` 配置结构与 SQLite 持久化 DDL。

- **决策依据**：[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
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
| `PseudonymRuleKind` | `Literal` (`literal`，兼容反序列化别名 `identifier`，生成 `gw_ident_NNNN` 等语法占位符) \| `Domain` (`domain`，生成 `gw_dom_NNNN.example` 域名占位符)；提供 `as_str(self) -> &'static str`、`Display` 与 **Fail-Closed** `parse_str(&str) -> Result<Self, CoreError>`（未知输入返回 `CoreError::InvalidPseudonymRuleKind`），由 `gw-core` 统一定义并供 `gw-bots`（`approved_pseudonym_rules`）与 `gw-enterprise`（`ReversiblePseudonymizer`）共享重导出。 |
| `HealthStatus` | `GET /healthz` 与 `gateway_health` 的基础状态快照（M1 扩展挂载 `tracks` 与 `telemetry` 快照字段）。 |

### 2.2 M1 配置、轨道注册表与 IR 公开结构

1. **配置契约（`GatewayConfig`、`TrackConfig`、`ModelAliasConfig`、`GuardConfig`、`ModelOverrideConfig`、`StreamOptionsMode`）**：
   - `GatewayConfig`：包含 `server`（`bind_addr`）、`storage`（`sqlite_path`）、`vault`（`allow_env_fallback`、`env_mappings`）、`tracks`（`Vec<TrackConfig>`）、`model_aliases`（`BTreeMap<String, ModelAliasConfig>`）、`models`（`BTreeMap<String, ModelOverrideConfig>`）、`pricing_catalog_path`、`skills_dirs`、`middleware`（`reserved_hooks`）、`#[serde(default)] guards: GuardConfig`，以及 M3 向后兼容可选配置段 `#[serde(default)] memory: MemoryConfig`、`#[serde(default)] bots: BotsConfig`、`#[serde(default)] enterprise: EnterpriseConfig`（缺省时零外部依赖启动个人 SQLite 模式且 `enterprise.enabled = false`）。
   - `TrackConfig`：`id`、`provider`（如 `nvidia_nim`、`openrouter`）、`base_url`、`api_key_ref`（必须为合法 `vault://<key_name>`）、`trust_level: RouteTrustLevel`、`tier: ActiveTier`、`stream_options_mode: StreamOptionsMode`（`Auto | Always | Never`）、`priority: u32`、`baseline_track: Option<String>`（可选成本对比基线轨道）。
   - `ModelAliasConfig`：定义模型别名到 `track` / `upstream_model` 的映射、M2 可选覆盖字段（`#[serde(default)] tier: Option<ActiveTier>`、`#[serde(default)] model_family: Option<String>`）及上下文/定价覆盖字段（`context_window` / `max_input_tokens`、`max_output_tokens`、`input_cost_per_token`、`output_cost_per_token`、`cache_read_input_token_cost`、`output_cost_per_reasoning_token`）。
   - `GuardConfig`：`fold_max_lines`（默认 `200`）、`fold_max_bytes`（默认 `16_384`）、`max_archived_blobs`（默认 `500`）、`max_archived_bytes`（默认 `67_108_864` / `64 MiB`）、`thrashing_lru_capacity`（默认 `512`），均校验为非零值。

### 2.3 M3 可选扩展配置契约（`MemoryConfig`、`BotsConfig`、`EnterpriseConfig`）

所有外部连接串、API 密钥与对称签名密钥字段**严禁**在 YAML 中出现明文凭证，必须采用 `vault://<key_name>` 引用并执行启动期 **Fail-Closed** 校验（非 `vault://` 前缀或零容量参数直接拒绝加载）：

1. **`MemoryConfig`（`#[serde(default)]`，关联 [`memory-and-classification-sluice.md`](./memory-and-classification-sluice.md)）**：
   - `backend`: `MemoryBackendKind`（`sqlite` \| `postgres_redis`，默认 `sqlite`）
   - `postgres_dsn_ref: Option<String>`（**仅允许 `vault://<key_name>`**，`backend == postgres_redis` 时必填，严禁在 YAML 中内联明文数据库密码）
   - `redis_url_ref: Option<String>`（**仅允许 `vault://<key_name>`**，配置时启用企业级 Redis `Blackboard` 缓存）
   - `embedding_provider`: `EmbeddingProviderKind`（`deterministic_hash` \| `http_openai`，默认 `deterministic_hash`）
   - `embedding_dim: usize`（默认 `64`，校验 `> 0`）
   - `embedding_url: Option<String>`（`embedding_provider == http_openai` 时目标 `/v1/embeddings` URL）
   - `embedding_api_key_ref: Option<String>`（配置时**仅允许 `vault://<key_name>`**）
   - `embedding_model: Option<String>`
   - `top_k: usize`（默认 `3`，校验 `> 0`）
   - `mcp_max_classification: ProjectClassification`（无 `Card Lease` 时的 MCP 读取密级上限，默认 `internal_L2`）
   - `mcp_min_write_classification: ProjectClassification`（无 `Card Lease` 时的 MCP 写入密级下限，默认 `internal_L2`）
   - `mcp_trust_level: RouteTrustLevel`（MCP 通道等效出口信任等级，默认 `verified_3rd`）
   - `sleep_queue_capacity: usize`（默认 `512`，校验 `> 0`）
2. **`BotsConfig`（`#[serde(default)]`，关联 [`scavenger-bots-and-flywheel.md`](./scavenger-bots-and-flywheel.md)）**：
   - `enabled: bool`（默认 `true`）
   - `event_bus_capacity: usize`（默认 `2048`，校验 `> 0`）
   - `idle_quiet_window_ms: u64`（默认 `2000`）
   - `canary_prompt: String`（默认确定性低成本金丝雀探针提示词）
3. **`EnterpriseConfig`（`#[serde(default)]`，默认 `enabled: false`，关联 [`enterprise-governance-and-dlp.md`](./enterprise-governance-and-dlp.md)）**：
   - `enabled: bool`（默认 `false`，总断路开关：置为 `false` 时禁用 `oidc`、`casbin`、`pseudonymization`、`otel` 全部企业检查）
   - `oidc: EnterpriseOidcConfig`：`enabled: bool`（默认 `false`；Bearer JWT `401` 校验当且仅当 `enterprise.enabled && oidc.enabled` 时激活；当 `enterprise.enabled && oidc.enabled` 为 `true` 时，启动期强制校验 `hmac_secret_ref`、`public_key_pem_path`、`jwks_json_path` 至少配置其一，全部缺省时直接 **Fail-Closed** 拒绝启动）、`issuer: Option<String>`、`audience: Option<String>`、`hmac_secret_ref: Option<String>`（配置时**仅允许 `vault://<key_name>`**）、`public_key_pem_path: Option<PathBuf>`、`jwks_json_path: Option<PathBuf>`、`role_claim: String`（默认 `"role"`）
   - `casbin: EnterpriseCasbinConfig`：`enabled: bool`（默认 `false`）、`default_role: String`（默认 `"developer"`，启动期校验 `trim()` 后非空；当 `enterprise.enabled && casbin.enabled && !oidc.enabled` 时作为唯一 `sub_role` 来源，绝不信任客户端角色头）、`model_path: PathBuf`（默认 `"configs/casbin_model.conf"`）、`policy_path: PathBuf`（默认 `"configs/casbin_policy.csv"`）、`quota_backend: QuotaBackendKind`（`sqlite` \| `redis`，默认 `sqlite`）、`redis_url_ref: Option<String>`（配置时**仅允许 `vault://<key_name>`**，缺省回退至 `memory.redis_url_ref`；当 `enterprise.enabled && casbin.enabled && quota_backend == redis` 时两者至少配置其一）、`quotas: Vec<QuotaRuleConfig>`（按 `(role, classification, workflow_scene?)` 配置滚动窗口 `window_seconds >= 1`、可选 `max_tokens` 与可选非负有限 `max_cost_usd`，且两者至少配置其一）
   - `pseudonymization: EnterprisePseudonymizationConfig`（对齐 [`GLOSSARY.md`](../../GLOSSARY.md) **Reversible Pseudonymization** 规范术语）：`enabled: bool`（默认 `false`）、`sensitive_literals: Vec<String>`、`sensitive_domains: Vec<String>`
   - `otel: EnterpriseOtelConfig`：`enabled: bool`（默认 `false`）、`otlp_http_endpoint: String`（默认 `"http://127.0.0.1:4318/v1/traces"`）、`service_name: String`（默认 `"agentic-ai-gateway"`）、`channel_capacity: usize`（默认 `1024`，校验 `> 0`）、`recent_ring_capacity: usize`（默认 `128`，校验 `> 0`）

### 2.4 运行时注册表、遥测与流式 IR 公开结构

2. **算力轨道健康注册表（`TrackHealthRegistry`）**：
   - 线程安全状态表（`RwLock` / `ArcSwap`），供 `gw-proxy`、`gw-mcp`、`gw-bots` 与 `gw-cli` 共享读写：
     - `TrackCircuitState`：`Healthy` \| `Degraded` \| `Open`
     - `TrackHealth` 字段：`track_id`、`state: TrackCircuitState`、`consecutive_failures: u32`、`cooldown_until: Option<u64>`（Unix epoch ms）、`last_error_code: Option<u16>`、`total_requests: u64`、`failed_requests: u64`、`configured: bool`（凭证就绪状态）、`#[serde(default)] demoted: bool`、`#[serde(default)] priority_override: Option<u32>`（M3 承载已获批 `route_policy` 提案的持久化降权与优先级覆盖：由 `gw serve` 启动时从 SQLite `approved_route_overrides` 加载，进程内 `approve_proposal` 时通过 `apply_route_override(&self, track_id, priority_override, demoted)` 即时热更新，并由后台非阻塞轮询任务（`tokio::task::spawn_blocking`）通过 `reconcile_route_overrides(&self, overrides)` 周期对账跨进程 `gw bot approve` 更新——原子清除缺席轨道上的旧 `priority_override` / `demoted` 覆盖并应用最新快照，同时完整保留当前实时 `TrackCircuitState` 与熔断计数）。
   - 状态跃迁与紧急治理契约：
     - 常规累计熔断（`record_failure` / `record_failure_at`）：连续失败达到阈值（默认 `3` 次 `429`/`5xx`/传输错误）时 `Healthy/Degraded -> Open` 并写入 `cooldown_until`；未达阈值时标记 `Degraded`；
     - 单步紧急熔断（`trip_open_at(&self, track_id, error_code, now_ms)`）：供 `SRE & FinOps Bot` 在金丝雀探针（Canary Probe）校验失败或检测到污染响应时调用，单步立即执行 `Healthy/Degraded -> Open` 跃迁（累加单次失败请求计数、将 `consecutive_failures` 抬升至不低于 `failure_threshold` 并写入 `cooldown_until = Some(now_ms + cooldown_ms)`）；
     - 冷却恢复（`record_success` / `is_available_at`）：冷却窗口到期后首次探测请求按半开（Half-Open）语义放行，成功则复位 `consecutive_failures = 0` 并恢复 `Healthy`，失败则重置冷却窗口；
     - 凭证缺失的轨道在启动时通过 `set_configured(track_id, false)` 标记 `configured = false`（不崩溃其他已就绪轨道）。

3. **遥测管道与快照（`TelemetrySink`、`TelemetrySnapshot`、`TelemetryEvent`）**：
   - `TelemetrySink`：暴露 `record_non_blocking(&self, event: TelemetryEvent)`（内部调用有界 `mpsc::Sender::try_send`，默认容量 `1024`）及 `snapshot(&self) -> TelemetrySnapshot`、`increment_redactions(&self, delta: u64)`。
   - 后台异步消费者以事务批量/顺序写入内嵌 `rusqlite`（`bundled` + WAL 模式），优雅停机时刷新（drain）有界队列并落盘。
   - [`gw serve --trace-printer`](../../crates/gw-cli/src/trace_printer.rs) 默认为 `disabled`。`text` 和 `json` 通过 `TelemetrySink::set_observer` 在写入线程向 stderr 逐行输出 `status`、`scene`、`track`、`tokens`（输入与输出之和）、`latency_ms`、`redactions`。字符串先经 `SecretRedactor` 脱敏，再转义。禁止输出请求正文、响应正文和工具参数。`counter` 每 100 条事件及正常退出时输出本次运行的累计条数。
   - `storage.retention_days` 和 `storage.max_rows` 为可选正整数，省略时对应维度不限。`gw serve` 在启动时、每 60 秒及正常退出时调用 `TelemetrySink::prune_old_events`。写入线程先清理过期记录，再按 `created_at_ms` 和 `id` 降序保留最新记录，仅影响 `telemetry_events`。两次清理之间可能暂时超出上限。在线快照沿用启动时的累计值并累加新事件，`gw report` 统计磁盘上保留的记录。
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

# M3 optional configuration sections (all #[serde(default)] backward-compatible; vault:// references only)
memory:
  backend: "sqlite" # sqlite | postgres_redis
  # postgres_dsn_ref: "vault://pg_memory_dsn"
  # redis_url_ref: "vault://redis_memory_url"
  embedding_provider: "deterministic_hash" # deterministic_hash | http_openai
  embedding_dim: 64
  # embedding_url: "http://127.0.0.1:8080/v1/embeddings"
  # embedding_api_key_ref: "vault://embedding_api_key"
  # embedding_model: "text-embedding-3-small"
  top_k: 3
  mcp_max_classification: "internal_L2"
  mcp_min_write_classification: "internal_L2"
  mcp_trust_level: "verified_3rd"
  sleep_queue_capacity: 512

bots:
  enabled: true
  event_bus_capacity: 2048
  idle_quiet_window_ms: 2000
  canary_prompt: "Reply with exact token: GATEWAY_CANARY_OK"

enterprise:
  enabled: false
  oidc:
    enabled: false
    # issuer: "https://idp.example.internal"
    # audience: "agentic-ai-gateway"
    # hmac_secret_ref: "vault://oidc_hmac_secret"
    # public_key_pem_path: "configs/oidc_public.pem"
    # jwks_json_path: "configs/oidc_jwks.json"
    role_claim: "role"
  casbin:
    enabled: false
    default_role: "developer"
    model_path: "configs/casbin_model.conf"
    policy_path: "configs/casbin_policy.csv"
    quota_backend: "sqlite" # sqlite | redis
    quotas: []
  pseudonymization:
    enabled: false
    sensitive_literals: []
    sensitive_domains: []
  otel:
    enabled: false
    otlp_http_endpoint: "http://127.0.0.1:4318/v1/traces"
    service_name: "agentic-ai-gateway"
    channel_capacity: 1024
    recent_ring_capacity: 128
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
