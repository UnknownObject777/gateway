use std::collections::BTreeMap;

use crate::error::ToolLoweringError;
use crate::shell::TargetShell;

use super::lowering::lower_virtual_tool_call_json;
use super::{AccumulateAction, CompletedVirtualSlot, VirtualToolKind, MAX_VIRTUAL_TOOL_ARGS_BYTES};

#[derive(Debug, Clone)]
struct BufferedVirtualSlot {
    id: Option<String>,
    call_type: Option<String>,
    kind: VirtualToolKind,
    arguments: String,
}

/// Bounded per-slot accumulator (`64 KiB` cap) for SSE virtual tool calls prior to lowering.
#[derive(Debug, Clone)]
pub struct VirtualToolAccumulator {
    target_shell: TargetShell,
    bind_addr: String,
    slots: BTreeMap<(usize, usize), BufferedVirtualSlot>,
}

impl VirtualToolAccumulator {
    /// Creates a new accumulator targeting `target_shell` and loopback `bind_addr`.
    #[must_use]
    pub fn new(target_shell: TargetShell, bind_addr: impl Into<String>) -> Self {
        Self {
            target_shell,
            bind_addr: bind_addr.into(),
            slots: BTreeMap::new(),
        }
    }

    /// Returns `true` if `name` matches one of the gateway's virtual tools.
    #[must_use]
    pub fn is_virtual_tool_name(name: &str) -> bool {
        VirtualToolKind::from_tool_name(name).is_some()
    }

    /// Returns `true` if `(choice_index, tool_index)` currently holds a buffered virtual tool call.
    #[must_use]
    pub fn has_buffered_slot(&self, choice_index: usize, tool_index: usize) -> bool {
        self.slots.contains_key(&(choice_index, tool_index))
    }

    /// Returns the number of argument bytes currently buffered for `(choice_index, tool_index)`.
    #[must_use]
    pub fn buffered_bytes(&self, choice_index: usize, tool_index: usize) -> usize {
        self.slots
            .get(&(choice_index, tool_index))
            .map_or(0, |slot| slot.arguments.len())
    }

    /// Processes a single SSE tool-call delta, withholding virtual tool calls up to `64 KiB`.
    pub fn push_delta(
        &mut self,
        choice_index: usize,
        tool_index: usize,
        id: Option<&str>,
        call_type: Option<&str>,
        name: Option<&str>,
        arguments_fragment: Option<&str>,
    ) -> Result<AccumulateAction, ToolLoweringError> {
        let key = (choice_index, tool_index);
        let incoming_id = id.map(str::trim).filter(|s| !s.is_empty());
        let incoming_name = name.map(str::trim).filter(|s| !s.is_empty());
        let incoming_virtual = incoming_name.and_then(VirtualToolKind::from_tool_name);

        if let Some(slot) = self.slots.get_mut(&key) {
            let rotated_id = matches!(
                (slot.id.as_deref(), incoming_id),
                (Some(prev_id), Some(new_id)) if prev_id != new_id
            );
            let rotated_to_native = incoming_name.is_some() && incoming_virtual.is_none();
            let rotated_virtual_kind = incoming_virtual.is_some_and(|k| k != slot.kind);

            if rotated_id || rotated_to_native || rotated_virtual_kind {
                if let Some(flushed) = self.finish_slot(choice_index, tool_index)? {
                    if let Some(new_kind) = incoming_virtual {
                        let mut new_slot = BufferedVirtualSlot {
                            id: incoming_id.map(str::to_string),
                            call_type: call_type.map(str::to_string),
                            kind: new_kind,
                            arguments: String::new(),
                        };
                        append_bounded_fragment(&mut new_slot.arguments, arguments_fragment)?;
                        self.slots.insert(key, new_slot);
                        return Ok(AccumulateAction::FlushedVirtual(flushed));
                    }
                    return Ok(AccumulateAction::FlushedThenPassthrough(flushed));
                }
            } else {
                if slot.id.is_none() {
                    if let Some(new_id) = incoming_id {
                        slot.id = Some(new_id.to_string());
                    }
                }
                if slot.call_type.is_none() {
                    if let Some(ct) = call_type {
                        slot.call_type = Some(ct.to_string());
                    }
                }
                if let Err(err) = append_bounded_fragment(&mut slot.arguments, arguments_fragment) {
                    self.slots.remove(&key);
                    return Err(err);
                }
                return Ok(AccumulateAction::Buffered);
            }
        }

        let Some(kind) = incoming_virtual else {
            return Ok(AccumulateAction::Passthrough);
        };

        let mut new_slot = BufferedVirtualSlot {
            id: incoming_id.map(str::to_string),
            call_type: call_type.map(str::to_string),
            kind,
            arguments: String::new(),
        };
        append_bounded_fragment(&mut new_slot.arguments, arguments_fragment)?;
        self.slots.insert(key, new_slot);
        Ok(AccumulateAction::Buffered)
    }

    /// Finalizes, validates, and lowers a single buffered slot.
    pub fn finish_slot(
        &mut self,
        choice_index: usize,
        tool_index: usize,
    ) -> Result<Option<CompletedVirtualSlot>, ToolLoweringError> {
        let Some(slot) = self.slots.remove(&(choice_index, tool_index)) else {
            return Ok(None);
        };
        let lowered = lower_virtual_tool_call_json(
            slot.kind.as_tool_name(),
            &slot.arguments,
            self.target_shell,
            &self.bind_addr,
        )?;
        Ok(Some(CompletedVirtualSlot {
            choice_index,
            tool_index,
            id: slot.id,
            call_type: slot.call_type,
            lowered,
        }))
    }

    /// Finalizes, validates, and lowers all buffered virtual tool slots in deterministic order.
    pub fn finish_all(&mut self) -> Result<Vec<CompletedVirtualSlot>, ToolLoweringError> {
        let keys: Vec<(usize, usize)> = self.slots.keys().copied().collect();
        let mut out = Vec::with_capacity(keys.len());
        for (choice_index, tool_index) in keys {
            if let Some(completed) = self.finish_slot(choice_index, tool_index)? {
                out.push(completed);
            }
        }
        Ok(out)
    }

    /// Drops any buffered state for `(choice_index, tool_index)` without lowering.
    pub fn clear_slot(&mut self, choice_index: usize, tool_index: usize) {
        self.slots.remove(&(choice_index, tool_index));
    }
}

fn append_bounded_fragment(
    buf: &mut String,
    fragment: Option<&str>,
) -> Result<(), ToolLoweringError> {
    let Some(frag) = fragment else {
        return Ok(());
    };
    let actual_bytes = buf.len().saturating_add(frag.len());
    if actual_bytes > MAX_VIRTUAL_TOOL_ARGS_BYTES {
        return Err(ToolLoweringError::ArgumentsTooLarge {
            max_bytes: MAX_VIRTUAL_TOOL_ARGS_BYTES,
            actual_bytes,
        });
    }
    buf.push_str(frag);
    Ok(())
}
