use std::collections::BTreeSet;

use gw_compiler::{lower_virtual_tool_call_json, CompileInput, TargetShell, VirtualToolKind};
use gw_core::{ActiveTier, ChatRequestIr, UsageIr, WorkflowScene};
use gw_enterprise::PseudonymSession;
use gw_vault::SecretRedactor;
use serde_json::{Map, Value};

use super::emit_tool_lowering_failed;
use crate::error::ApiError;
use crate::nim::{count_prompt_chars, estimate_tokens_from_chars};
use crate::ProxyState;

pub(super) struct CompiledAttempt {
    pub body: Map<String, Value>,
    pub prompt_chars: usize,
    pub target_shell: TargetShell,
    pub exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    pub pseudonym_session: PseudonymSession,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_attempt_body(
    state: &ProxyState,
    base_ir: &ChatRequestIr,
    base_body: &Map<String, Value>,
    tier: ActiveTier,
    scene: WorkflowScene,
    target_shell_hint: Option<&str>,
    folded_log_hints: &[String],
    spot_escalation_reminders: &[String],
    memory_reminders: &[String],
) -> Result<CompiledAttempt, ApiError> {
    let mut attempt_ir = base_ir.clone();
    let redact_fn = |input: &str| state.redactor.redact(input);
    let compile_input = CompileInput::new(tier, scene)
        .with_target_shell_hint(target_shell_hint)
        .with_bind_addr(&state.bind_addr)
        .with_skills_dirs(&state.config.skills_dirs)
        .with_folded_log_hints(folded_log_hints)
        .with_spot_escalation_reminders(spot_escalation_reminders)
        .with_memory_reminders(memory_reminders)
        .with_redactor(&redact_fn);

    let compiled = state
        .compiler
        .compile(&mut attempt_ir, &compile_input)
        .map_err(|err| ApiError::bad_request("compiler_rejected", err.to_string()))?;

    // Outbound [C2] Reversible Pseudonymization AFTER static prefix merge:
    // 1. SecretRedactor runs first inside pseudonymize_messages;
    // 2. Leading static_prefix_bytes & tools schema stay 100% untouched.
    let pseudonym_session =
        if state.config.enterprise.enabled && state.config.enterprise.pseudonymization.enabled {
            if let Some(ref pseudonymizer) = state.enterprise.pseudonymizer {
                pseudonymizer.pseudonymize_messages(
                    &mut attempt_ir.messages,
                    compiled.static_prefix_bytes,
                    &state.redactor,
                )
            } else {
                PseudonymSession::default()
            }
        } else {
            PseudonymSession::default()
        };

    let mut attempt_body = base_body.clone();
    apply_ir_updates_back(&mut attempt_body, &attempt_ir);
    let prompt_chars = count_prompt_chars(&attempt_body);
    let exposed_virtual_tools: BTreeSet<VirtualToolKind> =
        compiled.exposed_virtual_tools.into_iter().collect();

    Ok(CompiledAttempt {
        body: attempt_body,
        prompt_chars,
        target_shell: compiled.target_shell,
        exposed_virtual_tools,
        pseudonym_session,
    })
}

/// Executes inbound Steps 1 & 2 (`SecretRedactor` -> `PseudonymSession` restoration) on a
/// normalized non-streaming JSON response before `Tool Lowering` (Step 3).
pub(super) fn scrub_and_restore_non_streaming_value(
    value: &mut Value,
    session: &PseudonymSession,
    redactor: &SecretRedactor,
) -> u64 {
    let mut redactions = 0_u64;
    let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) else {
        return 0;
    };

    for choice in choices {
        let Some(msg) = choice.get_mut("message").and_then(Value::as_object_mut) else {
            continue;
        };

        for field in ["content", "reasoning_content"] {
            if let Some(raw) = msg.get(field).and_then(Value::as_str).map(str::to_string) {
                let (scrubbed, c) = redactor.redact_and_count(&raw);
                redactions = redactions.saturating_add(c);
                let restored = if session.is_empty() {
                    scrubbed
                } else {
                    session.restore_text(&scrubbed).0
                };
                msg.insert(field.to_string(), Value::String(restored));
            }
        }

        if let Some(tool_calls) = msg.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for tc in tool_calls {
                let Some(func_obj) = tc.get_mut("function").and_then(Value::as_object_mut) else {
                    continue;
                };
                if let Some(raw_args) = func_obj
                    .get("arguments")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    let (scrubbed, c) = redactor.redact_and_count(&raw_args);
                    redactions = redactions.saturating_add(c);
                    let restored = if session.is_empty() {
                        scrubbed
                    } else {
                        session.restore_json_string_content(&scrubbed).0
                    };
                    func_obj.insert("arguments".to_string(), Value::String(restored));
                }
            }
        }
    }

    redactions
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_non_streaming_virtual_tool_calls(
    state: &ProxyState,
    value: &mut Value,
    target_shell: TargetShell,
    bind_addr: &str,
    exposed_virtual_tools: &BTreeSet<VirtualToolKind>,
    workflow_run_id: Option<&str>,
    scene: WorkflowScene,
    classification: gw_core::ProjectClassification,
) -> Result<bool, ApiError> {
    if exposed_virtual_tools.is_empty() {
        return Ok(false);
    }
    let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let mut lowered_any = false;
    for choice in choices {
        let Some(choice_obj) = choice.as_object_mut() else {
            continue;
        };
        let mut choice_had_lowered = false;
        if let Some(tool_calls) = choice_obj
            .get_mut("message")
            .and_then(|m| m.get_mut("tool_calls"))
            .and_then(Value::as_array_mut)
        {
            for tc in tool_calls {
                let Some(func_obj) = tc.get_mut("function").and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(name) = func_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                else {
                    continue;
                };
                let Some(kind) = VirtualToolKind::from_tool_name(&name) else {
                    continue;
                };
                if !exposed_virtual_tools.contains(&kind) {
                    continue;
                }
                let args_str = func_obj
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let lowered =
                    lower_virtual_tool_call_json(&name, args_str, target_shell, bind_addr)
                        .map_err(|err| {
                            let err_msg = err.to_string();
                            emit_tool_lowering_failed(
                                state.bots.as_ref().map(|b| &b.event_bus),
                                &state.redactor,
                                workflow_run_id,
                                scene,
                                classification,
                                &name,
                                args_str,
                                &err_msg,
                            );
                            ApiError::bad_gateway(
                                "tool_lowering_validation_failed",
                                format!("virtual tool `{name}` lowering failed: {err_msg}"),
                            )
                        })?;
                func_obj.insert(
                    "name".to_string(),
                    Value::String(lowered.target_tool_name.to_string()),
                );
                func_obj.insert(
                    "arguments".to_string(),
                    Value::String(lowered.arguments_json),
                );
                choice_had_lowered = true;
                lowered_any = true;
            }
        }
        if choice_had_lowered {
            choice_obj.insert(
                "finish_reason".to_string(),
                Value::String("tool_calls".to_string()),
            );
        }
    }
    Ok(lowered_any)
}

pub(super) fn recompute_estimated_usage(value: &Value, prompt_chars: usize) -> UsageIr {
    let mut completion_chars = 0usize;
    if let Some(choices) = value.get("choices").and_then(Value::as_array) {
        for choice in choices {
            if let Some(msg) = choice.get("message") {
                if let Some(c) = msg.get("content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(c.chars().count());
                }
                if let Some(r) = msg.get("reasoning_content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(r.chars().count());
                }
                if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        if let Some(func) = tc.get("function") {
                            if let Some(n) = func.get("name").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(n.chars().count());
                            }
                            if let Some(a) = func.get("arguments").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(a.chars().count());
                            }
                        }
                    }
                }
            }
        }
    }
    UsageIr {
        prompt_tokens: estimate_tokens_from_chars(prompt_chars),
        completion_tokens: estimate_tokens_from_chars(completion_chars),
        cached_tokens: 0,
        reasoning_tokens: 0,
        estimated: true,
    }
}

pub(super) fn apply_ir_updates_back(body: &mut Map<String, Value>, ir: &ChatRequestIr) {
    body.insert("model".to_string(), Value::String(ir.model.clone()));
    if let Ok(msgs) = serde_json::to_value(&ir.messages) {
        body.insert("messages".to_string(), msgs);
    }
    body.insert("stream".to_string(), Value::Bool(ir.stream));
    match ir.tools {
        Some(ref tools) if !tools.is_empty() => {
            body.insert("tools".to_string(), Value::Array(tools.clone()));
            if let Some(ref tc) = ir.tool_choice {
                let sanitized_tc = sanitize_tool_choice_for_tools(tc, tools);
                body.insert("tool_choice".to_string(), sanitized_tc);
            } else {
                body.remove("tool_choice");
            }
        }
        Some(_) | None => {
            body.remove("tools");
            body.remove("functions");
            body.remove("tool_choice");
        }
    }
    if let Some(mt) = ir.max_tokens {
        body.insert("max_tokens".to_string(), Value::Number(mt.into()));
    }
    if let Some(mct) = ir.max_completion_tokens {
        body.insert(
            "max_completion_tokens".to_string(),
            Value::Number(mct.into()),
        );
    }
}

fn sanitize_tool_choice_for_tools(tool_choice: &Value, tools: &[Value]) -> Value {
    if let Some(forced_name) = tool_choice
        .get("function")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
    {
        let exists = tools.iter().any(|t| {
            t.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .or_else(|| t.get("name").and_then(Value::as_str))
                == Some(forced_name)
        });
        if !exists {
            return Value::String("auto".to_string());
        }
    }
    tool_choice.clone()
}
