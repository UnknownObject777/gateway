# 无状态算力路由平面契约（`compute-plane-proxy`）

本契约定义 `gw-proxy`（领域概念：**Compute Plane**）的 HTTP 端点协议、`X-Workflow-*` / `X-Project-Classification` / `X-Harness-Policy` 扩展头校验与 **Classification Sluice** 隔离规则、NVIDIA NIM 请求归一化、1 MiB 有界 WHATWG SSE 帧解析与 **Gateway Stream IR** 归一化、多轨道熔断切换及内置 `/console` 观测台契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)
- **一手调研溯源**：[`docs/research/nvidia-nim-and-stream-ir.md`](../research/nvidia-nim-and-stream-ir.md)
- **当前代码锚点**：[`crates/gw-proxy/src/lib.rs`](../../crates/gw-proxy/src/lib.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **严格失败关闭（Fail-Closed Header Validation）**：
   - 对非法的 `X-Workflow-Scene` 或 `X-Project-Classification` 请求头值，立即返回 `400 Bad Request` JSON 错误，**严禁静默降级或回退为默认值**。仅当请求头完全省略时应用规范默认值（`refactor` 与 `internal_L2`）。
2. **Classification Sluice 硬隔离**：
   - 主路由与故障切换（Failover）均强制校验 `project_classification <= track.trust_level`。`internal_L2` 与 `secret_L3` 项目请求**严禁**路由至 `untrusted_relay` 轨道，若无符合密级的可用轨道则返回 `403 Forbidden`。
3. **1 MiB 有界流式与错误擦除**：
   - 所有 SSE 解析缓冲上限锁定为 `MAX_SSE_FRAME_BYTES = 1_048_576`（`1 MiB`），超限立即中止上游流并输出规范 SSE 错误帧 + `data: [DONE]\n\n`；所有错误响应体、流式帧与日志均经 `SecretRedactor` 擦除为 `[GATEWAY_REDACTED_SECRET]`。
4. **M2 运行时集成与 UI 协调**：
   - 在 `gw-proxy` 内按需（通过 `ProxyRuntime` / `ProxyState` 构建器）接入 M2 三大核心能力：`gw-workflow`（`X-Card-Lease` 租约绑定、场景/密级校核、异构 `review` 排异选择与 `/api/kanban/cards*` 环回 REST）、`gw-guards`（入站 `Tool Output Folding`、`/api/blobs/{blob_id}` 与三阶 `ThrashingTracker` / Stage 2 `Spot Escalation` / Stage 3 `suspend_thrashing` 自动阻塞）、`gw-compiler`（`FlagshipMinimal` vs `FlashGuided` 上下文编译、Prefix Cache 静态前缀与出站流式/非流式 `ToolLoweringStream`）。M3（`Blackboard`、`Sleep Cycle`、`Scavenger Bot`、`Reversible Pseudonymization`、`Casbin`）仍不在 M2 实现范围内；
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

1. **候选轨道排序**：
   - 按 `model_aliases` 解析或直连目标 `model` 定位主轨道与备选轨道；
   - 通过 **Classification Sluice** 过滤掉 `track.trust_level < project_classification` 的轨道（以及 `configured == false` 未配置凭证或处于 `Open` 冷却期的轨道）；若全部候选因密级被拦截，返回 `403 Forbidden`（严禁降级穿透至 `untrusted_relay`）。
2. **故障切换条件**：
   - 在**响应头尚未发往客户端前**，若上游返回 `429`、`5xx` 或发生连接/TLS 传输错误（不含已在同轨道触发的 `stream_options` 400/422 单次剥离重试），更新 `TrackHealthRegistry` 失败计数（连续达阈值进入 `Open` 冷却），并按 `priority` 升序切换至下一合法候选轨道。
3. **非阻塞遥测上报**：
   - 每次请求完结（成功、切换后成功或最终失败）通过 `TelemetrySink::record_non_blocking` 提交事件，不阻塞请求返回或流关闭。

---

## 6. `gw-proxy` 公开接口接缝（Public Seams）

- **`ProxyRuntime`**：显式注入 `bind_addr`、`Arc<GatewayConfig>`、`Arc<CredentialBroker>`、`Arc<SecretRedactor>`、`Arc<TrackHealthRegistry>`、`Arc<ModelPricingCatalog>`、`Option<TelemetrySink>`、`reqwest::Client`，以及 M2 组件 `kanban: Option<Arc<KanbanStore>>`、`log_archive: Option<Arc<LogArchiveStore>>`、`thrashing_tracker: Arc<ThrashingTracker>` 与 `compiler: AdaptiveCompiler`（`ProxyRuntime::new` 默认构造 `thrashing_tracker` 与 `compiler`，并支持通过 `with_kanban`、`with_guards`、`with_compiler` 注入或覆盖）。
- **`ProxyState`**：
  - `ProxyState::new(bind_addr, redactor)`：向后兼容极简启动入口（用于 `/healthz` / `/console` 基础测试与 M0 兼容）。
  - `ProxyState::from_runtime(runtime: ProxyRuntime)`：构建完整 **Compute Plane** 运行时状态，并确保已配置轨道在 `TrackHealthRegistry` 中完成初始化注册。
  - `ProxyState::with_middleware_hook(hook: Arc<H>)`、`with_kanban`、`with_guards`、`with_compiler`：按需挂载 Tower 洋葱圈钩子与 M2 状态机/防鬼打墙/编译器接缝。
- **M2 `handle_chat_completions` 6 步流水线**：
  1. 解析入站扩展头并校验 `X-Card-Lease`（绑定场景/密级或 Fail-Closed `401`/`403`/`503`）；
  2. 对入站 `role == "tool"` 超长输出执行 `Tool Output Folding` 归档折叠；
  3. 执行 `ThrashingTracker` 三阶评估（Stage 2 激活单轮 `Spot Escalation`；Stage 3 立即返回 `X-Harness-Policy: suspend_thrashing` 停机响应并自动阻塞卡片与吊销租约）；
  4. 解析有效目标轨道与档位（`Spot Escalation` 切至旗舰 -> `review` 跨家族异构选择且无健康异构候选时返回 `409`/`503` `heterogeneous_review_unavailable` -> **Classification Sluice** -> `TrackHealthRegistry`）；
  5. 调用 `AdaptiveCompiler` 编译上下文与虚拟工具、同步回写请求体（`None` 时移除 `tools` 并清理残留 `tool_choice`/`functions`），并在编译后重算 `prompt_chars`；
  6. 出站 `ToolLoweringStream`（`VirtualToolAccumulator` `64 KiB` 上限扣留校验虚拟工具调用增量并安全转义降级为 `bash`/`pwsh`，失败关闭）与非流式同等降级校验。
- **服务与路由入口**：`router(ProxyState) -> Router`、`serve(bind_addr, redactor)`、`serve_with_state(bind_addr, state)` 与 `ProxyError`。

<!-- code-anchor: crates/gw-proxy/src/lib.rs -->
<!-- code-anchor: crates/gw-proxy/build.rs -->
<!-- code-anchor: crates/gw-proxy/src/api.rs -->
<!-- code-anchor: crates/gw-proxy/src/console.rs -->
<!-- code-anchor: crates/gw-proxy/src/sse/tool_calls.rs -->
<!-- code-anchor: crates/gw-workflow/src/lib.rs -->
<!-- code-anchor: crates/gw-compiler/src/lib.rs -->
<!-- code-anchor: crates/gw-guards/src/lib.rs -->
