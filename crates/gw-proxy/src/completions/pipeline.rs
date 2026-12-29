use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::response::Response;
use axum::Extension;
use gw_core::{ActiveTier, MiddlewareContext, WorkflowScene};
use gw_enterprise::{EnterpriseError, Principal, TraceContext};
use serde_json::{Map, Value};

use super::guards_and_lease::{
    handle_stage3_suspend_thrashing, run_tool_output_folding, validate_inbound_card_lease,
};
use super::lowering::{apply_ir_updates_back, compile_attempt_body};
use super::m3_taps::{
    build_spot_recovery_hint, emit_outbound_prompt_mirrored, extract_latest_user_text,
    query_per_track_memory_reminders, record_otel_span, unix_epoch_ns, OtelSpanMeta,
};
use super::routing::{
    resolve_governance_route_context, resolve_origin_family, resolve_target_candidates,
};
use super::upstream::{
    execute_track_attempt, record_failed_telemetry, AttemptContext, TrackAttempt,
};
use crate::error::ApiError;
use crate::headers::{build_gateway_response_headers, InboundWorkflowHeaders};
use crate::nim::{
    count_prompt_chars, estimate_tokens_from_chars, into_chat_request_ir,
    validate_inbound_chat_request,
};
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

pub(crate) async fn chat_completions_handler(
    State(state): State<ProxyState>,
    verified_principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    let principal = verified_principal.map(|Extension(p)| p);
    match handle_chat_completions(&state, principal.as_ref(), &headers, &body_bytes).await {
        Ok(resp) => resp,
        Err(api_err) => api_err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

#[allow(clippy::too_many_lines)]
async fn handle_chat_completions(
    state: &ProxyState,
    verified_principal: Option<&Principal>,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<Response, ApiError> {
    let mut fg_guard = state
        .bots
        .as_ref()
        .map(|b| b.activity_tracker.enter_foreground());
    let started_at = Instant::now();
    let start_unix_nano = unix_epoch_ns();

    let incoming_tp = headers.get("traceparent").and_then(|v| v.to_str().ok());
    let trace_ctx = match incoming_tp.and_then(TraceContext::parse_traceparent) {
        Some(parent) => parent.child_span(),
        None => TraceContext::new_root(),
    };
    let otel_active = state.config.enterprise.enabled
        && state.config.enterprise.otel.enabled
        && state.enterprise.otel_tracer.is_some();

    // Step 1: Parse InboundWorkflowHeaders + validate X-Card-Lease (fail closed 503/401/403)
    let inbound = InboundWorkflowHeaders::parse(headers)?;
    if inbound.worktree_id.is_some() || inbound.local_diagnostics.is_some() {
        tracing::debug!(
            workflow_run_id = ?inbound.workflow_run_id,
            worktree_id = ?inbound.worktree_id,
            local_diagnostics = ?inbound.local_diagnostics,
            "captured workflow diagnostic context"
        );
    }
    let lease_ctx = validate_inbound_card_lease(state, &inbound).await?;
    let effective_scene = match &lease_ctx {
        Some(lease) if !inbound.scene_explicit => lease.effective_scene,
        _ => inbound.workflow_scene,
    };
    let effective_classification = match &lease_ctx {
        Some(lease) if !inbound.classification_explicit => lease.classification,
        _ => inbound.project_classification,
    };
    let effective_run_id = inbound
        .workflow_run_id
        .clone()
        .or_else(|| lease_ctx.as_ref().map(|l| l.card_id.clone()));
    let effective_worktree_id = inbound.worktree_id.clone().or_else(|| {
        lease_ctx
            .as_ref()
            .map(|l| l.worktree_id.clone())
            .filter(|w| !w.is_empty())
    });

    let mut body_map: Map<String, Value> = serde_json::from_slice(body_bytes).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid JSON request body: {err}"))
    })?;

    let (inbound_model, stream) = validate_inbound_chat_request(&body_map)?;
    run_inbound_hooks(
        state,
        &mut body_map,
        effective_scene,
        effective_classification,
        effective_run_id.as_deref(),
    )?;

    let mut ir = into_chat_request_ir(&body_map);
    ir.workflow_scene = Some(effective_scene);
    ir.project_classification = Some(effective_classification);
    ir.workflow_run_id.clone_from(&effective_run_id);

    // Step 2: Run Tool Output Folding on inbound role == "tool" messages
    let folded_log_hints =
        run_tool_output_folding(state, &mut ir, effective_run_id.as_deref()).await?;

    // Step 3: Run ThrashingTracker evaluation (Stages 1/2/3)
    let verdict = state
        .thrashing_tracker
        .evaluate(effective_run_id.as_deref(), &ir.messages);

    if verdict.suspend_thrashing {
        return handle_stage3_suspend_thrashing(
            state,
            lease_ctx.as_ref(),
            effective_run_id.as_deref(),
            effective_scene,
            effective_classification,
            &inbound_model,
            stream,
            verdict.halt_message.as_deref(),
            verdict.auto_block_reason.as_deref(),
            started_at,
        )
        .await;
    }

    let spot_escalate_single_turn = verdict.spot_escalate_single_turn;
    let spot_recovery_hint = spot_escalate_single_turn.then(|| {
        build_spot_recovery_hint(&ir.messages, effective_run_id.as_deref(), &state.redactor)
    });
    let user_topic = state
        .redactor
        .redact(&extract_latest_user_text(&ir.messages));
    let mut spot_escalation_reminders = Vec::new();
    if let Some(reminder) = verdict.system_reminder {
        spot_escalation_reminders.push(reminder);
    }

    // Step 4: Resolve governance context, candidate tracks (Spot Escalation -> Review -> Sluice/Casbin -> Health)
    let gov = resolve_governance_route_context(state, verified_principal)?;
    let origin_family = resolve_origin_family(state, &inbound, lease_ctx.as_ref());
    let targets = match resolve_target_candidates(
        state,
        &inbound_model,
        effective_scene,
        effective_classification,
        origin_family.as_deref(),
        spot_escalate_single_turn,
        &gov,
    ) {
        Ok(t) => t,
        Err(err) => {
            if otel_active {
                if let Some(ref tracer) = state.enterprise.otel_tracer {
                    let meta = OtelSpanMeta {
                        tracer: Arc::clone(tracer),
                        trace_ctx,
                        start_unix_nano,
                        sub_role: gov.sub_role,
                        casbin_verdict: "deny",
                        egress_mode: gov.egress_mode,
                        pseudonym_replacements: 0,
                    };
                    record_otel_span(
                        Some(&meta),
                        effective_scene,
                        effective_classification,
                        "none",
                        ActiveTier::FlagshipMinimal,
                        err.status.as_u16(),
                    );
                }
            }
            return Err(err);
        }
    };

    // Single-shot QuotaLedger pre-dispatch budget check (`429 Too Many Requests` on QuotaExceeded)
    if gov.casbin_enabled {
        if let Some(ref ledger) = state.enterprise.quota_ledger {
            let est_prompt_tokens = estimate_tokens_from_chars(count_prompt_chars(&body_map));
            if let Err(err) = ledger
                .check_budget(
                    &gov.sub_role,
                    effective_classification,
                    effective_scene,
                    est_prompt_tokens,
                    unix_epoch_ms_i64(),
                )
                .await
            {
                return Err(match err {
                    EnterpriseError::QuotaExceeded { .. } => {
                        ApiError::too_many_requests("quota_exceeded", err.to_string())
                    }
                    other => ApiError::internal(other.to_string()),
                });
            }
        }
    }

    if spot_escalate_single_turn {
        state
            .thrashing_tracker
            .consume_spot_escalation(effective_run_id.as_deref());
    }

    let quota_commit_ctx = if gov.casbin_enabled {
        state
            .enterprise
            .quota_ledger
            .as_ref()
            .map(|l| (Arc::clone(l), gov.sub_role.clone()))
    } else {
        None
    };

    let mut last_failover_err: Option<ApiError> = None;

    for target in targets {
        // Step 5a: Per-candidate-track memory & Blackboard query enforced by raw track.trust_level!
        let memory_reminders = query_per_track_memory_reminders(
            state,
            &ir.messages,
            target.effective_tier,
            effective_scene,
            effective_classification,
            target.track.trust_level,
            effective_worktree_id.clone(),
        )
        .await;

        // Step 5b: Compile context/virtual tools + outbound Reversible Pseudonymization
        let compiled = compile_attempt_body(
            state,
            &ir,
            &body_map,
            target.effective_tier,
            effective_scene,
            inbound.target_shell.as_deref(),
            &folded_log_hints,
            &spot_escalation_reminders,
            &memory_reminders,
        )?;

        emit_outbound_prompt_mirrored(
            state,
            effective_run_id.as_deref(),
            effective_classification,
            &target.track.id,
            target.track.trust_level,
            &compiled.body,
        );

        let mut gw_headers = build_gateway_response_headers(
            effective_scene.harness_policy(),
            target.effective_tier,
            target.track.trust_level,
            effective_scene,
        );
        let otel_meta = if otel_active {
            if let Ok(hv) = HeaderValue::from_str(&trace_ctx.to_traceparent()) {
                gw_headers.insert(HeaderName::from_static("traceparent"), hv);
            }
            state
                .enterprise
                .otel_tracer
                .as_ref()
                .map(|tracer| OtelSpanMeta {
                    tracer: Arc::clone(tracer),
                    trace_ctx: trace_ctx.clone(),
                    start_unix_nano,
                    sub_role: gov.sub_role.clone(),
                    casbin_verdict: gov.casbin_verdict,
                    egress_mode: gov.egress_mode,
                    pseudonym_replacements: compiled.pseudonym_session.outbound_replacements(),
                })
        } else {
            None
        };

        let mut ctx = AttemptContext {
            state,
            track: target.track,
            effective_tier: target.effective_tier,
            target_shell: compiled.target_shell,
            exposed_virtual_tools: compiled.exposed_virtual_tools,
            effective_scene,
            effective_classification,
            effective_run_id: effective_run_id.clone(),
            model_label: target.model_label,
            upstream_model: target.upstream_model,
            gw_headers,
            started_at,
            pseudonym_session: compiled.pseudonym_session,
            quota_commit: quota_commit_ctx.clone(),
            otel_meta,
            spot_recovery_hint: spot_recovery_hint.clone(),
            user_topic: user_topic.clone(),
            fg_guard: fg_guard.take(),
        };

        match execute_track_attempt(&mut ctx, &compiled.body, stream, compiled.prompt_chars).await {
            TrackAttempt::Response(resp) => return Ok(resp),
            TrackAttempt::Fatal(api_err) => return Err(api_err),
            TrackAttempt::SkipUnconfigured => {
                fg_guard = ctx.fg_guard.take();
            }
            TrackAttempt::Failover(api_err) => {
                fg_guard = ctx.fg_guard.take();
                last_failover_err = Some(api_err);
            }
        }
    }

    if let Some(err) = last_failover_err {
        record_failed_telemetry(
            state,
            effective_run_id.as_deref(),
            effective_scene,
            effective_classification,
            &inbound_model,
            err.status.as_u16(),
            err.code,
            started_at,
        );
        return Err(err);
    }

    Err(ApiError::service_unavailable(
        "no_configured_tracks",
        "no compute tracks had resolvable credentials",
    ))
}

fn run_inbound_hooks(
    state: &ProxyState,
    body_map: &mut Map<String, Value>,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    effective_run_id: Option<&str>,
) -> Result<(), ApiError> {
    if state.inbound_hooks.is_empty() {
        return Ok(());
    }
    let mut ir = into_chat_request_ir(body_map);
    ir.workflow_scene = Some(effective_scene);
    ir.project_classification = Some(effective_classification);
    ir.workflow_run_id = effective_run_id.map(str::to_string);

    let hook_ctx = MiddlewareContext {
        workflow_run_id: ir.workflow_run_id.clone(),
        workflow_scene: effective_scene,
        project_classification: effective_classification,
        active_tier: state
            .config
            .tracks
            .first()
            .map_or(ActiveTier::FlagshipMinimal, |t| t.tier),
        track_id: None,
    };
    for hook in &state.inbound_hooks {
        hook.on_inbound(&hook_ctx, &mut ir)
            .map_err(|err| ApiError::bad_request("middleware_rejected", err.to_string()))?;
    }
    apply_ir_updates_back(body_map, &ir);
    Ok(())
}
