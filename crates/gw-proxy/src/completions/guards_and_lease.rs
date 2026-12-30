use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_core::{
    ActiveTier, ChatRequestIr, HarnessPolicy, MiddlewareContext, TelemetryEvent, WorkflowScene,
};
use gw_guards::fold_oversized_tool_messages;
use gw_workflow::{AskChoice, BlockCardInput, CardLeaseContext, KanbanStore, LeaseError};
use serde_json::{json, Map, Value};

use super::attach_gateway_headers;
use super::lowering::apply_ir_updates_back;
use crate::error::ApiError;
use crate::headers::{build_gateway_response_headers, InboundWorkflowHeaders};
use crate::nim::{estimate_tokens_from_chars, into_chat_request_ir};
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

pub(super) async fn validate_inbound_card_lease(
    state: &ProxyState,
    inbound: &InboundWorkflowHeaders,
) -> Result<Option<CardLeaseContext>, ApiError> {
    let Some(ref raw_lease) = inbound.card_lease else {
        return Ok(None);
    };

    let Some(store) = state.kanban.clone() else {
        return Err(ApiError::service_unavailable(
            "card_lease_store_unavailable",
            "X-Card-Lease cannot be validated because Thin Kanban store is not attached",
        ));
    };

    let token = raw_lease.clone();
    let lease_res = tokio::task::spawn_blocking(move || {
        store.validate_lease(&token, KanbanStore::current_time_ms())
    })
    .await
    .map_err(|err| ApiError::internal(format!("card lease validation task failed: {err}")))?;

    let lease = lease_res.map_err(|err| match err {
        LeaseError::Invalid => ApiError::unauthorized("card_lease_invalid", err.to_string()),
        LeaseError::Revoked => ApiError::forbidden("card_lease_revoked", err.to_string()),
        LeaseError::Expired => ApiError::forbidden("card_lease_expired", err.to_string()),
        LeaseError::CardMismatch { .. } => {
            ApiError::forbidden("card_lease_mismatch", err.to_string())
        }
        LeaseError::Storage(msg) => ApiError::internal(msg),
    })?;

    if inbound.scene_explicit && inbound.workflow_scene != lease.effective_scene {
        return Err(ApiError::forbidden(
            "card_lease_scene_mismatch",
            format!(
                "X-Workflow-Scene `{}` does not match leased card scene `{}`",
                inbound.workflow_scene.as_header_value(),
                lease.effective_scene.as_header_value()
            ),
        ));
    }

    if inbound.classification_explicit && inbound.project_classification < lease.classification {
        return Err(ApiError::forbidden(
            "card_lease_classification_mismatch",
            format!(
                "X-Project-Classification `{}` is below leased card classification `{}`",
                inbound.project_classification.as_header_value(),
                lease.classification.as_header_value()
            ),
        ));
    }

    Ok(Some(lease))
}

pub(super) async fn run_tool_output_folding(
    state: &ProxyState,
    ir: &mut ChatRequestIr,
    workflow_run_id: Option<&str>,
) -> Result<Vec<String>, ApiError> {
    let Some(archive) = state.log_archive.clone() else {
        return Ok(Vec::new());
    };
    if !ir.messages.iter().any(|m| m.role == "tool") {
        return Ok(Vec::new());
    }

    let mut messages = std::mem::take(&mut ir.messages);
    let run_id = workflow_run_id.map(str::to_string);
    let redactor = Arc::clone(&state.redactor);

    let (returned_messages, folding_stats) = tokio::task::spawn_blocking(move || {
        let res =
            fold_oversized_tool_messages(&mut messages, run_id.as_deref(), &archive, &redactor);
        res.map(|s| (messages, s))
    })
    .await
    .map_err(|err| ApiError::internal(format!("tool output folding task failed: {err}")))?
    .map_err(|err| ApiError::internal(format!("tool output folding failed: {err}")))?;

    ir.messages = returned_messages;

    if folding_stats.messages_folded == 0 {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "Folded {} oversized tool output(s) into archived blob(s): {}. Use inspect_archived_log or GET /api/blobs/<blob_id> for paged inspection.",
        folding_stats.messages_folded,
        folding_stats.blob_ids.join(", ")
    )])
}

async fn auto_block_thrashing_card(
    state: &ProxyState,
    lease_ctx: Option<&CardLeaseContext>,
    auto_block_reason: Option<&str>,
) {
    if let (Some(store), Some(lease)) = (state.kanban.clone(), lease_ctx) {
        let card_id = lease.card_id.clone();
        let reason_text = auto_block_reason
            .unwrap_or("Trajectory thrashing suspended after repeated similar tool failures")
            .to_string();
        let _ = tokio::task::spawn_blocking(move || {
            store.block_card(
                BlockCardInput {
                    card_id,
                    question: reason_text.clone(),
                    choices: vec![
                        AskChoice {
                            id: "reset_and_retry".to_string(),
                            label: "Reset thrashing state and retry".to_string(),
                            description: None,
                        },
                        AskChoice {
                            id: "abort_card".to_string(),
                            label: "Keep blocked for manual inspection".to_string(),
                            description: None,
                        },
                    ],
                    allow_freeform: true,
                    reason: Some(reason_text),
                    lease_token: None,
                    operator_override: true,
                },
                KanbanStore::current_time_ms(),
            )
        })
        .await;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_stage3_suspend_thrashing(
    state: &ProxyState,
    lease_ctx: Option<&CardLeaseContext>,
    effective_run_id: Option<&str>,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    inbound_model: &str,
    stream: bool,
    halt_message: Option<&str>,
    auto_block_reason: Option<&str>,
    started_at: Instant,
) -> Result<Response, ApiError> {
    auto_block_thrashing_card(state, lease_ctx, auto_block_reason).await;

    let raw_halt = halt_message.unwrap_or(
        "[Spot Escalation Stage 3] Execution suspended (`X-Harness-Policy: suspend_thrashing`).",
    );
    let (scrubbed_halt, redactions) = state.redactor.redact_and_count(raw_halt);

    let default_track = state.config.tracks.first();
    let active_tier = state
        .config
        .model_aliases
        .get(inbound_model)
        .and_then(|a| a.tier)
        .or_else(|| default_track.map(|t| t.tier))
        .unwrap_or(ActiveTier::FlagshipMinimal);
    let trust_level =
        default_track.map_or(gw_core::RouteTrustLevel::Verified3rd, |t| t.trust_level);

    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: effective_run_id.map(str::to_string),
            workflow_scene: effective_scene,
            project_classification: effective_classification,
            track_id: default_track.map_or_else(|| "gateway_guard".to_string(), |t| t.id.clone()),
            route_trust_level: trust_level,
            active_tier,
            model: inbound_model.to_string(),
            status_code: 200,
            prompt_tokens: 0,
            completion_tokens: estimate_tokens_from_chars(scrubbed_halt.chars().count()),
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: true,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: redactions,
            latency_ms,
            error_code: Some("suspend_thrashing".to_string()),
        });
    }

    let gw_headers = build_gateway_response_headers(
        HarnessPolicy::SuspendThrashing,
        active_tier,
        trust_level,
        effective_scene,
    );

    if stream {
        let chunk = json!({
            "id": "chatcmpl-gateway-suspend",
            "object": "chat.completion.chunk",
            "model": inbound_model,
            "choices": [{
                "index": 0,
                "delta": {
                    "role": "assistant",
                    "content": scrubbed_halt,
                },
                "finish_reason": "stop",
            }],
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mut resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(sse_body))
            .map_err(|err| ApiError::internal(err.to_string()))?;
        attach_gateway_headers(&mut resp, &gw_headers);
        return Ok(resp);
    }

    let completion_tokens = estimate_tokens_from_chars(scrubbed_halt.chars().count());
    let payload = json!({
        "id": "chatcmpl-gateway-suspend",
        "object": "chat.completion",
        "model": inbound_model,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": scrubbed_halt,
            },
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": 0,
            "completion_tokens": completion_tokens,
            "total_tokens": completion_tokens,
        }
    });
    let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
    attach_gateway_headers(&mut resp, &gw_headers);
    Ok(resp)
}

pub(super) fn run_inbound_hooks(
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
