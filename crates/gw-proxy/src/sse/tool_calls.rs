use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gw_core::{StreamChunkIr, ToolCallDeltaIr};
use gw_vault::{SecretRedactor, StreamingRedactor};
use serde_json::{json, Map, Value};

use super::normalizer::{run_outbound_hooks, SseProxyContext};

struct ToolSlotState {
    id: Option<String>,
    first_name: Option<String>,
    saw_distinct_name: bool,
    args_scrubber: StreamingRedactor,
}

impl ToolSlotState {
    fn new(redactor: &SecretRedactor) -> Self {
        Self {
            id: None,
            first_name: None,
            saw_distinct_name: false,
            args_scrubber: redactor.new_stream_scrubber(),
        }
    }
}

pub(super) struct ToolCallTracker {
    tool_slots: BTreeMap<usize, ToolSlotState>,
    id_to_index: HashMap<String, usize>,
    next_tool_index: usize,
    last_tool_index: Option<usize>,
    saw_tool_calls: bool,
}

impl ToolCallTracker {
    pub(super) fn new() -> Self {
        Self {
            tool_slots: BTreeMap::new(),
            id_to_index: HashMap::new(),
            next_tool_index: 0,
            last_tool_index: None,
            saw_tool_calls: false,
        }
    }

    pub(super) fn saw_tool_calls(&self) -> bool {
        self.saw_tool_calls
    }

    pub(super) fn normalize_delta_tool_calls(
        &mut self,
        ctx: &SseProxyContext,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        choice_index: usize,
        tool_calls: &mut [Value],
    ) -> Vec<Map<String, Value>> {
        let mut pre_rotation_deltas = Vec::new();
        for tc in tool_calls.iter_mut() {
            if let Some(tc_obj) = tc.as_object_mut() {
                self.normalize_single_tool_call(
                    ctx,
                    completion_chars,
                    redactions_count,
                    choice_index,
                    tc_obj,
                    &mut pre_rotation_deltas,
                );
            }
        }
        pre_rotation_deltas
    }

    fn normalize_single_tool_call(
        &mut self,
        ctx: &SseProxyContext,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        choice_index: usize,
        tc_obj: &mut Map<String, Value>,
        pre_rotation_deltas: &mut Vec<Map<String, Value>>,
    ) {
        let redactor = Arc::clone(&ctx.redactor);
        self.saw_tool_calls = true;

        let incoming_id = tc_obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let resolved_index = if let Some(idx) = tc_obj
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        {
            idx
        } else if let Some(ref id_str) = incoming_id {
            if let Some(&existing_idx) = self.id_to_index.get(id_str) {
                existing_idx
            } else {
                let assigned = self.next_tool_index;
                self.next_tool_index = assigned + 1;
                self.id_to_index.insert(id_str.clone(), assigned);
                assigned
            }
        } else {
            self.last_tool_index.unwrap_or(0)
        };

        tc_obj.insert("index".to_string(), json!(resolved_index));
        self.last_tool_index = Some(resolved_index);
        self.next_tool_index = self.next_tool_index.max(resolved_index + 1);

        let slot = self
            .tool_slots
            .entry(resolved_index)
            .or_insert_with(|| ToolSlotState::new(&redactor));

        if let Some(ref new_id) = incoming_id {
            if let Some(ref prev_id) = slot.id {
                if prev_id != new_id {
                    let before = slot.args_scrubber.redactions_count();
                    let (tail_args, total) =
                        std::mem::replace(&mut slot.args_scrubber, redactor.new_stream_scrubber())
                            .finish();
                    *redactions_count =
                        redactions_count.saturating_add(total.saturating_sub(before));
                    if !tail_args.is_empty() {
                        *completion_chars =
                            completion_chars.saturating_add(tail_args.chars().count());
                        run_outbound_hooks(
                            ctx,
                            StreamChunkIr::ToolCallDelta(ToolCallDeltaIr {
                                choice_index,
                                tool_index: resolved_index,
                                id: Some(prev_id.clone()),
                                call_type: None,
                                name: None,
                                arguments_fragment: Some(tail_args.clone()),
                            }),
                        );
                        let mut flush_delta = Map::new();
                        flush_delta.insert(
                            "tool_calls".to_string(),
                            json!([{
                                "index": resolved_index,
                                "id": prev_id,
                                "function": {
                                    "arguments": tail_args,
                                }
                            }]),
                        );
                        pre_rotation_deltas.push(flush_delta);
                    }
                    slot.first_name = None;
                    slot.saw_distinct_name = false;
                }
            }
            slot.id = Some(new_id.clone());
            self.id_to_index.insert(new_id.clone(), resolved_index);
        }

        let call_type = tc_obj
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string);
        let (emitted_name, emitted_args) = tc_obj
            .get_mut("function")
            .and_then(Value::as_object_mut)
            .map_or((None, None), |func_obj| {
                normalize_tool_function_fields(func_obj, slot, completion_chars, redactions_count)
            });

        run_outbound_hooks(
            ctx,
            StreamChunkIr::ToolCallDelta(ToolCallDeltaIr {
                choice_index,
                tool_index: resolved_index,
                id: incoming_id,
                call_type,
                name: emitted_name,
                arguments_fragment: emitted_args,
            }),
        );
    }

    pub(super) fn flush_tails(
        &mut self,
        redactor: &SecretRedactor,
        redactions_count: &mut u64,
        completion_chars: &mut usize,
    ) -> Vec<Value> {
        let mut flushed_tools = Vec::new();
        for (&tool_idx, slot) in &mut self.tool_slots {
            let scrubber =
                std::mem::replace(&mut slot.args_scrubber, redactor.new_stream_scrubber());
            let before_t = scrubber.redactions_count();
            let (tail_args, total_t) = scrubber.finish();
            *redactions_count = redactions_count.saturating_add(total_t.saturating_sub(before_t));
            if !tail_args.is_empty() {
                *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
                flushed_tools.push(json!({
                    "index": tool_idx,
                    "function": {
                        "arguments": tail_args,
                    }
                }));
            }
        }
        flushed_tools
    }
}

fn normalize_tool_function_fields(
    func_obj: &mut Map<String, Value>,
    slot: &mut ToolSlotState,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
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

    if let Some(raw_args) = func_obj
        .get("arguments")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        let before_count = slot.args_scrubber.redactions_count();
        let scrubbed_args = slot.args_scrubber.push_str(&raw_args);
        *redactions_count =
            redactions_count.saturating_add(slot.args_scrubber.redactions_count() - before_count);
        if scrubbed_args.is_empty() {
            func_obj.remove("arguments");
        } else {
            *completion_chars = completion_chars.saturating_add(scrubbed_args.chars().count());
            emitted_args = Some(scrubbed_args.clone());
            func_obj.insert("arguments".to_string(), Value::String(scrubbed_args));
        }
    }

    (emitted_name, emitted_args)
}
