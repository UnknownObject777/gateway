# 无状态算力路由平面契约（`compute-plane-proxy`）

本契约定义 `gw-proxy`（领域概念：**Compute Plane**）的 HTTP 端点协议、`X-Workflow-*` / `X-Project-Classification` / `X-Harness-Policy` 扩展头校验与 **Classification Sluice** 隔离规则、NVIDIA NIM 请求归一化、1 MiB 有界 WHATWG SSE 帧解析与 **Gateway Stream IR** 归一化、多轨道熔断切换及内置 `/console` 观测台契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)
- **一手调研溯源**：[`docs/research/nvidia-nim-and-stream-ir.md`](../research/nvidia-nim-and-stream-ir.md)
- **当前代码锚点**：[`crates/gw-proxy/src/lib.rs`](../../crates/gw-proxy/src/lib.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **严格失败关闭（Fail-Closed Header Validation）**：
   - 对非法的 `X-Workflow-Scene` 或 `X-Project-Classification` 请求头值，立即返回 `400 Bad Request` JSON 错误，**严禁静默降级或回退为默认值**。仅当请求头完全省略时应用规范默认值（`refactor` 与 `internal_L2`）。
2. **Classification Sluice 硬隔离与 `[C2]` 假名化出口治理**：
   - 默认直连模式（`EgressMode::Direct`）下，主路由与故障切换均强制校验 `project_classification <= track.trust_level`。`internal_L2` 与 `secret_L3` 项目请求**严禁**直连穿透至 `untrusted_relay` 轨道，若无符合密级的可用轨道则返回 `403 Forbidden`。
   - 当 `enterprise.enabled && enterprise.casbin.enabled && enterprise.pseudonymization.enabled` 且 `ReversiblePseudonymizer::pattern_count() > 0` 时，由 5 元组 `CasbinGovernor` 按 `egress_mode = "pseudonymized"` 显式裁决是否允许经假名化脱敏后发往低信任轨道；**但按轨道认知记忆与 `Blackboard` 检索仍始终锁定使用原始 `target.track.trust_level` 构造 `SluiceWatermark`**，绝不因假名化抬升记忆放行水位。
3. **1 MiB 有界流式与错误擦除**：
   - 所有 SSE 解析缓冲上限锁定为 `MAX_SSE_FRAME_BYTES = 1_048_576`（`1 MiB`），超限立即中止上游流并输出规范 SSE 错误帧 + `data: [DONE]\n\n`；所有错误响应体、流式帧与日志均经 `SecretRedactor` 擦除为 `[GATEWAY_REDACTED_SECRET]`。
4. **M2–M3 运行时集成与 UI 协调**：
   - 在 `gw-proxy` 内按需（通过 `ProxyRuntime` / `ProxyState` 构建器）接入 M2（`gw-workflow`、`gw-guards`、`gw-compiler`）与 M3 四大核心能力：`gw-memory`（按候选轨道 `(ActiveTier × WorkflowScene)` 矩阵注入长期认知记忆与 **Blackboard** 摘要、异步 `SleepCycleWorker` 蒸馏及 `/api/{memory,blackboard}/entries` 环回 REST）、`gw-bots`（`ForegroundActivityTracker` 前台负载退让守卫、非阻塞 `BotEventBus` 采集钩子、`ProposalStore` / `ScavengerBotRuntime` 与 `/api/bots/*` 环回 REST）、`gw-enterprise`（条件激活 `OidcAuthenticator` 路由保护层、5 元组 `CasbinGovernor`、单次扣费 `QuotaLedger`、出站/入站流式 `ReversiblePseudonymizer`、非阻塞 W3C `traceparent` `OtelTracer` 及 `/api/governance/{status,traces}` 环回 REST）以及 `BenchRunnerHook`（`/api/bench/{latest,run}` 评测接缝）；
   - `build.rs` 自动探测 `web/apps/console/dist/index.html`：存在时设置 `HAS_EMBEDDED_SPA = true` 并打包静态资源（经 `GET /`、`GET /console` 与 `GET /assets/{*path}` 提供服务）；缺失时自动回退至零外部依赖的 `CONSOLE_HTML`（`HAS_EMBEDDED_SPA = false`，见 [`ui-design-system.md`](./ui-design-system.md)）。

---

## 2. HTTP 端点与扩展头契约（默认绑定 `127.0.0.1:8787`）

### 2.1 路由总表

| 方法与路径 | 请求 / 响应格式 | 核心职责 |
| :--- | :--- | :--- |
| `POST /v1/chat/completions` | OpenAI Chat Completions JSON -> JSON 或 `text/event-stream` | 校验扩展头、执行 **Classification Sluice** 与轨道选择、NIM 参数归一化、有界 SSE Stream IR 转换、密钥擦除、故障切换与非阻塞遥测上报 |
| `GET /v1/models` | `application/json` (`{"object":"list","data":[...]}`) | 合并已配置模型别名与 `ModelPricingCatalog` 4 级元数据（`context_window`、`max_output_tokens`、`pricing`、`supports_reasoning`、`supports_function_calling`） |
| `GET /healthz` | 严格 `application/json` (`200 OK`) | 返回经 `SecretRedactor` 擦除的实时 `HealthStatus`（含 `tracks` 健康状态与 `TelemetrySnapshot`）及 `X-Active-Tier` / `X-Route-Trust-Level` / `X-Harness-Policy` |
| `GET /` & `GET /console` & `GET /assets/{*path}` | `text/html` / MIME 静态资源 (`200 OK`) | `HAS_EMBEDDED_SPA = true` 时提供 `web/apps/console/dist` 内嵌 `@gateway/ui` SPA 及静态资产；`dist` 缺失时回退至零外部依赖 `CONSOLE_HTML` 观测探针台 |
| `GET/POST /api/kanban/cards*` | `application/json` | 环回 **Thin Kanban** REST 接口（`GET /api/kanban/cards`、`POST /api/kanban/cards`、`POST /api/kanban/cards/{id}/transition`、`POST /api/kanban/cards/{id}/resolve-block`），所有 `rusqlite` 操作跑在 `spawn_blocking`，输出全量经 `SecretRedactor` 擦除且永不暴露 `lease_token_hash` |
| `GET /api/blobs/{blob_id}` | `application/json` | 分页查看折叠归档日志（`?start_line=&end_line=`），经 `SecretRedactor` 擦除（缺失 `404`、越界 `400`、未挂载 `503`） |
| `GET/POST /api/memory/entries` | `application/json` | 环回长期认知记忆检索（`?q=&classification=&kind=&scene=&include_stale=&limit=` -> `{ entries, stats }`）与手工录入（`POST` -> `MemoryRecord`），非法枚举参数 Fail-Closed `400`，未挂载 `503` |
| `GET/POST /api/blackboard/entries` | `application/json` | 环回跨 Worktree **Blackboard** 广播列表（`?classification=&batch_id=&include_archived=` -> `{ entries }`）与发布（`POST` -> `BlackboardEntry`），非法密级 `400`，未挂载 `503` |
| `GET /api/bots/status` & `GET /api/bots/proposals` | `application/json` | 返回 **Scavenger Bot** 运行态、队列积压、前台在途请求、近期 `bot_runs` 与最新 `MorningBrief`，以及按 `?status=` 过滤的提案队列（全量经 `SecretRedactor` 擦除） |
| `POST /api/bots/proposals/{id}/{approve,reject}` & `POST /api/bots/run` | `application/json` | 原子审批/驳回提案（触发四类审批落盘/热更新副作用）与按需手动触发单个或全部 **Scavenger Bot** 巡检周期（返回 `BotCycleReport`） |
| `GET /api/governance/{status,traces}` | `application/json` | 返回企业治理开关、由 `QuotaLedger::snapshot` 直接序列化的配额使用快照 `QuotaUsageStatus`（原生 `Option<u64>` / `Option<f64>` 上限在未配置时输出 JSON `null`，场景键名为 `workflow_scene`，绝不暴露敏感匹配词或 JWT 密钥）与近期脱敏 OTLP Span 环形缓冲快照 `OtelTracesSnapshot`（未启用企业特性时返回 `200` 零值快照以保证 Console 正常渲染） |
| `GET /api/bench/latest` & `POST /api/bench/run` | `application/json` | 通过 `BenchRunnerHook`（与类型化 `BenchHookError`）返回最新基准评测报告（`{ available, report }`）或触发指定 `suite` 评测（非法 `suite` 名称 Fail-Closed 返回 `400` `"invalid_argument"`；未挂载时 `POST` 返回 `503` `"bench_runner_unavailable"`） |
| `ANY /mcp`（由 `gw-cli` 组合路由挂载） | MCP Streamable HTTP | 委托给 [`control-plane-mcp.md`](./control-plane-mcp.md) 定义的 `gw-mcp` 服务路由 |

### 2.2 `X-Workflow-*` / `X-Harness-*` 双向扩展头协议

| 方向 | Header 名称 | 合法取值 / 格式 | 缺失默认 / 校验动作 |
| :--- | :--- | :--- | :--- |
| **入站请求** | `X-Workflow-Run-Id` | 不透明运行标识（如 `wf_20261228_001`） | 可选；透传记录至 `telemetry_events` |
| **入站请求** | `X-Workflow-Scene` | `ask \| tutor \| refactor \| review \| migration` | 省略默认 `refactor`；**非法值返回 `400 Bad Request`** |
| **入站请求** | `X-Project-Classification` | `public_L1 \| internal_L2 \| secret_L3` | 省略默认 `internal_L2`；**非法值返回 `400 Bad Request`** |
| **入站请求** | `X-Worktree-Id` | Worktree 标识（如 `wt_main`） | 可选 |
| **入站请求** | `X-Card-Lease` | 一次性卡片租约令牌 | 可选；若携带且 `KanbanStore` 未挂载返回 `503`；无效/吊销/过期返回 `401`/`403`；显式场景或密级与卡片不一致返回 `403`；省略时绑定卡片预设场景与密级 |
| **入站请求** | `X-Origin-Model` | 源编码模型/家族提示 | 可选；用于 `review` 场景跨模型家族排异 |
| **入站请求** | `X-Target-Shell` | `bash \| pwsh` | 可选；指定 **Tool Lowering** 目标壳方言（默认按平台推断） |
| **入站请求** | `X-Local-Diagnostics` | `lsp_errors=<int>;git_dirty=<true\|false>` | 可选；记录诊断上下文 |
| **出站响应** | `X-Harness-Policy` | `lock_file_edit \| allow_scoped_write \| suspend_thrashing` | `ask/tutor/review -> lock_file_edit`；`refactor/migration -> allow_scoped_write`；Stage 3 熔断返回 `suspend_thrashing` |
| **出站响应** | `X-Workflow-Scene` | `ask \| tutor \| refactor \| review \| migration` | 回显最终生效的 `WorkflowScene`（含卡片绑定场景） |
| **出站响应** | `X-Active-Tier` | `flagship_minimal \| flash_guided` | 反映实际命中的编译/轨道档位（Stage 2 `Spot Escalation` 覆盖为 `flagship_minimal`） |
| **出站响应** | `X-Route-Trust-Level` | `verified_3rd \| untrusted_relay \| intranet_private` | 反映实际命中的 **Compute Track** 信任等级 |
| **出站响应** | `X-Gateway-Dropped-Params` | 逗号分隔的字段名，按字典序排列 | 仅列出本次 **Compute Track** 按[模型能力](./capability-compiler.md#出站可选参数兼容性)实际剥离的可选参数。未剥离时省略 |

---

## 3. NVIDIA NIM 上游参数归一化

发往 `provider == "nvidia_nim"` 的上游请求在进入连接池前必须执行以下无损转换：

1. **Token 上限映射（`max_completion_tokens -> max_tokens`）**：
   - 若调用方传入 `max_completion_tokens` 且未传 `max_tokens`（或两者并存），写入 `max_tokens` 并移除 `max_completion_tokens`；同时剥离非标准字段 `max_retries`（以及无 `tools`/`functions` 时的冗余 `tool_choice`）。
2. **`logprobs` 与 `top_logprobs` 布尔校验**：
   - `logprobs` 若存在则必须为 JSON 布尔值（`true` / `false`）；`top_logprobs` 仅允许在 `logprobs === true` 时出现，违反则返回 `400 Bad Request`；
   - 若目标模型在 `ModelPricingCatalog` 中显式声明 `supports_logprobs == false`，自动剥离 `logprobs` 与 `top_logprobs`。
3. **角色与历史消息兼容（`developer -> system`）**：
   - 将 `messages[*].role == "developer"` 规范化为 `"system"`（保留可选 `name`）；
   - 对仅含 `reasoning_content` 且缺失 `content` 与 `tool_calls` 的历史 `assistant` 消息补齐 `"content": ""`，避免严格上游返回 `400`。
4. **`stream_options` 注入与单次 `400`/`422` 剥离重试**：
   - 按目标轨道配置 `stream_options_mode: auto | always | never` 处理流式请求（`stream == true`）：
     - `auto`：自动注入 `stream_options: { "include_usage": true }`（保留调用方其他 `stream_options` 键）；若上游返回 `400` 或 `422` 且错误体提及 `stream_options` / `include_usage`（或未知/额外字段校验错误），**剥离 `stream_options` 并在同一轨道最多重试一次**，不计入熔断失败；
     - `always`：始终携带且不剥离重试；
     - `never`：不自动注入 `stream_options`。
5. **Fallback 用量估算（Fallback Usage Estimation）**：
   - 维护每条流 `saw_usage: bool`；若上游返回 `usage`（即便字段为 `0`），以实测值作为权威值；
   - 若上游流未返回 `usage`（如剥离 `stream_options` 或中途截断），使用确定性字符估算：`prompt_tokens = ceil(chars(request_messages_and_tools) / 4)`（非空输入至少 `1`），`completion_tokens = ceil(chars(content + reasoning_content + tool_call_name_and_args) / 4)`，并在遥测事件中标记 `usage_estimated = true`。

---

## 4. WHATWG 1 MiB 有界 SSE 分帧与 Stream IR 归一化

### 4.1 严格 SSE 线切割与有界缓冲

- **行结束符**：严格遵循 WHATWG SSE 规范，**仅**以 `\r\n`、`\r`、`\n`（含跨 TCP 包拆分的 `\r` + `\n`）切分行，严禁在 `U+0085`、`U+2028`、`U+2029` 等 JSON 字符串内合法字符处断行；仅在流第 `0` 字节剥离可选 UTF-8 BOM（`\xEF\xBB\xBF`）。
- **硬性缓冲上限**：`MAX_SSE_FRAME_BYTES = 1_048_576`（`1 MiB`）。若单行或单事件块在遇到换行/空行分隔符前累计字节超过上限，立即断开上游读取，递增轨道失败计数，经 `SecretRedactor` 擦除后下发标准化 SSE 错误帧并紧随 `data: [DONE]\n\n` 结束。

### 4.2 Stream IR 归一化状态机

| 维度 | 归一化契约 |
| :--- | :--- |
| **思考内容统一** | `delta.reasoning_content`（NIM/DeepSeek）透传；`delta.reasoning`（OpenRouter 等）提升为 `delta.reasoning_content`；若两者均未出现而 `delta.content` 起始含 `<think>...</think>` / `<thinking>...</thinking>`，启用有界标签前缀暂存状态机（`OutsideTag -> InsideThink -> PassedBody`，最大回留 `<= 18` 字节，EOF 强制冲刷不丢字节）拆出至 `delta.reasoning_content`。 |
| **增量 `tool_calls` 修复** | 按 `(choice_index, resolved_tool_index)` 追踪工具槽位：缺省 `index` 时按已打开 `id` 匹配或分配递增 `next_tool_index` 并补全出站 JSON 的 `"index"`；重复相同 `function.name` 去重（分段流式名称则拼接）；同 `index` 出现新 `id` 时重置该槽位；`function.arguments` 分片保持低延迟增量透传并在流尾校验完整性。非流式响应出现 `multi_tool_use.parallel` 时展开为标准多工具调用数组。 |
| **`finish_reason` 修复** | 将异构终结原因映射至 OpenAI 闭集（`stop \| length \| tool_calls \| function_call \| content_filter`）；若该 `choice` 已输出过 `delta.tool_calls` 且上游返回 `"stop"` 或空值，自动修复为 `"tool_calls"`；遇到 `"abort"` 或 `"error"` 触发流中错误处理路径。 |
| **跨分片密钥擦除** | 文本/思考/参数增量通过 `SecretRedactor`（`max_secret_len.saturating_sub(1)` 重叠尾）实时擦除为 `[GATEWAY_REDACTED_SECRET]`，并在终结前冲刷尾缓冲。 |
| **流中报错与 `[DONE]` 闭环** | 首帧发送前失败：执行轨道切换或返回擦除后的 HTTP `4xx`/`5xx` JSON；首帧已发往客户端后遭遇 `200` 内嵌 `"error"`、`"abort"`、EOF 早断或 `1 MiB` 超限：输出单条标准 `data: {"error":{"message":"<redacted>","type":"upstream_stream_error","param":null,"code":...}}\n\n` 与**唯一一次** `data: [DONE]\n\n`。 |

---

## 5. 多轨道路由、熔断器与故障切换（Circuit Breaker & Failover）

1. **候选轨道排序与动态治理覆盖**：
   - 按 `model_aliases` 解析或直连目标 `model` 定位主轨道与备选轨道；读取 `TrackHealthRegistry` 中的运行时治理覆盖：被 `route_policy` 标记 `demoted == true` 的轨道排在未降权轨道之后，且 `priority_override.unwrap_or(track.priority)` 替代静态 `track.priority` 参与升序排序；
   - 默认直连路径通过 **Classification Sluice** 过滤掉 `track.trust_level < project_classification` 的轨道（以及 `configured == false` 未配置凭证或处于 `Open` 冷却期的轨道）；当 `enterprise.enabled && enterprise.casbin.enabled` 时，进一步按 `(sub_role, effective_classification, effective_scene, track.trust_level, egress_mode)` 执行 5 元组 `CasbinGovernor::authorize` 过滤（假名化激活时允许以 `"pseudonymized"` 出口模式交由 Casbin 判定低信任轨道，全部拒绝时返回 `403 Forbidden` `casbin_policy_denied` / `classification_sluice_blocked`）。
2. **故障切换条件**：
   - 在**响应头尚未发往客户端前**，若上游返回 `429`、`5xx` 或发生连接/TLS 传输错误（不含已在同轨道触发的 `stream_options` 400/422 单次剥离重试），更新 `TrackHealthRegistry` 失败计数（连续达阈值进入 `Open` 冷却），并按 `priority` 升序切换至下一合法候选轨道。
3. **非阻塞遥测上报**：
   - 每次请求完结（成功、切换后成功或最终失败）通过 `TelemetrySink::record_non_blocking` 提交事件，不阻塞请求返回或流关闭。

---

## 6. `gw-proxy` 公开接口接缝（Public Seams）

- **`ProxyRuntime`**：显式注入 `bind_addr`、`Arc<GatewayConfig>`、`Arc<CredentialBroker>`、`Arc<SecretRedactor>`、`Arc<TrackHealthRegistry>`、`Arc<ModelPricingCatalog>`、`Option<TelemetrySink>`、`reqwest::Client`，M2 组件（`with_kanban`、`with_guards`、`with_compiler`），以及 M3 组件 `with_memory(Arc<dyn MemoryBackend>)`、`with_sleep_worker(SleepCycleWorker)`、`with_bots(BotsProxyHandle)`、`with_enterprise(EnterpriseProxyHandle)` 与 `with_bench_runner(Arc<dyn BenchRunnerHook>)`。
- **`BotsProxyHandle`、`EnterpriseProxyHandle`、`BenchRunnerHook` / `BenchHookError` 与 OIDC 路由层**：
  - `BotsProxyHandle::new(event_bus, activity_tracker, proposal_store, runtime)`：聚合 `Scavenger Bot` 运行时句柄。
  - `EnterpriseProxyHandle`：聚合可选 `OidcAuthenticator`、`CasbinGovernor`、`QuotaLedger`、`ReversiblePseudonymizer` 与 `OtelTracer`。
  - `apply_oidc_layer(router, &state)` 与 `is_loopback_bind_addr(bind_addr)`：幂等挂载 `[C2]` OIDC Bearer JWT 鉴权层（仅当 `enterprise.enabled && enterprise.oidc.enabled` 时生效，豁免 `/healthz`、`/`、`/console*`、`/assets/*` 及环回绑定下的 `/mcp` 与 `/api/*`）。
- **`ProxyState`**：
  - `ProxyState::new(bind_addr, redactor)`：向后兼容极简启动入口（用于 `/healthz` / `/console` 基础测试与 M0 兼容）。
  - `ProxyState::from_runtime(runtime: ProxyRuntime)`：构建完整 **Compute Plane** 运行时状态，并确保已配置轨道在 `TrackHealthRegistry` 中完成初始化注册。
  - `ProxyState::with_middleware_hook(hook: Arc<H>)`、`with_kanban`、`with_guards`、`with_compiler`、`with_memory`、`with_sleep_worker`、`with_bots`、`with_enterprise`、`with_bench_runner`：按需挂载 Tower 洋葱圈钩子与 M2/M3 子系统接缝。
- **M2–M3 `handle_chat_completions` 端到端流水线**：
  1. 持握 `ForegroundActivityTracker::enter_foreground()` 负载退让守卫（SSE 流式响应将该 RAII 守卫移入 `StreamRunner` 直至流结束），解析或生成 W3C `traceparent`，校验入站扩展头与 `X-Card-Lease`（绑定场景/密级或 Fail-Closed `401`/`403`/`503`）；
  2. 对入站 `role == "tool"` 超长输出执行 `Tool Output Folding` 归档折叠；
  3. 执行 `ThrashingTracker` 三阶评估（Stage 2 激活单轮 `Spot Escalation`；Stage 3 立即返回 `X-Harness-Policy: suspend_thrashing` 停机响应并自动阻塞卡片与吊销租约）；
  4. 解析有效目标轨道与档位（`TrackHealth` 动态降权/优先级覆盖 -> `Spot Escalation` 切至旗舰 -> `review` 跨家族异构选择 -> **Classification Sluice** 与 5 元组 `CasbinGovernor` `"direct"` / `"pseudonymized"` 裁决 -> 单次请求级 `QuotaLedger::check_budget` 预算校验，超限返回 `429` `"quota_exceeded"`）；
  5. 按目标候选轨道原始 `target.track.trust_level` 构造 `SluiceWatermark` 检索 `(ActiveTier × WorkflowScene)` 矩阵长期记忆与 **Blackboard** 广播，传入 `CompileInput::with_memory_reminders` 调用 `AdaptiveCompiler::compile`；随后在 `static_prefix_bytes` 之后执行 `ReversiblePseudonymizer::pseudonymize_messages`（`SecretRedactor` 先行，静态系统前缀与 `tools` Schema 零改动），并向 `BotEventBus` 投递脱敏 `OutboundPromptMirrored`；
  6. 入站响应处理严格执行 **`StreamingRedactor` -> `StreamingPseudonymRestorer`（工具参数采用 JSON 字符串转义还原） -> `VirtualToolAccumulator`（`Tool Lowering`） -> 二次 `SecretRedactor`** 四段式流水线（流式与非流式一致），完结时单次提交 `QuotaLedger::commit_usage`、`TelemetrySink`、`BotEventBus`（`SpotEscalationRecovered` / `ToolLoweringFailed` / `TelemetrySampled`）、`SleepCycleWorker`（`TutorSessionCompleted`）与非阻塞 `OtelTracer` Span（附带 `traceparent` 响应头）。
- **服务与路由入口**：`router(ProxyState) -> Router`、`serve(bind_addr, redactor)`、`serve_with_state(bind_addr, state)` 与 `ProxyError`。

<!-- code-anchor: crates/gw-proxy/src/lib.rs -->
<!-- code-anchor: crates/gw-proxy/src/m3_handles.rs -->
<!-- code-anchor: crates/gw-proxy/src/api_memory.rs -->
<!-- code-anchor: crates/gw-proxy/src/api_governance.rs -->
<!-- code-anchor: crates/gw-proxy/build.rs -->
<!-- code-anchor: crates/gw-proxy/src/api.rs -->
<!-- code-anchor: crates/gw-proxy/src/console.rs -->
<!-- code-anchor: crates/gw-proxy/src/sse/tool_calls.rs -->
<!-- code-anchor: crates/gw-memory/src/lib.rs -->
<!-- code-anchor: crates/gw-bots/src/lib.rs -->
<!-- code-anchor: crates/gw-enterprise/src/lib.rs -->
<!-- code-anchor: crates/gw-workflow/src/lib.rs -->
<!-- code-anchor: crates/gw-compiler/src/lib.rs -->
<!-- code-anchor: crates/gw-guards/src/lib.rs -->
