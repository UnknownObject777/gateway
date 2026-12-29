use gw_compiler::ToolLoweringError;
use gw_core::{MiddlewareContext, StreamChunkIr};
use gw_enterprise::StreamingPseudonymRestorer;
use gw_vault::StreamingRedactor;
use serde_json::{json, Map, Value};

use super::normalizer::SseProxyContext;
use super::think::ThinkState;
use super::tool_calls::ToolCallTracker;

const MAX_STREAM_PREVIEW_BYTES: usize = 1024;

pub(super) struct ChoiceStreamState {
    pub(super) think_state: ThinkState,
    pub(super) saw_explicit_reasoning: bool,
    pub(super) content_scrubber: StreamingRedactor,
    pub(super) content_restorer: StreamingPseudonymRestorer,
    pub(super) reasoning_scrubber: StreamingRedactor,
    pub(super) reasoning_restorer: StreamingPseudonymRestorer,
    pub(super) tool_calls: ToolCallTracker,
    pub(super) saw_finish: bool,
}

impl ChoiceStreamState {
    pub(super) fn new(ctx: &SseProxyContext) -> Self {
        Self {
            think_state: ThinkState::default(),
            saw_explicit_reasoning: false,
            content_scrubber: ctx.redactor.new_stream_scrubber(),
            content_restorer: ctx.pseudonym_session.new_stream_restorer(false),
            reasoning_scrubber: ctx.redactor.new_stream_scrubber(),
            reasoning_restorer: ctx.pseudonym_session.new_stream_restorer(false),
            tool_calls: ToolCallTracker::new(
                ctx.target_shell,
                &ctx.bind_addr,
                ctx.exposed_virtual_tools.clone(),
            ),
            saw_finish: false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn normalize_choice_delta(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    assistant_preview: &mut String,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    delta: &mut Map<String, Value>,
) -> Result<Vec<Map<String, Value>>, ToolLoweringError> {
    let explicit_rc = delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(str::to_string);
    let alt_reasoning = delta
        .remove("reasoning")
        .and_then(|v| v.as_str().map(str::to_string));

    let mut incoming_reasoning = String::new();
    if let Some(rc) = explicit_rc {
        if !rc.is_empty() {
            state.saw_explicit_reasoning = true;
            incoming_reasoning.push_str(&rc);
        }
    } else if let Some(r) = alt_reasoning {
        if !r.is_empty() {
            state.saw_explicit_reasoning = true;
            incoming_reasoning.push_str(&r);
        }
    }

    let mut incoming_content = String::new();
    if let Some(raw_content) = delta.get("content").and_then(Value::as_str) {
        if state.saw_explicit_reasoning {
            incoming_content.push_str(raw_content);
        } else {
            let (think_r, body_c) = state.think_state.push(raw_content);
            if !think_r.is_empty() {
                incoming_reasoning.push_str(&think_r);
            }
            if !body_c.is_empty() {
                incoming_content.push_str(&body_c);
            }
        }
    }

    // Step 1 & 2 on reasoning_content: StreamingRedactor -> StreamingPseudonymRestorer
    if !incoming_reasoning.is_empty() {
        let before_count = state.reasoning_scrubber.redactions_count();
        let scrubbed_r = state.reasoning_scrubber.push_str(&incoming_reasoning);
        *redactions_count = redactions_count
            .saturating_add(state.reasoning_scrubber.redactions_count() - before_count);
        let restored_r = state.reasoning_restorer.push_str(&scrubbed_r);
        if restored_r.is_empty() {
            delta.remove("reasoning_content");
        } else {
            *completion_chars = completion_chars.saturating_add(restored_r.chars().count());
            run_outbound_hooks(
                ctx,
                StreamChunkIr::ReasoningDelta {
                    choice_index,
                    content: restored_r.clone(),
                },
            );
            delta.insert("reasoning_content".to_string(), Value::String(restored_r));
        }
    } else if delta.get("reasoning_content").is_some_and(Value::is_null) {
        delta.remove("reasoning_content");
    }

    // Step 1 & 2 on content: StreamingRedactor -> StreamingPseudonymRestorer
    if delta.contains_key("content") || !incoming_content.is_empty() {
        if incoming_content.is_empty() {
            if delta.get("content").is_some_and(Value::is_string) {
                delta.remove("content");
            }
        } else {
            let before_count = state.content_scrubber.redactions_count();
            let scrubbed_c = state.content_scrubber.push_str(&incoming_content);
            *redactions_count = redactions_count
                .saturating_add(state.content_scrubber.redactions_count() - before_count);
            let restored_c = state.content_restorer.push_str(&scrubbed_c);
            if restored_c.is_empty() {
                delta.remove("content");
            } else {
                append_bounded_preview(assistant_preview, &restored_c);
                *completion_chars = completion_chars.saturating_add(restored_c.chars().count());
                run_outbound_hooks(
                    ctx,
                    StreamChunkIr::TextDelta {
                        choice_index,
                        content: restored_c.clone(),
                    },
                );
                delta.insert("content".to_string(), Value::String(restored_c));
            }
        }
    }

    // Step 1 -> 2 -> 3 -> 4 on tool_calls
    if let Some(Value::Array(tool_calls)) = delta.get_mut("tool_calls") {
        let pre_rotation = state.tool_calls.normalize_delta_tool_calls(
            ctx,
            completion_chars,
            redactions_count,
            assistant_preview,
            choice_index,
            tool_calls,
        )?;
        if tool_calls.is_empty() {
            delta.remove("tool_calls");
        }
        return Ok(pre_rotation);
    }
    Ok(Vec::new())
}

pub(super) fn flush_choice_buffers(
    ctx: &SseProxyContext,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    redactions_count: &mut u64,
    completion_chars: &mut usize,
    assistant_preview: &mut String,
    allow_virtual_flush: bool,
) -> Result<Option<Map<String, Value>>, ToolLoweringError> {
    let mut delta = Map::new();
    let (think_r, think_c) = state.think_state.flush();

    let mut flushed_r = String::new();
    if !think_r.is_empty() {
        let before = state.reasoning_scrubber.redactions_count();
        let scrubbed = state.reasoning_scrubber.push_str(&think_r);
        *redactions_count =
            redactions_count.saturating_add(state.reasoning_scrubber.redactions_count() - before);
        flushed_r.push_str(&state.reasoning_restorer.push_str(&scrubbed));
    }
    let reasoning_scrubber = std::mem::replace(
        &mut state.reasoning_scrubber,
        ctx.redactor.new_stream_scrubber(),
    );
    let before_r = reasoning_scrubber.redactions_count();
    let (scrub_tail_r, total_r) = reasoning_scrubber.finish();
    *redactions_count = redactions_count.saturating_add(total_r.saturating_sub(before_r));
    if !scrub_tail_r.is_empty() {
        flushed_r.push_str(&state.reasoning_restorer.push_str(&scrub_tail_r));
    }
    let reasoning_restorer = std::mem::replace(
        &mut state.reasoning_restorer,
        ctx.pseudonym_session.new_stream_restorer(false),
    );
    flushed_r.push_str(&reasoning_restorer.finish_text());
    if !flushed_r.is_empty() {
        *completion_chars = completion_chars.saturating_add(flushed_r.chars().count());
        delta.insert("reasoning_content".to_string(), Value::String(flushed_r));
    }

    let mut flushed_c = String::new();
    if !think_c.is_empty() {
        let before = state.content_scrubber.redactions_count();
        let scrubbed = state.content_scrubber.push_str(&think_c);
        *redactions_count =
            redactions_count.saturating_add(state.content_scrubber.redactions_count() - before);
        flushed_c.push_str(&state.content_restorer.push_str(&scrubbed));
    }
    let content_scrubber = std::mem::replace(
        &mut state.content_scrubber,
        ctx.redactor.new_stream_scrubber(),
    );
    let before_c = content_scrubber.redactions_count();
    let (scrub_tail_c, total_c) = content_scrubber.finish();
    *redactions_count = redactions_count.saturating_add(total_c.saturating_sub(before_c));
    if !scrub_tail_c.is_empty() {
        flushed_c.push_str(&state.content_restorer.push_str(&scrub_tail_c));
    }
    let content_restorer = std::mem::replace(
        &mut state.content_restorer,
        ctx.pseudonym_session.new_stream_restorer(false),
    );
    flushed_c.push_str(&content_restorer.finish_text());
    if !flushed_c.is_empty() {
        append_bounded_preview(assistant_preview, &flushed_c);
        *completion_chars = completion_chars.saturating_add(flushed_c.chars().count());
        delta.insert("content".to_string(), Value::String(flushed_c));
    }

    let flushed_tools = state.tool_calls.flush_tails(
        choice_index,
        ctx,
        redactions_count,
        completion_chars,
        assistant_preview,
        allow_virtual_flush,
    )?;
    if !flushed_tools.is_empty() {
        delta.insert("tool_calls".to_string(), Value::Array(flushed_tools));
    }

    if delta.is_empty() {
        Ok(None)
    } else {
        Ok(Some(delta))
    }
}

pub(super) fn append_bounded_preview(dst: &mut String, piece: &str) {
    if dst.len() >= MAX_STREAM_PREVIEW_BYTES || piece.is_empty() {
        return;
    }
    let remaining = MAX_STREAM_PREVIEW_BYTES - dst.len();
    for ch in piece.chars() {
        if dst.len() + ch.len_utf8() > MAX_STREAM_PREVIEW_BYTES || ch.len_utf8() > remaining {
            break;
        }
        dst.push(ch);
    }
}

pub(super) fn is_empty_withheld_frame(frame: &Value) -> bool {
    if frame.get("usage").is_some_and(|v| !v.is_null()) {
        return false;
    }
    let Some(choices) = frame.get("choices").and_then(Value::as_array) else {
        return false;
    };
    !choices.is_empty()
        && choices.iter().all(|c| {
            let empty_delta = c
                .get("delta")
                .and_then(Value::as_object)
                .is_some_and(Map::is_empty);
            let no_finish = c.get("finish_reason").is_none_or(Value::is_null);
            empty_delta && no_finish
        })
}

pub(super) fn run_outbound_hooks(ctx: &SseProxyContext, mut chunk: StreamChunkIr) {
    if ctx.outbound_hooks.is_empty() {
        return;
    }
    let hook_ctx = MiddlewareContext {
        workflow_run_id: ctx.workflow_run_id.clone(),
        workflow_scene: ctx.workflow_scene,
        project_classification: ctx.project_classification,
        active_tier: ctx.active_tier,
        track_id: Some(ctx.track_id.clone()),
    };
    for hook in &ctx.outbound_hooks {
        let _ = hook.on_chunk(&hook_ctx, &mut chunk);
    }
}

pub(super) fn build_flush_chunk(
    last_template: Option<&Map<String, Value>>,
    model_label: &str,
    choice_index: usize,
    delta: Map<String, Value>,
) -> Value {
    let mut root = last_template.cloned().unwrap_or_else(|| {
        let mut m = Map::new();
        m.insert("object".to_string(), json!("chat.completion.chunk"));
        m.insert("model".to_string(), json!(model_label));
        m
    });
    root.insert(
        "choices".to_string(),
        json!([{
            "index": choice_index,
            "delta": Value::Object(delta),
            "finish_reason": Value::Null,
        }]),
    );
    Value::Object(root)
}

pub(super) fn extract_frame_template(frame: &Value) -> Option<Map<String, Value>> {
    let obj = frame.as_object()?;
    let mut template = Map::new();
    for key in ["id", "object", "created", "model", "system_fingerprint"] {
        if let Some(v) = obj.get(key) {
            template.insert(key.to_string(), v.clone());
        }
    }
    if template.is_empty() {
        None
    } else {
        Some(template)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_choice_finish_reason(
    ctx: &SseProxyContext,
    last_template: Option<&Map<String, Value>>,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    choice_obj: &mut Map<String, Value>,
    raw_fr: &str,
    redactions_count: &mut u64,
    completion_chars: &mut usize,
    assistant_preview: &mut String,
    pre_finish_chunks: &mut Vec<Value>,
) -> Option<(&'static str, String)> {
    if let Some(delta_obj) = choice_obj.get_mut("delta").and_then(Value::as_object_mut) {
        if !delta_obj.is_empty() {
            let extracted = std::mem::take(delta_obj);
            pre_finish_chunks.push(build_flush_chunk(
                last_template,
                &ctx.model_label,
                choice_index,
                extracted,
            ));
        }
    }

    match crate::nim::normalize_finish_reason(raw_fr) {
        crate::nim::FinishReasonOutcome::Abort => Some((
            "upstream_stream_abort",
            format!("upstream stream aborted with finish_reason={raw_fr}"),
        )),
        crate::nim::FinishReasonOutcome::Normalized(mut norm_fr) => {
            if state.tool_calls.saw_tool_calls() && norm_fr == "stop" {
                norm_fr = "tool_calls";
            }
            match flush_choice_buffers(
                ctx,
                choice_index,
                state,
                redactions_count,
                completion_chars,
                assistant_preview,
                true,
            ) {
                Ok(Some(flush_delta)) => {
                    pre_finish_chunks.push(build_flush_chunk(
                        last_template,
                        &ctx.model_label,
                        choice_index,
                        flush_delta,
                    ));
                }
                Ok(None) => {}
                Err(err) => {
                    return Some(("tool_lowering_validation_failed", err.to_string()));
                }
            }
            state.saw_finish = true;
            choice_obj.insert(
                "finish_reason".to_string(),
                Value::String(norm_fr.to_string()),
            );
            None
        }
    }
}
