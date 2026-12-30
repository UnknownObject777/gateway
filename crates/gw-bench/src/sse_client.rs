use http::StatusCode;
use serde_json::Value;

use crate::error::BenchError;

#[derive(Debug, Default)]
pub(crate) struct ParsedSseOutcome {
    pub(crate) content: String,
    pub(crate) tool_name: String,
    pub(crate) tool_args: String,
    pub(crate) finish_reason: Option<String>,
    pub(crate) saw_tool_calls: bool,
    pub(crate) missing_tool_index: bool,
    pub(crate) repeated_tool_name: bool,
    pub(crate) active_tier_header: String,
}

pub(crate) async fn parse_openai_sse_response(
    resp: reqwest::Response,
) -> Result<ParsedSseOutcome, BenchError> {
    if resp.status() != StatusCode::OK {
        return Err(BenchError::Transport(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }
    let active_tier_header = resp
        .headers()
        .get("x-active-tier")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let raw_text = resp
        .text()
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;

    let mut out = ParsedSseOutcome {
        active_tier_header,
        ..ParsedSseOutcome::default()
    };
    let mut saw_first_name = false;

    for line in raw_text.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload == "[DONE]" || payload.is_empty() {
            continue;
        }
        let frame: Value = serde_json::from_str(payload)
            .map_err(|err| BenchError::Serialization(err.to_string()))?;
        if frame.get("error").is_some_and(|e| !e.is_null()) {
            return Err(BenchError::Transport("SSE error frame".to_string()));
        }
        let Some(choice) = frame
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            continue;
        };
        if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
            out.finish_reason = Some(fr.to_string());
        }
        let Some(delta) = choice.get("delta") else {
            continue;
        };
        if let Some(c) = delta.get("content").and_then(Value::as_str) {
            out.content.push_str(c);
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                out.saw_tool_calls = true;
                if tc.get("index").and_then(Value::as_u64).is_none() {
                    out.missing_tool_index = true;
                }
                if let Some(func) = tc.get("function") {
                    if let Some(n) = func.get("name").and_then(Value::as_str) {
                        if !n.is_empty() {
                            if saw_first_name {
                                out.repeated_tool_name = true;
                            } else {
                                saw_first_name = true;
                                out.tool_name = n.to_string();
                            }
                        }
                    }
                    if let Some(a) = func.get("arguments").and_then(Value::as_str) {
                        out.tool_args.push_str(a);
                    }
                }
            }
        }
    }

    Ok(out)
}

pub(crate) fn is_strict_sse_frame_valid(parsed: &ParsedSseOutcome) -> bool {
    if parsed.content.contains("<think>") || parsed.content.contains("</think>") {
        return false;
    }
    if parsed.saw_tool_calls {
        if parsed.missing_tool_index || parsed.repeated_tool_name {
            return false;
        }
        if parsed.finish_reason.as_deref() != Some("tool_calls") {
            return false;
        }
        if serde_json::from_str::<Value>(&parsed.tool_args).is_err() {
            return false;
        }
    }
    true
}
