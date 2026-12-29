use std::collections::{BTreeMap, BTreeSet, HashMap};

use gw_compiler::{
    AccumulateAction, TargetShell, ToolLoweringError, VirtualToolAccumulator, VirtualToolKind,
};
use gw_core::{StreamChunkIr, ToolCallDeltaIr};
use serde_json::{json, Map, Value};

use super::choice_delta::run_outbound_hooks;
use super::normalizer::SseProxyContext;
use super::tool_slot::{
    apply_passthrough_function_fields, build_completed_virtual_delta,
    build_completed_virtual_value, report_lowering_failure, ToolSlotState,
};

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
        assistant_preview: &mut String,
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
                assistant_preview,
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

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn normalize_single_tool_call(
        &mut self,
        ctx: &SseProxyContext,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        assistant_preview: &mut String,
        choice_index: usize,
        tc_obj: &mut Map<String, Value>,
        pre_rotation_deltas: &mut Vec<Map<String, Value>>,
    ) -> Result<bool, ToolLoweringError> {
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

        let incoming_virtual_kind = raw_name
            .as_deref()
            .and_then(VirtualToolKind::from_tool_name)
            .filter(|k| self.exposed_virtual_tools.contains(k));

        self.flush_rotating_slot_if_needed(
            ctx,
            choice_index,
            resolved_index,
            incoming_id.as_deref(),
            raw_name.as_deref(),
            incoming_virtual_kind,
            completion_chars,
            redactions_count,
            assistant_preview,
            pre_rotation_deltas,
        )?;

        let slot = self
            .tool_slots
            .entry(resolved_index)
            .or_insert_with(|| ToolSlotState::new(&ctx.redactor, &ctx.pseudonym_session));

        if let Some(ref new_id) = incoming_id {
            slot.id = Some(new_id.clone());
            self.id_to_index.insert(new_id.clone(), resolved_index);
        }
        if incoming_virtual_kind.is_some() {
            slot.virtual_kind = incoming_virtual_kind;
        }

        let restored_args = raw_args_fragment
            .as_deref()
            .map(|raw| slot.push_and_restore_args(raw, redactions_count));
        let active_virtual_kind = slot.virtual_kind;

        if let Some(vkind) = active_virtual_kind {
            let action = self
                .virtual_acc
                .push_delta(
                    choice_index,
                    resolved_index,
                    incoming_id.as_deref(),
                    call_type.as_deref(),
                    raw_name.as_deref(),
                    restored_args.as_deref(),
                )
                .inspect_err(|err| {
                    report_lowering_failure(
                        ctx,
                        vkind.as_tool_name(),
                        restored_args.as_deref().unwrap_or(""),
                        err,
                    );
                })?;

            match action {
                AccumulateAction::Buffered => return Ok(false),
                AccumulateAction::FlushedVirtual(completed) => {
                    pre_rotation_deltas.push(build_completed_virtual_delta(
                        ctx,
                        completion_chars,
                        redactions_count,
                        assistant_preview,
                        completed,
                    ));
                    return Ok(false);
                }
                AccumulateAction::FlushedThenPassthrough(completed) => {
                    pre_rotation_deltas.push(build_completed_virtual_delta(
                        ctx,
                        completion_chars,
                        redactions_count,
                        assistant_preview,
                        completed,
                    ));
                }
                AccumulateAction::Passthrough => {}
            }
        }

        let slot = self
            .tool_slots
            .entry(resolved_index)
            .or_insert_with(|| ToolSlotState::new(&ctx.redactor, &ctx.pseudonym_session));
        let (emitted_name, emitted_args) = tc_obj
            .get_mut("function")
            .and_then(Value::as_object_mut)
            .map_or((None, None), |func_obj| {
                apply_passthrough_function_fields(func_obj, slot, restored_args, completion_chars)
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

    #[allow(clippy::too_many_arguments)]
    fn flush_rotating_slot_if_needed(
        &mut self,
        ctx: &SseProxyContext,
        choice_index: usize,
        resolved_index: usize,
        incoming_id: Option<&str>,
        raw_name: Option<&str>,
        incoming_virtual_kind: Option<VirtualToolKind>,
        completion_chars: &mut usize,
        redactions_count: &mut u64,
        assistant_preview: &mut String,
        pre_rotation_deltas: &mut Vec<Map<String, Value>>,
    ) -> Result<(), ToolLoweringError> {
        let Some(slot) = self.tool_slots.get_mut(&resolved_index) else {
            return Ok(());
        };
        let id_rotated = matches!(
            (slot.id.as_deref(), incoming_id),
            (Some(prev), Some(new)) if prev != new
        );
        let virtual_kind_rotated = slot.virtual_kind.is_some()
            && raw_name.is_some()
            && incoming_virtual_kind != slot.virtual_kind;
        let native_to_virtual = slot.virtual_kind.is_none()
            && slot.first_name.is_some()
            && incoming_virtual_kind.is_some();

        if !(id_rotated || virtual_kind_rotated || native_to_virtual) {
            return Ok(());
        }

        let prev_id = slot.id.take();
        let prev_virtual = slot.virtual_kind.take();
        slot.first_name = None;
        slot.saw_distinct_name = false;
        let tail_args =
            slot.finish_and_reset_buffers(&ctx.redactor, &ctx.pseudonym_session, redactions_count);

        if let Some(vkind) = prev_virtual {
            if !tail_args.is_empty() {
                self.virtual_acc
                    .push_delta(
                        choice_index,
                        resolved_index,
                        None,
                        None,
                        None,
                        Some(&tail_args),
                    )
                    .inspect_err(|err| {
                        report_lowering_failure(ctx, vkind.as_tool_name(), &tail_args, err);
                    })?;
            }
            if let Some(completed) = self
                .virtual_acc
                .finish_slot(choice_index, resolved_index)
                .inspect_err(|err| {
                    report_lowering_failure(ctx, vkind.as_tool_name(), &tail_args, err);
                })?
            {
                pre_rotation_deltas.push(build_completed_virtual_delta(
                    ctx,
                    completion_chars,
                    redactions_count,
                    assistant_preview,
                    completed,
                ));
            }
        } else if !tail_args.is_empty() {
            *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
            let mut flush_delta = Map::new();
            flush_delta.insert(
                "tool_calls".to_string(),
                json!([{
                    "index": resolved_index,
                    "id": prev_id,
                    "function": { "arguments": tail_args }
                }]),
            );
            pre_rotation_deltas.push(flush_delta);
        }
        Ok(())
    }

    pub(super) fn flush_tails(
        &mut self,
        choice_index: usize,
        ctx: &SseProxyContext,
        redactions_count: &mut u64,
        completion_chars: &mut usize,
        assistant_preview: &mut String,
        allow_virtual_flush: bool,
    ) -> Result<Vec<Value>, ToolLoweringError> {
        let mut native_tails: Vec<(usize, String)> = Vec::new();
        let mut last_virtual_name = "virtual_tool";

        for (&tool_idx, slot) in &mut self.tool_slots {
            let tail_args = slot.finish_and_reset_buffers(
                &ctx.redactor,
                &ctx.pseudonym_session,
                redactions_count,
            );
            if let Some(vkind) = slot.virtual_kind.take() {
                last_virtual_name = vkind.as_tool_name();
                if allow_virtual_flush {
                    if !tail_args.is_empty() {
                        self.virtual_acc
                            .push_delta(choice_index, tool_idx, None, None, None, Some(&tail_args))
                            .inspect_err(|err| {
                                report_lowering_failure(ctx, vkind.as_tool_name(), &tail_args, err);
                            })?;
                    }
                } else {
                    self.virtual_acc.clear_slot(choice_index, tool_idx);
                }
            } else if !tail_args.is_empty() {
                native_tails.push((tool_idx, tail_args));
            }
        }

        let mut flushed_tools = Vec::new();
        if allow_virtual_flush {
            let completed_virtual = self.virtual_acc.finish_all().inspect_err(|err| {
                report_lowering_failure(ctx, last_virtual_name, "", err);
            })?;
            for completed in completed_virtual {
                flushed_tools.push(build_completed_virtual_value(
                    ctx,
                    completion_chars,
                    redactions_count,
                    assistant_preview,
                    completed,
                ));
            }
        }

        for (tool_idx, tail_args) in native_tails {
            *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
            flushed_tools.push(json!({
                "index": tool_idx,
                "function": { "arguments": tail_args }
            }));
        }
        Ok(flushed_tools)
    }
}
