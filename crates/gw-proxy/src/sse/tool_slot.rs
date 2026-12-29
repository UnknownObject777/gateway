use gw_compiler::{CompletedVirtualSlot, ToolLoweringError, VirtualToolKind};
use gw_core::{StreamChunkIr, ToolCallDeltaIr};
use gw_enterprise::{PseudonymSession, StreamingPseudonymRestorer};
use gw_vault::{SecretRedactor, StreamingRedactor};
use serde_json::{json, Map, Value};

use super::choice_delta::{append_bounded_preview, run_outbound_hooks};
use super::normalizer::SseProxyContext;
use crate::completions::emit_tool_lowering_failed;

pub(super) struct ToolSlotState {
    pub(super) id: Option<String>,
    pub(super) first_name: Option<String>,
    pub(super) saw_distinct_name: bool,
    pub(super) virtual_kind: Option<VirtualToolKind>,
    args_scrubber: StreamingRedactor,
    args_restorer: StreamingPseudonymRestorer,
}

impl ToolSlotState {
    pub(super) fn new(redactor: &SecretRedactor, session: &PseudonymSession) -> Self {
        Self {
            id: None,
            first_name: None,
            saw_distinct_name: false,
            virtual_kind: None,
            args_scrubber: redactor.new_stream_scrubber(),
            // JSON-string-escaped mode (`true`) preserves valid JSON inside `function.arguments`!
            args_restorer: session.new_stream_restorer(true),
        }
    }

    pub(super) fn push_and_restore_args(
        &mut self,
        raw_args: &str,
        redactions_count: &mut u64,
    ) -> String {
        let before = self.args_scrubber.redactions_count();
        let scrubbed = self.args_scrubber.push_str(raw_args);
        *redactions_count =
            redactions_count.saturating_add(self.args_scrubber.redactions_count() - before);
        self.args_restorer.push_str(&scrubbed)
    }

    pub(super) fn finish_and_reset_buffers(
        &mut self,
        redactor: &SecretRedactor,
        session: &PseudonymSession,
        redactions_count: &mut u64,
    ) -> String {
        let scrubber = std::mem::replace(&mut self.args_scrubber, redactor.new_stream_scrubber());
        let before = scrubber.redactions_count();
        let (scrub_tail, total) = scrubber.finish();
        *redactions_count = redactions_count.saturating_add(total.saturating_sub(before));

        let mut out_text = String::new();
        if !scrub_tail.is_empty() {
            out_text.push_str(&self.args_restorer.push_str(&scrub_tail));
        }
        let prev_restorer =
            std::mem::replace(&mut self.args_restorer, session.new_stream_restorer(true));
        out_text.push_str(&prev_restorer.finish_text());
        out_text
    }
}

pub(super) fn report_lowering_failure(
    ctx: &SseProxyContext,
    tool_name: &str,
    raw_args: &str,
    err: &ToolLoweringError,
) {
    emit_tool_lowering_failed(
        ctx.bot_events.as_ref(),
        &ctx.redactor,
        ctx.workflow_run_id.as_deref(),
        ctx.workflow_scene,
        ctx.project_classification,
        tool_name,
        raw_args,
        &err.to_string(),
    );
}

pub(super) fn build_completed_virtual_delta(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    assistant_preview: &mut String,
    slot: CompletedVirtualSlot,
) -> Map<String, Value> {
    let val = build_completed_virtual_value(
        ctx,
        completion_chars,
        redactions_count,
        assistant_preview,
        slot,
    );
    let mut delta = Map::new();
    delta.insert("tool_calls".to_string(), Value::Array(vec![val]));
    delta
}

pub(super) fn build_completed_virtual_value(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    assistant_preview: &mut String,
    slot: CompletedVirtualSlot,
) -> Value {
    let (scrubbed_args, count) = ctx.redactor.redact_and_count(&slot.lowered.arguments_json);
    *redactions_count = redactions_count.saturating_add(count);
    append_bounded_preview(assistant_preview, &scrubbed_args);

    let target_name = slot.lowered.target_tool_name.to_string();
    *completion_chars = completion_chars
        .saturating_add(target_name.chars().count())
        .saturating_add(scrubbed_args.chars().count());

    let call_id = slot
        .id
        .unwrap_or_else(|| format!("call_lowered_{}", slot.tool_index));
    let call_type = slot.call_type.unwrap_or_else(|| "function".to_string());

    run_outbound_hooks(
        ctx,
        StreamChunkIr::ToolCallDelta(ToolCallDeltaIr {
            choice_index: slot.choice_index,
            tool_index: slot.tool_index,
            id: Some(call_id.clone()),
            call_type: Some(call_type.clone()),
            name: Some(target_name.clone()),
            arguments_fragment: Some(scrubbed_args.clone()),
        }),
    );

    json!({
        "index": slot.tool_index,
        "id": call_id,
        "type": call_type,
        "function": {
            "name": target_name,
            "arguments": scrubbed_args,
        }
    })
}

pub(super) fn apply_passthrough_function_fields(
    func_obj: &mut Map<String, Value>,
    slot: &mut ToolSlotState,
    restored_args: Option<String>,
    completion_chars: &mut usize,
) -> (Option<String>, Option<String>) {
    let mut emitted_name = None;
    let mut emitted_args = None;

    if let Some(raw_name) = func_obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        if raw_name.is_empty() {
            func_obj.remove("name");
        } else if let Some(ref first) = slot.first_name {
            if *first == raw_name && !slot.saw_distinct_name {
                func_obj.remove("name");
            } else {
                slot.saw_distinct_name = true;
                *completion_chars = completion_chars.saturating_add(raw_name.chars().count());
                emitted_name = Some(raw_name);
            }
        } else {
            slot.first_name = Some(raw_name.clone());
            *completion_chars = completion_chars.saturating_add(raw_name.chars().count());
            emitted_name = Some(raw_name);
        }
    }

    if let Some(args) = restored_args {
        if args.is_empty() {
            func_obj.remove("arguments");
        } else {
            *completion_chars = completion_chars.saturating_add(args.chars().count());
            emitted_args = Some(args.clone());
            func_obj.insert("arguments".to_string(), Value::String(args));
        }
    }

    (emitted_name, emitted_args)
}
