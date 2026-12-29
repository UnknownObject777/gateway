use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use gw_compiler::{
    AccumulateAction, CompletedVirtualSlot, TargetShell, ToolLoweringError, VirtualToolAccumulator,
    VirtualToolKind,
};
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
    virtual_acc: VirtualToolAccumulator,
    exposed_virtual_tools: BTreeSet<VirtualToolKind>,
}

impl ToolCallTracker {
    pub(super) fn new(
        target_shell: TargetShell,
        bind_addr: &str,
        exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    ) -> Self {
        Self {
            tool_slots: BTreeMap::new(),
            id_to_index: HashMap::new(),
            next_tool_index: 0,
            last_tool_index: None,
            saw_tool_calls: false,
            virtual_acc: VirtualToolAccumulator::new(target_shell, bind_addr),
            exposed_virtual_tools,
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
        tool_calls: &mut Vec<Value>,
    ) -> Result<Vec<Map<String, Value>>, ToolLoweringError> {
        let mut pre_rotation_deltas = Vec::new();
        let incoming = std::mem::take(tool_calls);
        let mut kept = Vec::with_capacity(incoming.len());

        for mut tc in incoming {
            let Some(tc_obj) = tc.as_object_mut() else {
                kept.push(tc);
                continue;
            };

            let keep = self.normalize_single_tool_call(
                ctx,
                completion_chars,
                redactions_count,
                choice_index,
                tc_obj,
                &mut pre_rotation_deltas,
            )?;
            if keep {
                kept.push(tc);
            }
        }

        *tool_calls = kept;
        Ok(pre_rotation_deltas)
    }

    fn resolve_or_assign_tool_index(
        &mut self,
        tc_obj: &mut Map<String, Value>,
        incoming_id: Option<&str>,
    ) -> usize {
        let resolved_index = if let Some(idx) = tc_obj
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        {
            idx
        } else if let Some(id_str) = incoming_id {
            if let Some(&existing_idx) = self.id_to_index.get(id_str) {
                existing_idx
            } else {
                let assigned = self.next_tool_index;
                self.next_tool_index = assigned + 1;
                self.id_to_index.insert(id_str.to_string(), assigned);
                assigned
            }
        } else {
            self.last_tool_index.unwrap_or(0)
        };

        tc_obj.insert("index".to_string(), json!(resolved_index));
        self.last_tool_index = Some(resolved_index);
        self.next_tool_index = self.next_tool_index.max(resolved_index + 1);
        resolved_index
    }

    #[allow(clippy::too_many_arguments)]
    fn try_accumulate_virtual_tool_call(
        &mut self,
        ctx: &SseProxyContext,
        choice_index: usize,
        resolved_index: usize,
        incoming_id: Option<&str>,
        call_type: Option<&str>,
        raw_name: Option<&str>,
        raw_args_fragment: Option<&str>,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        pre_rotation_deltas: &mut Vec<Map<String, Value>>,
    ) -> Result<bool, ToolLoweringError> {
        let is_exposed_virtual = raw_name
            .and_then(VirtualToolKind::from_tool_name)
            .is_some_and(|k| self.exposed_virtual_tools.contains(&k));
        let slot_already_virtual = self
            .virtual_acc
            .has_buffered_slot(choice_index, resolved_index);

        if slot_already_virtual && raw_name.is_some() && !is_exposed_virtual {
            if let Some(completed) = self.virtual_acc.finish_slot(choice_index, resolved_index)? {
                pre_rotation_deltas.push(build_completed_virtual_delta(
                    ctx,
                    completion_chars,
                    redactions_count,
                    completed,
                ));
            }
            return Ok(true);
        }

        if is_exposed_virtual || slot_already_virtual {
            if let Some(new_id) = incoming_id {
                self.id_to_index.insert(new_id.to_string(), resolved_index);
            }
            match self.virtual_acc.push_delta(
                choice_index,
                resolved_index,
                incoming_id,
                call_type,
                raw_name,
                raw_args_fragment,
            )? {
                AccumulateAction::Buffered => return Ok(false),
                AccumulateAction::FlushedVirtual(completed) => {
                    pre_rotation_deltas.push(build_completed_virtual_delta(
                        ctx,
                        completion_chars,
                        redactions_count,
                        completed,
                    ));
                    return Ok(false);
                }
                AccumulateAction::FlushedThenPassthrough(completed) => {
                    pre_rotation_deltas.push(build_completed_virtual_delta(
                        ctx,
                        completion_chars,
                        redactions_count,
                        completed,
                    ));
                }
                AccumulateAction::Passthrough => {}
            }
        }
        Ok(true)
    }

    fn normalize_single_tool_call(
        &mut self,
        ctx: &SseProxyContext,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        choice_index: usize,
        tc_obj: &mut Map<String, Value>,
        pre_rotation_deltas: &mut Vec<Map<String, Value>>,
    ) -> Result<bool, ToolLoweringError> {
        let redactor = Arc::clone(&ctx.redactor);
        self.saw_tool_calls = true;

        let incoming_id = tc_obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let resolved_index = self.resolve_or_assign_tool_index(tc_obj, incoming_id.as_deref());

        let call_type = tc_obj
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string);
        let raw_name = tc_obj
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_args_fragment = tc_obj
            .get("function")
            .and_then(|f| f.get("arguments"))
            .and_then(Value::as_str)
            .map(str::to_string);

        if !self.try_accumulate_virtual_tool_call(
            ctx,
            choice_index,
            resolved_index,
            incoming_id.as_deref(),
            call_type.as_deref(),
            raw_name.as_deref(),
            raw_args_fragment.as_deref(),
            completion_chars,
            redactions_count,
            pre_rotation_deltas,
        )? {
            return Ok(false);
        }

        let slot = self
            .tool_slots
            .entry(resolved_index)
            .or_insert_with(|| ToolSlotState::new(&redactor));

        if let Some(ref new_id) = incoming_id {
            rotate_tool_slot_if_changed(
                slot,
                &redactor,
                ctx,
                choice_index,
                resolved_index,
                new_id,
                completion_chars,
                redactions_count,
                pre_rotation_deltas,
            );
            self.id_to_index.insert(new_id.clone(), resolved_index);
        }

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

        Ok(true)
    }

    pub(super) fn flush_tails(
        &mut self,
        ctx: &SseProxyContext,
        redactions_count: &mut u64,
        completion_chars: &mut usize,
        allow_virtual_flush: bool,
    ) -> Result<Vec<Value>, ToolLoweringError> {
        let mut flushed_tools = Vec::new();
        if allow_virtual_flush {
            let completed_virtual = self.virtual_acc.finish_all()?;
            for slot in completed_virtual {
                flushed_tools.push(build_completed_virtual_value(
                    ctx,
                    completion_chars,
                    redactions_count,
                    slot,
                ));
            }
        } else {
            let keys: Vec<usize> = self.tool_slots.keys().copied().collect();
            for tool_idx in keys {
                self.virtual_acc.clear_slot(0, tool_idx);
            }
        }

        for (&tool_idx, slot) in &mut self.tool_slots {
            let scrubber =
                std::mem::replace(&mut slot.args_scrubber, ctx.redactor.new_stream_scrubber());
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
        Ok(flushed_tools)
    }
}

#[allow(clippy::too_many_arguments)]
fn rotate_tool_slot_if_changed(
    slot: &mut ToolSlotState,
    redactor: &Arc<gw_vault::SecretRedactor>,
    ctx: &SseProxyContext,
    choice_index: usize,
    resolved_index: usize,
    new_id: &str,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    pre_rotation_deltas: &mut Vec<Map<String, Value>>,
) {
    if let Some(ref prev_id) = slot.id {
        if prev_id != new_id {
            let before = slot.args_scrubber.redactions_count();
            let (tail_args, total) =
                std::mem::replace(&mut slot.args_scrubber, redactor.new_stream_scrubber()).finish();
            *redactions_count = redactions_count.saturating_add(total.saturating_sub(before));
            if !tail_args.is_empty() {
                *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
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
    slot.id = Some(new_id.to_string());
}

fn build_completed_virtual_delta(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    slot: CompletedVirtualSlot,
) -> Map<String, Value> {
    let val = build_completed_virtual_value(ctx, completion_chars, redactions_count, slot);
    let mut delta = Map::new();
    delta.insert("tool_calls".to_string(), Value::Array(vec![val]));
    delta
}

fn build_completed_virtual_value(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    slot: CompletedVirtualSlot,
) -> Value {
    let (scrubbed_args, count) = ctx.redactor.redact_and_count(&slot.lowered.arguments_json);
    *redactions_count = redactions_count.saturating_add(count);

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
