use std::collections::BTreeMap;

use axum::http::StatusCode;
use gw_core::{ChatMessageIr, ChatRequestIr, ResolvedModelPricing, StreamOptionsMode, UsageIr};
use serde_json::{json, Map, Value};

use crate::error::ApiError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FinishReasonOutcome {
    Normalized(&'static str),
    Abort,
}

/// Normalizes heterogeneous provider `finish_reason` values into `OpenAI`'s closed set.
pub(crate) fn normalize_finish_reason(raw: &str) -> FinishReasonOutcome {
    match raw {
        "abort" | "error" => FinishReasonOutcome::Abort,
        "length" | "max_tokens" | "MAX_TOKENS" | "CONTINUATION" | "model_length" => {
            FinishReasonOutcome::Normalized("length")
        }
        "tool_calls" | "tool_use" | "TOOL_CALL" => FinishReasonOutcome::Normalized("tool_calls"),
        "function_call" => FinishReasonOutcome::Normalized("function_call"),
        "content_filter"
        | "content_filtered"
        | "refusal"
        | "SAFETY"
        | "RECITATION"
        | "sensitive"
        | "guardrail_intervened" => FinishReasonOutcome::Normalized("content_filter"),
        _ => FinishReasonOutcome::Normalized("stop"),
    }
}

/// Deterministic fallback token estimate: `ceil(chars / 4)` (min `1` for non-empty input).
#[must_use]
pub(crate) fn estimate_tokens_from_chars(chars: usize) -> u64 {
    if chars == 0 {
        0
    } else {
        (chars as u64).div_ceil(4)
    }
}

/// Validates inbound `OpenAI` Chat Completions JSON and checks `logprobs`/`top_logprobs` rules.
pub(crate) fn validate_inbound_chat_request(
    body: &Map<String, Value>,
) -> Result<(String, bool), ApiError> {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request("invalid_model", "request requires non-empty `model`")
        })?
        .to_string();

    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_messages",
                "request requires non-empty `messages` array",
            )
        })?;
    for msg in messages {
        if !msg.is_object() {
            return Err(ApiError::bad_request(
                "invalid_messages",
                "each item in `messages` must be a JSON object",
            ));
        }
    }

    if let Some(logprobs) = body.get("logprobs") {
        if !logprobs.is_null() && !logprobs.is_boolean() {
            return Err(ApiError::bad_request(
                "invalid_logprobs",
                "NVIDIA NIM requires `logprobs` to be a boolean (`true` or `false`)",
            ));
        }
    }

    if let Some(top_logprobs) = body.get("top_logprobs") {
        if !top_logprobs.is_null() {
            let logprobs_true = body.get("logprobs").and_then(Value::as_bool) == Some(true);
            if !logprobs_true {
                return Err(ApiError::bad_request(
                    "invalid_top_logprobs",
                    "`top_logprobs` is only valid when `logprobs` is `true`",
                ));
            }
        }
    }

    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    Ok((model, stream))
}

/// Converts inbound JSON map into [`ChatRequestIr`] for reserved `InboundRequestHook` execution,
/// then applies any IR modifications back into `body`.
pub(crate) fn into_chat_request_ir(body: &Map<String, Value>) -> ChatRequestIr {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<ChatMessageIr>(v.clone()).ok())
                .collect()
        });

    let mut extra = BTreeMap::new();
    for (k, v) in body {
        if !matches!(
            k.as_str(),
            "model"
                | "messages"
                | "tools"
                | "tool_choice"
                | "stream"
                | "temperature"
                | "top_p"
                | "max_tokens"
                | "max_completion_tokens"
                | "logprobs"
                | "top_logprobs"
                | "stream_options"
        ) {
            extra.insert(k.clone(), v.clone());
        }
    }

    ChatRequestIr {
        model,
        messages,
        tools: body.get("tools").and_then(Value::as_array).cloned(),
        tool_choice: body.get("tool_choice").cloned(),
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        temperature: body.get("temperature").and_then(Value::as_f64),
        top_p: body.get("top_p").and_then(Value::as_f64),
        max_tokens: body.get("max_tokens").and_then(Value::as_u64),
        max_completion_tokens: body.get("max_completion_tokens").and_then(Value::as_u64),
        logprobs: body.get("logprobs").cloned(),
        top_logprobs: body
            .get("top_logprobs")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok()),
        stream_options: body.get("stream_options").cloned(),
        workflow_scene: None,
        project_classification: None,
        workflow_run_id: None,
        extra,
    }
}

/// Counts prompt characters across `messages`, `tools`, and `tool_choice` for fallback usage estimation.
#[must_use]
pub(crate) fn count_prompt_chars(body: &Map<String, Value>) -> usize {
    let mut total = 0usize;
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            if let Some(obj) = msg.as_object() {
                if let Some(role) = obj.get("role").and_then(Value::as_str) {
                    total = total.saturating_add(role.chars().count());
                }
                if let Some(name) = obj.get("name").and_then(Value::as_str) {
                    total = total.saturating_add(name.chars().count());
                }
                if let Some(content) = obj.get("content") {
                    total = total.saturating_add(count_value_chars(content));
                }
                if let Some(reasoning) = obj.get("reasoning_content") {
                    total = total.saturating_add(count_value_chars(reasoning));
                }
                if let Some(tool_calls) = obj.get("tool_calls") {
                    total = total.saturating_add(count_value_chars(tool_calls));
                }
            }
        }
    }
    if let Some(tools) = body.get("tools") {
        if !tools.is_null() {
            total = total.saturating_add(count_value_chars(tools));
        }
    }
    if let Some(tool_choice) = body.get("tool_choice") {
        if !tool_choice.is_null() {
            total = total.saturating_add(count_value_chars(tool_choice));
        }
    }
    total
}

fn count_value_chars(val: &Value) -> usize {
    match val {
        Value::Null => 0,
        Value::String(s) => s.chars().count(),
        other => serde_json::to_string(other).map_or(0, |s| s.chars().count()),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct NormalizedUpstreamRequest {
    pub payload: Map<String, Value>,
    pub can_strip_retry_stream_options: bool,
    pub dropped_params: Vec<&'static str>,
}

/// Normalizes a Chat Completions JSON object for the selected upstream `Compute Track`.
pub(crate) fn normalize_upstream_payload(
    source: &Map<String, Value>,
    provider: &str,
    upstream_model: &str,
    stream: bool,
    stream_options_mode: StreamOptionsMode,
    model: &ResolvedModelPricing,
) -> NormalizedUpstreamRequest {
    let mut payload = source.clone();
    payload.insert(
        "model".to_string(),
        Value::String(upstream_model.to_string()),
    );
    payload.remove("max_retries");

    let has_tools = payload
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let has_functions = payload
        .get("functions")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if !has_tools && !has_functions {
        payload.remove("tool_choice");
    }

    let dropped_params = gw_compiler::drop_unsupported_params(&mut payload, model);

    if provider == "nvidia_nim" {
        if let Some(mct) = payload.remove("max_completion_tokens") {
            if !mct.is_null() && payload.get("max_tokens").is_none_or(Value::is_null) {
                payload.insert("max_tokens".to_string(), mct);
            }
        }

        if let Some(Value::Array(messages)) = payload.get_mut("messages") {
            for msg in messages.iter_mut() {
                let Some(obj) = msg.as_object_mut() else {
                    continue;
                };
                if obj.get("role").and_then(Value::as_str) == Some("developer") {
                    obj.insert("role".to_string(), Value::String("system".to_string()));
                }
                if obj.get("role").and_then(Value::as_str) == Some("assistant") {
                    let has_reasoning = obj.get("reasoning_content").is_some_and(|v| !v.is_null());
                    let missing_content = obj.get("content").is_none_or(Value::is_null);
                    let missing_tools = obj.get("tool_calls").is_none_or(Value::is_null);
                    if has_reasoning && missing_content && missing_tools {
                        obj.insert("content".to_string(), Value::String(String::new()));
                    }
                }
            }
        }
    }

    let mut can_strip_retry = false;
    if stream {
        match stream_options_mode {
            StreamOptionsMode::Auto => {
                inject_include_usage(&mut payload);
                can_strip_retry = true;
            }
            StreamOptionsMode::Always => {
                inject_include_usage(&mut payload);
            }
            StreamOptionsMode::Never => {}
        }
    }

    NormalizedUpstreamRequest {
        payload,
        can_strip_retry_stream_options: can_strip_retry,
        dropped_params,
    }
}

fn inject_include_usage(payload: &mut Map<String, Value>) {
    match payload.get_mut("stream_options") {
        Some(Value::Object(obj)) => {
            if obj.get("include_usage").is_none_or(Value::is_null) {
                obj.insert("include_usage".to_string(), Value::Bool(true));
            }
        }
        _ => {
            payload.insert(
                "stream_options".to_string(),
                json!({ "include_usage": true }),
            );
        }
    }
}

/// Checks whether a `400`/`422` error response indicates the upstream rejected `stream_options`.
pub(crate) fn is_stream_options_rejection(status: StatusCode, body_text: &str) -> bool {
    if status != StatusCode::BAD_REQUEST && status != StatusCode::UNPROCESSABLE_ENTITY {
        return false;
    }
    let lower = body_text.to_ascii_lowercase();
    lower.contains("stream_options")
        || lower.contains("include_usage")
        || lower.contains("extra inputs are not permitted")
        || lower.contains("unknown field")
        || lower.contains("additional properties")
}

/// Extracts complete `<think>...</think>` / `<thinking>...</thinking>` / `<budget:thinking>...</budget:thinking>`
/// blocks from a non-streaming `message.content` string.
pub(crate) fn extract_inline_think_complete(text: &str) -> Option<(String, String)> {
    let trimmed_start = text.trim_start();
    let pairs = [
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("<budget:thinking>", "</budget:thinking>"),
    ];
    for (open, close) in pairs {
        if let Some(after_open) = trimmed_start.strip_prefix(open) {
            if let Some(close_idx) = after_open.find(close) {
                let reasoning = after_open[..close_idx].to_string();
                let body = after_open[close_idx + close.len()..].to_string();
                return Some((reasoning, body));
            }
        }
    }
    None
}

/// Normalizes a non-streaming `OpenAI` Chat Completions JSON response and extracts [`UsageIr`].
pub(crate) fn normalize_non_streaming_response(
    mut value: Value,
    prompt_chars: usize,
) -> (Value, UsageIr) {
    let mut completion_chars = 0usize;

    if let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices.iter_mut() {
            let Some(choice_obj) = choice.as_object_mut() else {
                continue;
            };
            let mut has_tool_calls = false;

            if let Some(msg) = choice_obj.get_mut("message").and_then(Value::as_object_mut) {
                if msg.get("reasoning_content").is_none_or(Value::is_null) {
                    if let Some(reasoning) = msg.remove("reasoning") {
                        if !reasoning.is_null() {
                            msg.insert("reasoning_content".to_string(), reasoning);
                        }
                    }
                } else {
                    msg.remove("reasoning");
                }

                if msg.get("reasoning_content").is_none_or(Value::is_null) {
                    if let Some(content_str) = msg.get("content").and_then(Value::as_str) {
                        if let Some((reasoning, rest)) = extract_inline_think_complete(content_str)
                        {
                            msg.insert("reasoning_content".to_string(), Value::String(reasoning));
                            msg.insert("content".to_string(), Value::String(rest));
                        }
                    }
                }

                if let Some(Value::Array(tool_calls)) = msg.get_mut("tool_calls") {
                    let expanded = expand_multi_tool_use_parallel(tool_calls);
                    *tool_calls = expanded;
                    has_tool_calls = !tool_calls.is_empty();
                    for tc in tool_calls.iter() {
                        if let Some(func) = tc.get("function") {
                            if let Some(name) = func.get("name").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(name.chars().count());
                            }
                            if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(args.chars().count());
                            }
                        }
                    }
                }

                if let Some(content) = msg.get("content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(content.chars().count());
                }
                if let Some(rc) = msg.get("reasoning_content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(rc.chars().count());
                }
            }

            let raw_finish = choice_obj
                .get("finish_reason")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut normalized = match raw_finish.as_deref() {
                Some(raw) => match normalize_finish_reason(raw) {
                    FinishReasonOutcome::Normalized(r) => r,
                    FinishReasonOutcome::Abort => "stop",
                },
                None => "stop",
            };
            if has_tool_calls && (normalized == "stop" || raw_finish.is_none()) {
                normalized = "tool_calls";
            }
            if raw_finish.is_some() || has_tool_calls {
                choice_obj.insert(
                    "finish_reason".to_string(),
                    Value::String(normalized.to_string()),
                );
            }
        }
    }

    let usage = if let Some(u) = value.get("usage").and_then(parse_usage_value) {
        u
    } else {
        UsageIr {
            prompt_tokens: estimate_tokens_from_chars(prompt_chars),
            completion_tokens: estimate_tokens_from_chars(completion_chars),
            cached_tokens: 0,
            reasoning_tokens: 0,
            estimated: true,
        }
    };

    (value, usage)
}

/// Parses an authoritative OpenAI-compatible `usage` JSON object.
pub(crate) fn parse_usage_value(val: &Value) -> Option<UsageIr> {
    let obj = val.as_object()?;
    let prompt_tokens = obj.get("prompt_tokens").and_then(Value::as_u64)?;
    let completion_tokens = obj
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = obj
        .get("prompt_tokens_details")
        .and_then(Value::as_object)
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = obj
        .get("completion_tokens_details")
        .and_then(Value::as_object)
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    Some(UsageIr {
        prompt_tokens,
        completion_tokens,
        cached_tokens,
        reasoning_tokens,
        estimated: false,
    })
}

fn expand_multi_tool_use_parallel(tool_calls: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(tool_calls.len());
    for tc in tool_calls {
        let is_parallel = tc
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            == Some("multi_tool_use.parallel");
        if !is_parallel {
            out.push(tc.clone());
            continue;
        }
        let base_id = tc
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("call_parallel");
        let args_str = tc
            .get("function")
            .and_then(|f| f.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("{}");
        let Ok(parsed) = serde_json::from_str::<Value>(args_str) else {
            out.push(tc.clone());
            continue;
        };
        let Some(tool_uses) = parsed.get("tool_uses").and_then(Value::as_array) else {
            out.push(tc.clone());
            continue;
        };
        for (idx, item) in tool_uses.iter().enumerate() {
            let recipient = item
                .get("recipient_name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let clean_name = recipient.strip_prefix("functions.").unwrap_or(recipient);
            let params = item.get("parameters").cloned().unwrap_or_else(|| json!({}));
            let serialized_args =
                serde_json::to_string(&params).unwrap_or_else(|_| "{}".to_string());
            out.push(json!({
                "id": format!("{base_id}_{idx}"),
                "type": "function",
                "function": {
                    "name": clean_name,
                    "arguments": serialized_args,
                }
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nim_normalization_maps_fields_and_validates_logprobs() {
        let mut bad = Map::new();
        bad.insert("model".into(), json!("m"));
        bad.insert(
            "messages".into(),
            json!([{ "role": "user", "content": "hi" }]),
        );
        bad.insert("logprobs".into(), json!(5));
        assert!(validate_inbound_chat_request(&bad).is_err());

        let mut bad_top = Map::new();
        bad_top.insert("model".into(), json!("m"));
        bad_top.insert(
            "messages".into(),
            json!([{ "role": "user", "content": "hi" }]),
        );
        bad_top.insert("top_logprobs".into(), json!(3));
        assert!(validate_inbound_chat_request(&bad_top).is_err());

        let mut req = Map::new();
        req.insert("model".into(), json!("flagship-default"));
        req.insert(
            "messages".into(),
            json!([
                { "role": "developer", "content": "rules", "name": "sys" },
                { "role": "assistant", "reasoning_content": "hmm" }
            ]),
        );
        req.insert("max_completion_tokens".into(), json!(512));
        req.insert("max_retries".into(), json!(2));
        req.insert("tool_choice".into(), json!("auto"));
        req.insert("stream".into(), json!(true));
        req.insert("logprobs".into(), json!(true));
        req.insert("top_logprobs".into(), json!(2));

        let model = gw_core::ModelPricingCatalog::from_json_str(
            r#"{"example":{"supports_logprobs":false}}"#,
        )
        .expect("catalog")
        .resolve("example", None, &BTreeMap::new(), &BTreeMap::new());
        let normalized = normalize_upstream_payload(
            &req,
            "nvidia_nim",
            "deepseek-ai/deepseek-v3.2",
            true,
            StreamOptionsMode::Auto,
            &model,
        );
        assert_eq!(normalized.dropped_params, ["logprobs", "top_logprobs"]);
        assert!(normalized.can_strip_retry_stream_options);
        let p = &normalized.payload;
        assert_eq!(p["model"], "deepseek-ai/deepseek-v3.2");
        assert_eq!(p["max_tokens"], 512);
        assert!(!p.contains_key("max_completion_tokens"));
        assert!(!p.contains_key("max_retries"));
        assert!(!p.contains_key("tool_choice"));
        assert!(!p.contains_key("logprobs"));
        assert!(!p.contains_key("top_logprobs"));
        assert_eq!(p["messages"][0]["role"], "system");
        assert_eq!(p["messages"][0]["name"], "sys");
        assert_eq!(p["messages"][1]["content"], "");
        assert_eq!(p["stream_options"]["include_usage"], true);
    }

    #[test]
    fn non_streaming_expands_parallel_tools_and_estimates_usage() {
        let raw = json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "<think>plan</think>done",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "multi_tool_use.parallel",
                            "arguments": "{\"tool_uses\":[{\"recipient_name\":\"functions.read_file\",\"parameters\":{\"path\":\"a.rs\"}}]}"
                        }
                    }]
                },
                "finish_reason": "stop"
            }]
        });

        let (norm, usage) = normalize_non_streaming_response(raw, 40);
        assert_eq!(norm["choices"][0]["message"]["reasoning_content"], "plan");
        assert_eq!(norm["choices"][0]["message"]["content"], "done");
        assert_eq!(
            norm["choices"][0]["message"]["tool_calls"][0]["id"],
            "call_1_0"
        );
        assert_eq!(
            norm["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "read_file"
        );
        assert_eq!(norm["choices"][0]["finish_reason"], "tool_calls");
        assert!(usage.estimated);
        assert_eq!(usage.prompt_tokens, 10);
        assert!(usage.completion_tokens >= 1);
    }
}
