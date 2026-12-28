# NVIDIA NIM Wire Normalization, SSE Stream IR & LiteLLM Pricing Trimming

> **Research Date**: 2026-12-28  
> **Wayfinder Issue**: `#4` (`[wayfinder:research]`)  
> **Primary Sources Inspected**: `.reference/litellm/` (`v1.116.0`: `nvidia_nim`, `openai/chat`, `openrouter`, `litellm_core_utils`, `rust/crates/framer`, `rust/crates/model-catalog`, and `model_prices_and_context_window.json`)  
> **Target Deliverables**: `Compute Plane` (`gw-proxy`) wire normalization & SSE Stream IR, `gw-core` `ModelPricingCatalog` & telemetry math, and `configs/model_prices_trimmed.json` in Milestone 1.

---

## Executive Summary

Direct inspection of `.reference/litellm/` establishes the concrete wire behaviors, streaming framing invariants, and pricing catalog gaps that `gw-proxy` (`Compute Plane`) and `gw-core` must handle for NVIDIA NIM (`https://integrate.api.nvidia.com/v1/chat/completions`) and OpenRouter compatibility:

1. **NVIDIA NIM OpenAI-compatible wire quirks**: NIM requires `max_completion_tokens -> max_tokens` mapping (the inverse of OpenAI GPT-5 reasoning models), strict boolean-only `logprobs` with `top_logprobs` gated on `logprobs === true`, `role: "developer"` normalized to `"system"`, and `stream_options: { "include_usage": true }` governed by `stream_options_mode: auto | always | never` with a single `400`/`422` strip-and-retry fallback plus deterministic character-to-token usage estimation when upstream SSE omits `usage`.
2. **Gateway Stream IR invariants**: Inbound SSE streams must normalize `delta.reasoning_content` (NIM/DeepSeek), `delta.reasoning` (OpenRouter), and split `<think>...</think>` tags into a single canonical reasoning stream; repair incremental `delta.tool_calls` (missing `index`, repeated `function.name`, same-index `id` rotation, and split JSON argument fragments); normalize `finish_reason`; enforce WHATWG SSE line splitting (`\r\n`, `\r`, `\n` only) with a hard **bounded line/frame buffer** (`1 MiB`) and `[GATEWAY_REDACTED_SECRET]` overlap-tail scrubbing; and emit clean mid-stream error frames plus a single `data: [DONE]\n\n` terminator.
3. **LiteLLM catalog trimming & 4-tier pricing fallback**: `.reference/litellm/model_prices_and_context_window.json` contains **7,933** top-level keys (`6,800,469` bytes), of which **91** are `nvidia_nim/*` and **21** are `openrouter/*`. Critically, **0 / 81** chat-eligible `nvidia_nim/*` entries carry token pricing (`input_cost_per_token` / `output_cost_per_token`) and only **4 / 81** carry `max_input_tokens`. Trimming to compact/minified chat-eligible `nvidia_nim/*` + `openrouter/*` entries yields **87** records (`~9.8 KiB`, a **99.85%** reduction), paired with a 4-tier lookup fallback (`gateway.yaml` override -> exact provider key -> canonical `<org>/<model>` slug fallback -> `null`/unknown) and a deterministic `estimated_savings_usd` formula that never fabricates synthetic dollar prices.

---

## 1. NVIDIA NIM (`https://integrate.api.nvidia.com/v1/chat/completions`) Wire Normalization

### 1.1 Endpoint Resolution & OpenAI-Compatible Route Dispatch

- LiteLLM resolves `nvidia_nim` to default base URL `https://integrate.api.nvidia.com/v1` and maps that URL back to `custom_llm_provider = "nvidia_nim"` (`.reference/litellm/litellm/litellm_core_utils/get_llm_provider_logic.py:L343-345,L716-719`).
- Chat completion requests append `/chat/completions` unless already present, producing `https://integrate.api.nvidia.com/v1/chat/completions` (`.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L1096-1122`).
- `nvidia_nim` is routed through the standard OpenAI-compatible HTTP chat pipeline (`_OPENAI_CHAT_ROUTE_PROVIDERS` in `.reference/litellm/litellm/main.py:L4707-4724`) using `NvidiaNimConfig(OpenAIGPTConfig, MapsAllowedOpenAIParams)` (`.reference/litellm/litellm/llms/nvidia_nim/chat/transformation.py:L38`, registered at `.reference/litellm/litellm/utils.py:L11321`).

### 1.2 Parameter Mapping (`max_completion_tokens -> max_tokens`) & Allowlists

- **Inverse token-limit mapping**: Unlike OpenAI's GPT-5 reasoning family (`OpenAIGPT5Config`), which rewrites `max_tokens -> max_completion_tokens` (`.reference/litellm/litellm/llms/openai/chat/gpt_reasoning_transformation.py:L176,L415-416,L475-476`), `NvidiaNimConfig.map_openai_params_allowing()` explicitly maps `max_completion_tokens -> max_tokens` before forwarding to NIM (`.reference/litellm/litellm/llms/nvidia_nim/chat/transformation.py:L158-160`).
  - **M1 `gw-proxy` invariant**: When an OpenAI-format client (including `dsh` / `Thin Harness` or reasoning-capable callers) sends `max_completion_tokens` without `max_tokens` (or sends both), the NVIDIA NIM normalizer writes `max_tokens` and strips `max_completion_tokens` so NIM backends do not reject or ignore the cap.
- **Model-specific parameter subsets**: `NvidiaNimConfig.get_supported_openai_params()` narrows allowed OpenAI parameters on legacy NIM models (`google/gemma-2-*` / `google/recurrentgemma-2b` disallow tools/penalties/logprobs; `nvidia/nemotron-4-340b-reward` allows only `stream` and `max_retries`; `google/codegemma-1.1-7b` drops `seed`), while the default NIM profile allows `stream`, `temperature`, `top_p`, `frequency_penalty`, `presence_penalty`, `max_tokens`, `max_completion_tokens` (mapped to `max_tokens`), `stop`, `seed`, `tools`, `tool_choice`, `parallel_tool_calls`, `response_format`, `max_retries`, plus `logprobs`/`top_logprobs` when `_serves_logprobs(model)` is true (`.reference/litellm/litellm/llms/nvidia_nim/chat/transformation.py:L45-125`).
- `max_retries` is always stripped from the upstream JSON body (`optional_params.pop("max_retries", None)` in `.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L881`), and `tool_choice` is removed if neither `tools` nor `functions` is present (`.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L882-883`).

### 1.3 Boolean-Only `logprobs` & `top_logprobs` Validation

- In `.reference/litellm/litellm/llms/nvidia_nim/chat/transformation.py:L21-35`:
  1. `_serves_logprobs(model)` inspects `nvidia_nim/<model>` in the catalog and disables `logprobs`/`top_logprobs` whenever `supports_logprobs is False` (`L21-24`, `L124`). In `.reference/litellm/model_prices_and_context_window.json`, four NIM entries explicitly declare `"supports_logprobs": false`: `mistralai/mistral-large-4-1t-a52b` (`L62280`), `moonshotai/kimi-k3.1-pro` (`L62300`), `nvidia/nemotron-3.5-bolt-e4b` (`L62428`), and `poolside/laguna-xs-2.1` (`L62565`).
  2. `_malformed_logprobs_params()` enforces two wire rules (`L27-35`):
     - `logprobs` **must be a JSON boolean** (`true` or `false`); numeric/integer `logprobs` values (legacy Completions style) are malformed.
     - `top_logprobs` is valid **only when `logprobs === true`** (`top_logprobs_without_logprobs`).
  3. If either condition is violated (and not explicitly dropped/allowed), LiteLLM raises `UnsupportedParamsError` (`400`) explaining: *"NVIDIA takes logprobs as true or false, and returns top_logprobs only with logprobs=true"* (`L145-157`).
- **M1 `gw-proxy` invariant**: Validate `logprobs` is a boolean and `top_logprobs` is accompanied by `logprobs: true` (returning `400 Bad Request` on malformed caller input, or dropping `logprobs`/`top_logprobs` when targeting a NIM model flagged `supports_logprobs: false` in the catalog).

### 1.4 `role: "developer"` -> `"system"` Normalization & Message Hygiene

- OpenAI Chat Completions introduced `role: "developer"` for o1/o3/GPT-5 instruction messages, which non-OpenAI-hosted endpoints (including NVIDIA NIM) reject.
- `targets_openai_hosted_endpoint(custom_llm_provider, api_base)` returns `True` only when `custom_llm_provider == "openai"` and `api_base` is empty or resolves to `*.openai.com` (`.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L126-137`).
- For NIM (`custom_llm_provider = "nvidia_nim"`), `translate_developer_role_for_openai_compatible_endpoint()` invokes `map_developer_role_to_system_role()` (`.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L149-167,L639-656`, `.reference/litellm/litellm/main.py:L5403-5418`), rewriting every message with `role == "developer"` to `{"role": "system", "content": m["content"]}` (`.reference/litellm/litellm/llms/base_llm/base_utils.py:L685-700`).
- When a model declares `supports_mid_conversation_system: false` (e.g., strict Jinja chat templates requiring a single leading system prompt), `hoist_developer_messages_into_leading_system_message()` + `merge_system_message_runs()` (`base_utils.py:L736-746,L830-923`) hoist mid-conversation developer turns into the leading system message and convert a closing developer turn after an assistant message into `role: "user"` so the conversation never ends on an assistant turn (`gpt_transformation.py:L144-167`).
- Additionally, `fill_empty_content_on_reasoning_only_assistant_messages()` (`.reference/litellm/litellm/litellm_core_utils/prompt_templates/common_utils.py:L1949-1964`, invoked in `gpt_transformation.py:L579`) sets `"content": ""` on replayed assistant history messages that carry only `reasoning_content` without `content` or `tool_calls`, preventing strict OpenAI-compatible servers from returning `400`.
- **M1 `gw-proxy` invariant**: On NIM tracks, normalize `role: "developer"` -> `"system"` across `messages` (preserving `name` if present per `_as_system_message()` in `base_utils.py:L736-746`) and ensure replayed reasoning-only assistant messages include `"content": ""` when `tool_calls` is absent.

### 1.5 `stream_options` Injection & Single `400`/`422` Strip-and-Retry

- **Injection asymmetry in LiteLLM**:
  - `OpenAIChatCompletion.get_stream_options()` only auto-injects `{"stream_options": {"include_usage": True}}` when `api_base` is `None` or matches `*.openai.com` (`is_openai_backed_api_base` in `.reference/litellm/litellm/llms/openai/openai.py:L1585-1595`, `.reference/litellm/litellm/llms/openai/common_utils.py:L381-383`).
  - Conversely, LiteLLM's proxy/harness layer (`stream_usage_tracking_updates()` in `.reference/litellm/litellm/proxy/common_request_processing.py:L1191-1225` and `harness/endpoint.py:L767-774`) injects `"stream_options": {"include_usage": True}` for telemetry/billing when `stream == true`, flagging `_litellm_strip_stream_usage` / `stream_usage_injected` so `CustomStreamWrapper` still records usage internally while suppressing synthetic choiceless usage-only chunks if the downstream caller did not request `include_usage` (`.reference/litellm/litellm/litellm_core_utils/streaming_handler.py:L858-863,L3132-3155,L3660-3675`).
- **OpenRouter divergence**: OpenRouter uses top-level `"usage": {"include": true}` rather than `stream_options` (`.reference/litellm/litellm/llms/openrouter/chat/transformation.py:L196-200`).
- **Reject & retry-once pattern**:
  - In `OpenAIChatCompletion.async_streaming()` (`.reference/litellm/litellm/llms/openai/openai.py:L1473-1541`), the request runs in a bounded `for attempt in range(2):` loop. On `openai.UnprocessableEntityError` (`422`), `drop_params_from_unprocessable_entity_error()` inspects `detail[*].loc` to strip rejected parameter keys and retries once; if `attempt > 0`, it aborts via `rejected_resend_error(e)` (`L1520-1521`, `.reference/litellm/litellm/llms/openai/common_utils.py:L455-507`).
  - Some NVIDIA NIM / OpenAI-compatible deployments reject `stream_options` with **`400 Bad Request`** (e.g., `"Extra inputs are not permitted"` or `"unknown field stream_options"`) rather than `422 Unprocessable Entity`.
- **M1 `gw-proxy` contract (`stream_options_mode`)**:
  - Configure per-track `stream_options_mode: auto | always | never` (default `auto` on `nvidia_nim` in `configs/gateway.example.yaml`):
    - `auto`: inject `stream_options: { "include_usage": true }` when `stream: true` (preserving any other caller-supplied `stream_options` keys); if the upstream returns `400` or `422` whose body references `stream_options` / `include_usage` (or an unprocessable/extra-field schema rejection while `stream_options` was injected), **strip `stream_options` and retry at most once** on the same track before counting a failure or failing over.
    - `always`: always send `stream_options: { "include_usage": true }` without stripping on `400`/`422`.
    - `never`: do not inject `stream_options` (pass through only if explicitly sent by the caller, or strip if configured).
  - Downstream client visibility: if the proxy injected `stream_options.include_usage` without the client requesting it, consume the final usage-only chunk for `TelemetrySink` accounting and forward it or strip choiceless usage chunks cleanly depending on client capability (OpenAI-compatible clients tolerate the standard `choices: []` final usage chunk before `[DONE]`).

### 1.6 Fallback Usage Estimation When Upstream SSE Omits `usage`

- In `.reference/litellm/litellm/litellm_core_utils/streaming_chunk_builder_utils.py`:
  - `_calculate_usage_per_chunk()` (`L1173-1285`) initializes `prompt_tokens: int | None = None` and `completion_tokens: int | None = None`, explicitly noting that `None` means *unreported*, whereas an upstream-reported `0` is authoritative and must not be overwritten (`L1181-1184`, `L1218-1225`).
  - `calculate_usage()` (`L1403-1455`) falls back to `token_counter` **only when** `prompt_tokens is None` or `completion_tokens is None`:
    - Prompt fallback (`L1435-1439`): counts serialized `messages` + `tools` + `tool_choice`.
    - Completion fallback (`L1443-1454`): counts assembled `content` + serialized `function_call` / `tool_calls` (`_locally_counted_output()` at `L1913-1929`) + `refusal` + `reasoning_content` (`count_reasoning_tokens()` at `L1145-1159`), setting `total_tokens = prompt_tokens + completion_tokens` (`L1455`).
- In `.reference/litellm/litellm/litellm_core_utils/token_counter.py`:
  - Exact counting uses `tiktoken` (`o200k_base` / `cl100k_base`, `L1747-1771`) up to `TOKEN_COUNTER_MAX_EXACT_CHARS`, extrapolating linearly from evenly spaced samples above that (`L1605-1626`), and uses `_MEDIA_FILE_CHARS_PER_TOKEN = 4` (`len(data) // 4`, `L765,L778`) for character-based estimation.
- **M1 `gw-proxy` fallback estimation invariant**:
  - Track `saw_usage: bool` per stream. Whenever upstream emits a `usage` object (even with `0`), treat its fields (`prompt_tokens`, `completion_tokens`, `prompt_tokens_details.cached_tokens`, `completion_tokens_details.reasoning_tokens`) as authoritative.
  - Whenever upstream omits `usage` (e.g., after stripping `stream_options` on `400`/`422`, or on a mid-stream truncation after partial chunks), estimate deterministically without pulling a BPE tokenizer crate into M1:
    - `estimated_prompt_tokens = ceil(utf8_bytes_or_chars_of(serialized_request_messages_and_tools) / 4)` (minimum `1` when input is non-empty),
    - `estimated_completion_tokens = ceil(chars_of(accumulated_content + accumulated_reasoning_content + accumulated_tool_call_args_and_names) / 4)` (or `0` if zero output characters arrived),
    - Mark the telemetry record with `usage_estimated = true` so `gw report` and `/console` accurately report token estimates without blocking SSE delivery.

---

## 2. SSE Chunk Normalization & Gateway Stream IR Invariants

LiteLLM normalizes heterogeneous SSE streams in two layers: a per-chunk parser (`OpenAIChatCompletionStreamingHandler`, `OpenRouterChatCompletionStreamingHandler`, `BaseModelResponseIterator`) and a stateful stream assembler (`CustomStreamWrapper` + `ChunkProcessor`). In `gw-proxy`, the **Gateway Stream IR** translates upstream provider SSE frames into canonical OpenAI `chat.completion.chunk` JSON frames on the wire while incrementally accumulating state for `TelemetrySink`, `SecretRedactor`, and `TrackHealthRegistry`.

### 2.1 Reasoning Field Normalization (`delta.reasoning_content` vs `delta.reasoning` vs `<think>`)

| Upstream Pattern | Source Anchor | Gateway Stream IR Normalization |
|---|---|---|
| `delta.reasoning_content` (NVIDIA NIM DeepSeek-R1/V3, Nemotron, DeepSeek direct) | `.reference/litellm/litellm/litellm_core_utils/prompt_templates/reasoning_utils.py:L37-38`, `streaming_chunk_builder_utils.py:L1070-1071,L2084-2093` | Canonical field; preserve verbatim in `choices[i].delta.reasoning_content` (after `SecretRedactor` pass) and accumulate for completion token estimation. |
| `delta.reasoning` (OpenRouter, hosted vLLM, GLM-5) | `.reference/litellm/litellm/llms/openai/chat/gpt_transformation.py:L1270-1287,L1320`, `.reference/litellm/litellm/llms/openrouter/chat/transformation.py:L350-352`, `reasoning_utils.py:L39-40` | Pop `delta.reasoning` and write `delta.reasoning_content` when `reasoning_content` is absent/null, ensuring `dsh` (`Thin Harness`) receives a single consistent field across NIM and OpenRouter tracks. |
| Inline `<think>...</think>` (or `<thinking>...</thinking>`) inside `delta.content` | `.reference/litellm/litellm/litellm_core_utils/prompt_templates/reasoning_utils.py:L41-42,L451-474` | LiteLLM's `parse_content_for_reasoning()` uses full-message regex `r"<(?:think|thinking|budget:thinking)>(.*?)</(?:think|thinking|budget:thinking)>(.*)"` (`re.DOTALL`). Because full-string regex fails on chunked SSE, `gw-proxy` must run a **streaming tag state machine** (see below). |

**Streaming `<think>...</think>` Finite-State Extractor Invariant**:
- Maintain a per-choice state (`OutsideTag` | `InsideThink { close_tag }` | `PassedBody`) plus a small bounded tag-prefix holdback buffer (`<= 18` bytes, the length of `"</budget:thinking>"` or `"</think>"` prefix).
- Only activate `<think>` extraction if `delta.reasoning_content` and `delta.reasoning` were **not** already emitted in the stream (matching `extract_reasoning_content()` precedence in `reasoning_utils.py:L37-42`).
- While in `OutsideTag` at stream start (skipping leading whitespace), if incoming `delta.content` begins with `<think>` (or `<thinking>`), transition to `InsideThink`; if `delta.content` is a proper prefix of an opening tag (e.g., `"<thi"`), hold only that short prefix until the next chunk resolves it. Once inside `InsideThink`, emit text chunks as `delta.reasoning_content` (and `delta.content: null`) until the matching closing `</think>` / `</thinking>` arrives (again holding only a trailing partial `</...` prefix across chunk boundaries). After the closing tag, strip immediate separating newlines if desired or emit remaining text as `delta.content`.
- On EOF (`[DONE]` or upstream close) while a short partial `<...` holdback remains, flush the holdback verbatim as `delta.content` (if `OutsideTag`/`PassedBody`) or `delta.reasoning_content` (if `InsideThink`) so **no bytes are ever silently dropped**.

### 2.2 Incremental `delta.tool_calls` Assembly & Repair

Primary-source behavior in `.reference/litellm/litellm/litellm_core_utils/streaming_chunk_builder_utils.py:L379-408,L785-966` and `.reference/litellm/litellm/litellm_core_utils/llm_response_utils/convert_dict_to_response.py:L444-447,L664-707`:

1. **Missing `tool_calls[*].index`**:
   - Some OpenAI-compatible relays omit `index` on `delta.tool_calls` items (e.g., `convert_to_streaming_response_async()` backfills `t["index"] = index` at `convert_dict_to_response.py:L444-447`).
   - LiteLLM's `ChunkProcessor._iter_tool_call_fragments()` and `get_combined_tool_content()` fall back to `tool_call.get("index", 0)` (`streaming_chunk_builder_utils.py:L798,L865`). **Defect in naive `unwrap_or(0)`**: if an upstream emits two parallel tool calls in one chunk (or sequentially with distinct `id`s) while omitting `index`, defaulting every item to `0` merges both calls into slot `0`.
   - **Stream IR repair rule**: Key active tool calls by `(choice_index, resolved_tool_index)`. If `tool_call.index` is present, use it; if `index` is missing:
     - When `tool_call.id` is present and matches an open slot, reuse that slot's index;
     - When `tool_call.id` is present and new, assign `next_tool_index` (monotonic per `choice_index`);
     - When both `index` and `id` are missing (continuation fragment), attach to the most recently opened `tool_call` index on that `choice_index` (or `0` if none), and inject the repaired `"index"` into the outbound SSE `delta.tool_calls` frame.
2. **Repeated vs split `function.name`**:
   - `_join_name_pieces()` (`streaming_chunk_builder_utils.py:L405-407`) checks `pieces[0] if len(set(pieces)) == 1 else "".join(pieces)`, preventing `"read_fileread_file"` when an upstream repeats the full function name on every delta chunk while still supporting character-by-character streamed names.
3. **Same-index `id` rotation**:
   - `get_combined_tool_content()` (`L872-877`) resets `name_pieces` and `type`/`caller` if a non-empty `delta_id` arrives on an existing `index` with a different prior `id`. Stream IR should log/track the new `id` cleanly and never concatenate arguments from two distinct `id`s.
4. **Split JSON `function.arguments` fragments**:
   - Argument chunks arrive as arbitrary UTF-8 string fragments (`"{ \"path\": \"src/"`, `"main.rs\" }"`), concatenated in order (`L798-803,L925-949`), defaulting empty assembled arguments to `"{}"` (`L943`).
   - **Wire invariant**: Outbound SSE `delta.tool_calls[*].function.arguments` fragments MUST be forwarded incrementally without waiting for full JSON completion (preserving TTFT and streaming tool-progress UI), while the Stream IR accumulator buffers fragments up to the frame cap to detect `tool_calls` presence (for `finish_reason` repair and fallback token counting) and validates JSON syntax at stream end for telemetry diagnostics.
5. **Hallucinated `multi_tool_use.parallel` (non-streaming / buffered repair)**:
   - `handle_invalid_parallel_tool_calls()` (`convert_dict_to_response.py:L664-707`, called at `gpt_transformation.py:L982`) expands `function.name == "multi_tool_use.parallel"` (`{"tool_uses": [{"recipient_name": "functions.<name>", "parameters": {...}}]}`) into distinct `ChatCompletionMessageToolCall` items with ids `<id>_0`, `<id>_1`, stripping the `"functions."` prefix (`L689`). Non-streaming `/v1/chat/completions` normalization in `gw-proxy` should apply this exact unwrapping when encountered.

### 2.3 `finish_reason` Normalization & `[DONE]` Termination

- **Provider vocabulary mapping**: `_FINISH_REASON_MAP` and `map_finish_reason()` (`.reference/litellm/litellm/litellm_core_utils/core_helpers.py:L576-660`) normalize non-OpenAI finish reasons into OpenAI's closed set (`"stop" | "length" | "tool_calls" | "function_call" | "content_filter"`):
  - `"stop"`, `"end_turn"`, `"stop_sequence"`, `"STOP"`, `"COMPLETE"`, `"eos"`, `"eos_token"`, `"network_error"`, `"error"`, or unrecognized non-null strings -> `"stop"` (`L578-598,L627,L636,L655-660`).
  - `"length"`, `"max_tokens"`, `"MAX_TOKENS"`, `"CONTINUATION"`, `"model_length"` -> `"length"` (`L580,L598-599,L620,L628`).
  - `"tool_calls"`, `"tool_use"`, `"TOOL_CALL"` -> `"tool_calls"` (`L581,L590,L629`).
  - `"content_filter"`, `"content_filtered"`, `"refusal"`, `"SAFETY"`, `"RECITATION"`, `"sensitive"`, `"guardrail_intervened"` -> `"content_filter"` (`L582,L591,L600-601,L623,L625,L631,L633`).
- **Tool-call `finish_reason` repair**:
  - Some OpenAI-compatible backends emit `finish_reason: "stop"` (or omit `finish_reason`) even when `delta.tool_calls` were emitted. LiteLLM repairs this in three places: `_get_finish_reason()` (`gpt_transformation.py:L958-962`), `_normalize_tool_call_finish_reason()` (`streaming_handler.py:L2723-2730`), and `build_base_choice()` (`streaming_chunk_builder_utils.py:L666-668`).
  - **Stream IR invariant**: Track `saw_tool_calls: bool` per `choice_index`. If `finish_reason` arrives as `"stop"` (or `None` at clean EOF) when `saw_tool_calls == true`, normalize it to `"tool_calls"`.
- **Upstream abort detection**:
  - `finish_reason == "abort"` (`gpt_transformation.py:L1315-1319`, `base_model_iterator.py:L112-140,L206-207`) signals an abnormal mid-stream abort by vLLM/SGLang-backed endpoints and must trigger mid-stream error emission (`500` / track failure) rather than silent success.
- **`[DONE]` termination**:
  - `STREAM_SSE_DONE_STRING = "[DONE]"` (`.reference/litellm/litellm/constants.py:L806`, `base_model_iterator.py:L194-203`, `proxy/common_request_processing.py:L2186`, `proxy/proxy_server.py:L11995`).
  - `gw-proxy` must emit `data: [DONE]\n\n` **exactly once** when closing any SSE stream (on upstream `[DONE]`, on clean EOF after `finish_reason`, or immediately after a mid-stream SSE error frame).

### 2.4 Bounded Line Buffering, SSE Spec Splitting & `SecretRedactor` Overlap Tail

Primary sources: `.reference/litellm/litellm/rust/crates/framer/src/{lib.rs,sse.rs,framed.rs,error.rs}` and `.reference/litellm/litellm/llms/custom_httpx/sse_lines.py`.

1. **Strict WHATWG SSE line-ending splitting**:
   - As documented in `sse_lines.py:L1-8`, Python's `splitlines()` (and naive Unicode line splitters) split on `U+0085`, `U+2028`, `U+2029`, `\x0b`, `\x0c`, which are valid **unescaped** characters inside JSON string literals and would corrupt `data:` JSON frames.
   - Both `sse_lines.py:L15-48` and Rust `framer`'s `sse.rs:L230-260` split **exclusively** on `\r\n`, `\r`, or `\n`, handling `\r` split across two TCP chunks (`_after_cr` in `sse_lines.py:L38-39`; `!self.bytes.ends_with(b"\r")` in `sse.rs:L180`).
   - Strip a leading UTF-8 BOM (`\xEF\xBB\xBF`) **only at byte 0 of the stream** (`skip_bom` / `fields_start` in `sse.rs:L30,L155-160,L217-228`).
2. **Event assembly vs relay**:
   - Multiple consecutive `data:` lines within one SSE block (terminated by a blank line) join with `\n` (`sse.rs:L32,L278-281,L316-321`). Comment lines (`:` prefix) and blank keepalive blocks dispatch no event (`sse.rs:L10,L380-382`).
   - `SseCodec::decode_eof` drops an incomplete trailing block without a closing blank line (`sse.rs:L64-67,L524-538`), whereas `blocks()` yields it with `event: None` (`sse.rs:L94-105,L171-186`).
3. **Hard bounded line/frame buffer (fixing `framer`'s unbounded `Unread.bytes`)**:
   - Notice that `.reference/litellm/litellm/rust/crates/framer/src/sse.rs:L163-205` appends incoming chunks into `Unread.bytes` (`BytesMut`) **without a size cap**—meaning a malformed or malicious upstream sending gigabytes without a newline/blank line causes unbounded memory growth.
   - **M1 `gw-proxy` invariant**: Enforce a strict `MAX_SSE_LINE_BYTES` / `MAX_SSE_FRAME_BYTES` cap (e.g., **`1 MiB`** = `1_048_576` bytes). If `pending.len() + incoming.len() > MAX_SSE_FRAME_BYTES` before finding a delimiter, immediately abort upstream reading, emit a clean mid-stream SSE error frame (`frame_size_limit_exceeded`), mark the track degraded in `TrackHealthRegistry`, and close with `data: [DONE]\n\n`.
4. **Cross-chunk `SecretRedactor` overlap tail**:
   - Before emitting normalized `data: <json>\n\n` frames (and on raw/non-JSON fallback frames or upstream error bodies), scrub with `SecretRedactor` (`aho-corasick` `LeftmostLongest` automaton replacing matches with `[GATEWAY_REDACTED_SECRET]`).
   - When scrubbing across streamed text deltas (`delta.content` / `delta.reasoning_content` / `delta.tool_calls[*].function.arguments`), maintain a bounded overlap tail of **`max_secret_len.saturating_sub(1)` bytes** across delta boundaries (safe no-op when `max_secret_len == 0`), flushing the remaining tail before `finish_reason` / `[DONE]`. For complete SSE `data:` JSON frames within the `1 MiB` frame cap, whole-frame redaction also catches secrets inside single JSON fields, while the delta overlap tail catches secrets split across multiple `delta.content` chunks.

### 2.5 Clean Mid-Stream Error Emission & Track Health Recording

- **In-band HTTP 200 error payloads**:
  - OpenAI-compatible backends (OpenRouter, vLLM, SGLang, NIM relays) can return HTTP `200 OK` headers and later emit either a top-level error object `data: {"error": {"message": "...", "code": ...}}` (`gpt_transformation.py:L1290-1313`, `openrouter/chat/transformation.py:L331-347`) or `choices[0].finish_reason == "error"` (`openrouter/chat/transformation.py:L40-60`).
- **Mid-stream transport/EOF failures**:
  - If an upstream stream drops TCP/TLS **before** any `finish_reason` or `[DONE]` (`_should_fail_on_clean_eof` / `_log_stream_failure_and_raise` in `streaming_handler.py:L3164-3173,L3400-3411`), vs dropping after `finish_reason` was already observed (`L3401-3408`).
- **M1 `gw-proxy` mid-stream error invariant**:
  - **Pre-first-chunk failure** (before HTTP `200` SSE headers are sent to the client): failover across eligible `Compute Track`s (`project_classification <= track.trust_level`) or return an HTTP `4xx`/`5xx` JSON error (body scrubbed by `SecretRedactor`).
  - **Post-first-chunk failure** (HTTP `200` SSE headers already flushed on the wire—in-band `"error"`, `finish_reason: "abort" | "error"`, transport drop before `finish_reason`, or `1 MiB` frame cap breach):
    1. Scrub the error message with `SecretRedactor` (`[GATEWAY_REDACTED_SECRET]`).
    2. Emit a single OpenAI-compatible SSE error frame followed by `[DONE]` (`_sse_error_frames()` in `.reference/litellm/litellm/proxy/common_request_processing.py:L2090-2092` and `openai_sse_error_frame()` in `.reference/litellm/litellm/proxy/proxy_server.py:L12220-12237`):
       ```text
       data: {"error":{"message":"<redacted>","type":"upstream_stream_error","param":null,"code":<status_or_502>}}

       data: [DONE]

       ```
    3. Record the failure on `TrackHealthRegistry` (`consecutive_failures`, `last_error_code`, circuit-breaker transition) and record partial telemetry via non-blocking `TelemetrySink::try_send` without panicking.

---

## 3. LiteLLM `model_prices_and_context_window.json` Trimming & Pricing Resolution

### 3.1 Primary Catalog Statistics & `nvidia_nim/*` Completeness Audit

Measured directly against `.reference/litellm/model_prices_and_context_window.json` (cross-checked with `.reference/litellm/litellm/rust/crates/model-catalog/src/{catalog.rs,pricing.rs,resolve/mod.rs,resolve/names.rs}`):

- **Total top-level keys**: **7,933** (`6,800,469` bytes / `6.49 MiB`), including 2 non-model metadata sections recognized by `Catalog::parse_rows()` (`sample_spec` at `L195` and `fallback_generalizations` at `L83746`, see `catalog.rs:L18-21,L638-640`).
- **`nvidia_nim/*` entries**: **91** total (`L62063-62695`):
  - `mode: "chat"`: **47**
  - `mode` omitted (`None`, treated as `RowMode::Chat` in `pricing.rs:L80-81`): **34** -> **81 chat-eligible entries**
  - `mode: "completion"`: **1** (`nvidia_nim/bigcode/starcoder2-15b` at `L62087`)
  - `mode: "embedding"`: **6**
  - `mode: "rerank"`: **3** (`L62681-62695`)
- **`openrouter/*` entries**: **21** total (`L130464-130601`, `L150106-150166`):
  - `mode: "chat"`: **6** (`deepseek/deepseek-v4-pro`, `deepseek/deepseek-v4-flash`, `openai/gpt-6.2-astra`, `openai/gpt-6.2-sol`, `anthropic/claude-fable-5.2`, `google/gemini-4-hydrogen`)
  - `mode: "decisions"`: **15** (routing decider entries with `output_cost_per_token: 0.0` and no `max_output_tokens`, `L130492-130601`)

#### Exact Field Completeness Comparison (`model_prices_and_context_window.json`)

| Schema Field | `nvidia_nim/*` All (`91`) | `nvidia_nim/*` Chat/Unset (`81`) | `openrouter/*` Chat (`6`) | `openrouter/*` All (`21`) | Notes & Primary Source Evidence |
|---|---:|---:|---:|---:|---|
| `input_cost_per_token` | `3 / 91` (`3.3%`) | **`0 / 81` (`0%`)** | `6 / 6` (`100%`) | `21 / 21` (`100%`) | All 3 `nvidia_nim/*` entries with `input_cost_per_token` are `mode: "rerank"` set to `0.0` (`L62681-62695`). |
| `output_cost_per_token` | `3 / 91` (`3.3%`) | **`0 / 81` (`0%`)** | `6 / 6` (`100%`) | `21 / 21` (`100%`) | Same 3 `rerank` entries (`0.0`). |
| `cache_read_input_token_cost` | `0 / 91` (`0%`) | `0 / 81` (`0%`) | `6 / 6` (`100%`) | `6 / 21` (`28.6%`) | Required for `estimated_savings_usd` cache-hit delta. |
| `output_cost_per_reasoning_token` | `0 / 91` (`0%`) | `0 / 81` (`0%`) | `1 / 6` (`16.7%`) | `1 / 21` (`4.8%`) | Present on `openrouter/google/gemini-4-hydrogen` (`L150166`, `7.5e-06`). |
| `max_input_tokens` | `4 / 91` (`4.4%`) | **`4 / 81` (`4.9%`)** | `6 / 6` (`100%`) | `18 / 21` (`85.7%`) | Present on `nvidia_nim/minimaxai/minimax-m3.1-flash` (`L62249`), `qwen/qwen4-35b-a3b` (`L62575`), `thinkingmachines/inkling-2-{mini,small}` (`L62609,L62622`). |
| `max_output_tokens` | `15 / 91` (`16.5%`) | `15 / 81` (`18.5%`) | `6 / 6` (`100%`) | `6 / 21` (`28.6%`) | Omitted on the remaining 66 `nvidia_nim/*` chat/unset rows. |
| `max_tokens` (legacy key) | `0 / 91` | `0 / 81` | `0 / 6` | `0 / 21` | Superseded by `max_input_tokens` + `max_output_tokens` (`pricing.rs:L86-87`). |
| `supports_function_calling` | `9 / 91` (`9.9%`) | `9 / 81` (`11.1%`) | `6 / 6` (`100%`) | `6 / 21` (`28.6%`) | Missing on 72 `nvidia_nim/*` chat rows. |
| `supports_reasoning` | `4 / 91` (`4.4%`) | `4 / 81` (`4.9%`) | `6 / 6` (`100%`) | `6 / 21` (`28.6%`) | Missing on 77 `nvidia_nim/*` chat rows. |
| `supports_prompt_caching` | `0 / 91` (`0%`) | `0 / 81` (`0%`) | `4 / 6` (`66.7%`) | `4 / 21` (`19.0%`) | Absent on all `nvidia_nim/*` rows. |
| `supports_logprobs` | `4 / 91` (`4.4%`) | `4 / 81` (`4.9%`) | `0 / 6` (`0%`) | `0 / 21` (`0%`) | Explicitly `false` on the 4 NIM rows cited in §1.3; `transformation.py:L24` treats absent as `true`. |

**Key implication**: `nvidia_nim/*` rows in LiteLLM's upstream catalog are primarily endpoint/capability stubs (`source`, `supported_endpoints`) and **systematically omit cost and context-window fields**. Furthermore, cross-checking `<org>/<model>` slugs shows that many `nvidia_nim/<org>/<model>` models have pricing/context metadata only under `openrouter/*`, sibling providers, or user `gateway.yaml` overrides—never under `nvidia_nim/*` itself.

### 3.2 Trimming Algorithm & Compact JSON Schema (`configs/model_prices_trimmed.json`)

To avoid shipping a `6.8 MB` JSON file or inflating Git LOC churn under the Architecture Debt Ratchet, `configs/model_prices_trimmed.json` is generated deterministically from `.reference/litellm/model_prices_and_context_window.json`:

1. **Row Selection Filter**:
   - Skip top-level sections (`sample_spec`, `fallback_generalizations`) and any non-object value (`catalog.rs:L195-208`).
   - Keep an entry `k` iff:
     - `k.startswith("nvidia_nim/")` OR `k.startswith("openrouter/")`, AND
     - `entry.get("mode") in (None, "chat")` (matching `row_facts()` in `pricing.rs:L80-81`, which classifies omitted `mode` and `"chat"` as `RowMode::Chat`, while excluding `embedding`, `rerank`, `completion`, and `openrouter/*` `decisions` rows).
   - **Resulting entry count**: **87** (`81` `nvidia_nim/*` + `6` `openrouter/*`).
2. **Field Projection & Null Stripping**:
   - Project only the compact M1 metadata schema (dropping `source`, `supported_endpoints`, `deprecation_date`, `provider_specific_entry`, etc., and omitting any `null` / absent keys):
     - `litellm_provider` (string, optional if derivable from key prefix)
     - `input_cost_per_token` (f64, optional)
     - `output_cost_per_token` (f64, optional)
     - `cache_read_input_token_cost` (f64, optional)
     - `output_cost_per_reasoning_token` (f64, optional)
     - `max_input_tokens` (u64, optional)
     - `max_output_tokens` (u64, optional)
     - `supports_function_calling` (bool, optional)
     - `supports_reasoning` (bool, optional)
     - `supports_prompt_caching` (bool, optional)
     - `supports_logprobs` (bool, optional — needed by NIM `logprobs` capability gate in §1.3)
3. **Minified Serialization**:
   - Emit sorted-key, zero-whitespace JSON (`separators=(",", ":")` / `serde_json::to_string`): **87 entries in `9,790` bytes (~9.56 KiB)** — a **99.856%** size reduction vs `6,800,469` bytes (`1` line in git diff).

Example trimmed entries (minified on disk, pretty-printed here for readability):
```json
{
  "nvidia_nim/mistralai/mistral-large-4-1t-a52b": {
    "litellm_provider": "nvidia_nim",
    "max_output_tokens": 262144,
    "supports_function_calling": true,
    "supports_logprobs": false
  },
  "openrouter/deepseek/deepseek-v4-flash": {
    "cache_read_input_token_cost": 1.8e-08,
    "input_cost_per_token": 9e-08,
    "litellm_provider": "openrouter",
    "max_input_tokens": 1048576,
    "max_output_tokens": 393216,
    "output_cost_per_token": 1.8e-07,
    "supports_function_calling": true,
    "supports_reasoning": true
  }
}
```

### 3.3 4-Tier Lookup Fallback Hierarchy (`ModelPricingCatalog`)

LiteLLM's Rust `model-catalog` crate resolves candidates via `Candidates::potential(model, provider)` + `lookup()` (`resolve/names.rs:L15-90`, `resolve/mod.rs:L110-161`), trying `provider/model`, `model`, `split_model`, and stripped snapshot variants, and checks `provider_matches()` before falling back to regex `fallback_generalizations`. Because `nvidia_nim/*` rows frequently lack pricing/context fields even when the row exists, `gw-core`'s `ModelPricingCatalog` implements a **4-tier field-completing lookup**:

1. **Tier 1 — Explicit `gateway.yaml` override** (highest priority):
   - Check `models` / `model_aliases` configuration for the requested alias or upstream model ID (`context_window` / `max_input_tokens`, `max_output_tokens`, `input_cost_per_token`, `output_cost_per_token`, `cache_read_input_token_cost`, `output_cost_per_reasoning_token`).
2. **Tier 2 — Exact provider-prefixed catalog key**:
   - Look up `<track_provider>/<model_id>` (e.g., `nvidia_nim/<org>/<model>` or `openrouter/<org>/<model>`), matching case-insensitively after exact match (mirroring `Catalog::lookup` in `catalog.rs:L96-98,L455-473`).
3. **Tier 3 — Canonical `<org>/<model>` slug fallback**:
   - When Tier 2 misses OR returns a sparse `nvidia_nim/*` entry missing pricing or `max_input_tokens`:
     - Derive canonical slug `<org>/<model>` (stripping `nvidia_nim/` or `openrouter/` prefix; also strip `:free` / dated suffixes if exact slug misses).
     - Probe `openrouter/<org>/<model>` (or bare `<org>/<model>` / `<model>` if present in catalog) to **backfill missing pricing/context fields** while keeping any Tier 2 capability flags (such as `nvidia_nim`'s `supports_logprobs: false`) intact.
4. **Tier 4 — `None` (`null` in JSON) when unknown**:
   - If neither `gateway.yaml` nor the trimmed catalog provides a field, return `None` (`null` in `/v1/models` JSON and `$0.0` unpriced cost contribution with `unpriced: true` flag). **Never fabricate synthetic dollar prices.**

### 3.4 Deterministic `estimated_savings_usd` Formula

Aligned with `TelemetrySnapshot` (`gw-core`) and [core-ir-and-pipeline.md](../architecture/core-ir-and-pipeline.md) (§3.2):

$$\text{estimated\_cost\_usd} = \text{billable\_input\_tokens} \times r_{\text{in}} + \text{completion\_text\_tokens} \times r_{\text{out}} + \text{reasoning\_tokens} \times r_{\text{reason}} + \text{cached\_tokens} \times r_{\text{cache}}$$

where:
- $\text{cached\_tokens} = \min(\text{prompt\_tokens}, \text{prompt\_tokens\_details.cached\_tokens or } 0)$, and $\text{billable\_input\_tokens} = \text{prompt\_tokens} - \text{cached\_tokens}$;
- $r_{\text{in}} = \text{input\_cost\_per\_token}$ (`0.0` if Tier 4 `None`), $r_{\text{out}} = \text{output\_cost\_per\_token}$ (`0.0` if `None`), $r_{\text{reason}} = \text{output\_cost\_per\_reasoning\_token} \text{ or } r_{\text{out}}$, $r_{\text{cache}} = \text{cache\_read\_input\_token\_cost} \text{ or } r_{\text{in}}$ (matching LiteLLM's `CacheReadFallback::InputRate` in `lower.rs:L281`).

And **deterministic savings**:

$$\text{estimated\_savings\_usd} = \text{cached\_tokens} \times \max(0.0,\; r_{\text{in}} - r_{\text{cache}}) + \text{baseline\_delta\_usd}$$

where:
- $\text{baseline\_delta\_usd} = \max(0.0,\; \text{baseline\_cost\_usd} - \text{estimated\_cost\_usd})$ **only** when an explicit `baseline_track` (or reference rate) is configured for comparison; otherwise `0.0`.
- When $r_{\text{in}}$ or $r_{\text{cache}}$ is `None` (Tier 4 unknown), cache savings contribute `0.0` (never fabricated).

---

## 4. Milestone 1 Implementation Checklist

- **`gw-core`**:
  - Implement `ModelPricingCatalog` loading compact `configs/model_prices_trimmed.json`, applying the 4-tier lookup (`gateway.yaml` override -> exact `<provider>/<id>` -> `<org>/<model>` slug fallback -> `None`), and computing `estimated_cost_usd` + `estimated_savings_usd`.
  - Define `StreamOptionsMode` (`Auto | Always | Never`), `TrackHealthRegistry`, and `TelemetrySink::try_send` (`usage_estimated: bool`, `cached_tokens`).
- **`gw-proxy`**:
  - Pre-flight NIM request normalizer (`max_completion_tokens -> max_tokens`, boolean `logprobs` + `top_logprobs` validation, `role: "developer"` -> `"system"`, reasoning-only assistant empty `content`, `stream_options` injection + single `400`/`422` strip-and-retry).
  - Bounded SSE line/frame parser (`MAX_SSE_FRAME_BYTES = 1 MiB`, strict `\r\n` / `\r` / `\n` splitting, BOM handling) + Stream IR normalizer (`delta.reasoning` -> `delta.reasoning_content`, `<think>...</think>` holdback state machine, `delta.tool_calls` missing `index`/name-repeat/`id`-rotation repair, `finish_reason` normalization, `SecretRedactor` overlap-tail scrubbing, mid-stream SSE error frame + single `data: [DONE]\n\n`, and `ceil(chars / 4)` fallback usage estimation).
- **`configs/`**:
  - Ship minified `configs/model_prices_trimmed.json` (`87` chat entries, `~9.8 KiB`) and reference `pricing_catalog_path: "configs/model_prices_trimmed.json"` in `configs/gateway.example.yaml`.
