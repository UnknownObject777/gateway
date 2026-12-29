use std::time::Instant;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use gw_core::{ActiveTier, MiddlewareContext, WorkflowScene};
use serde_json::{Map, Value};

use super::guards_and_lease::{
    handle_stage3_suspend_thrashing, run_tool_output_folding, validate_inbound_card_lease,
};
use super::lowering::{apply_ir_updates_back, compile_attempt_body};
use super::routing::{resolve_origin_family, resolve_target_candidates};
use super::upstream::{
    execute_track_attempt, record_failed_telemetry, AttemptContext, TrackAttempt,
};
use crate::error::ApiError;
use crate::headers::{build_gateway_response_headers, InboundWorkflowHeaders};
use crate::nim::{into_chat_request_ir, validate_inbound_chat_request};
use crate::ProxyState;

pub(crate) async fn chat_completions_handler(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    match handle_chat_completions(&state, &headers, &body_bytes).await {
        Ok(resp) => resp,
        Err(api_err) => api_err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

#[allow(clippy::too_many_lines)]
async fn handle_chat_completions(
    state: &ProxyState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<Response, ApiError> {
    let started_at = Instant::now();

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
    let mut spot_escalation_reminders = Vec::new();
    if let Some(reminder) = verdict.system_reminder {
        spot_escalation_reminders.push(reminder);
    }

    // Step 4: Resolve effective target model/track (Spot Escalation -> Review heterogeneous -> Sluice -> Health)
    let origin_family = resolve_origin_family(state, &inbound, lease_ctx.as_ref());
    let targets = resolve_target_candidates(
        state,
        &inbound_model,
        effective_scene,
        effective_classification,
        origin_family.as_deref(),
        spot_escalate_single_turn,
    )?;

    if spot_escalate_single_turn {
        state
            .thrashing_tracker
            .consume_spot_escalation(effective_run_id.as_deref());
    }

    let mut last_failover_err: Option<ApiError> = None;

    for target in targets {
        // Step 5: Run Capability-Adaptive Compiler per attempt target & recompute prompt_chars
        let (attempt_body, prompt_chars, target_shell, exposed_virtual_tools) =
            compile_attempt_body(
                state,
                &ir,
                &body_map,
                target.effective_tier,
                effective_scene,
                inbound.target_shell.as_deref(),
                &folded_log_hints,
                &spot_escalation_reminders,
            )?;

        let gw_headers = build_gateway_response_headers(
            effective_scene.harness_policy(),
            target.effective_tier,
            target.track.trust_level,
            effective_scene,
        );

        let ctx = AttemptContext {
            state,
            track: target.track,
            effective_tier: target.effective_tier,
            target_shell,
            exposed_virtual_tools,
            effective_scene,
            effective_classification,
            effective_run_id: effective_run_id.clone(),
            model_label: target.model_label,
            upstream_model: target.upstream_model,
            gw_headers,
            started_at,
        };

        match execute_track_attempt(&ctx, &attempt_body, stream, prompt_chars).await {
            TrackAttempt::Response(resp) => return Ok(resp),
            TrackAttempt::Fatal(api_err) => return Err(api_err),
            TrackAttempt::SkipUnconfigured => {}
            TrackAttempt::Failover(api_err) => {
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
