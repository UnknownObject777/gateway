use std::time::Instant;

use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_core::{
    calculate_cost_and_savings, ActiveTier, ResolvedModelPricing, TelemetryEvent, UsageIr,
    WorkflowScene,
};
use serde_json::{json, Value};

use super::lowering::{
    lower_non_streaming_virtual_tool_calls, recompute_estimated_usage,
    scrub_and_restore_non_streaming_value,
};
use super::upstream::AttemptContext;
use super::{
    attach_gateway_headers, emit_spot_escalation_recovered, emit_telemetry_sampled,
    emit_tutor_session_completed, record_otel_span,
};
use crate::error::ApiError;
use crate::nim::{estimate_tokens_from_chars, normalize_non_streaming_response};
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

#[allow(clippy::too_many_lines)]
pub(super) async fn handle_non_streaming_success(
    ctx: &AttemptContext<'_>,
    prompt_chars: usize,
    resolved_pricing: &ResolvedModelPricing,
    baseline_pricing: Option<&ResolvedModelPricing>,
    upstream_resp: reqwest::Response,
) -> Result<Response, ApiError> {
    let raw_bytes = upstream_resp.bytes().await.map_err(|err| {
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, Some(502));
        ApiError::bad_gateway(
            "upstream_read_error",
            format!("failed reading upstream response: {err}"),
        )
    })?;

    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let mut completion_preview = String::new();
    let (normalized_text, usage, redactions_count) =
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw_text) {
            let (mut norm_val, mut usage) = normalize_non_streaming_response(parsed, prompt_chars);
            let pre_redactions = scrub_and_restore_non_streaming_value(
                &mut norm_val,
                &ctx.pseudonym_session,
                &ctx.state.redactor,
            );
            let lowered_any = lower_non_streaming_virtual_tool_calls(
                ctx.state,
                &mut norm_val,
                ctx.target_shell,
                &ctx.state.bind_addr,
                &ctx.exposed_virtual_tools,
                ctx.effective_run_id.as_deref(),
                ctx.effective_scene,
                ctx.effective_classification,
            )
            .map_err(|err| {
                ctx.state
                    .health_registry
                    .record_failure(&ctx.track.id, Some(502));
                record_otel_span(
                    ctx.otel_meta.as_ref(),
                    ctx.effective_scene,
                    ctx.effective_classification,
                    &ctx.track.id,
                    ctx.effective_tier,
                    502,
                );
                err.with_headers(ctx.gw_headers.clone())
            })?;
            if (lowered_any || !ctx.pseudonym_session.is_empty()) && usage.estimated {
                usage = recompute_estimated_usage(&norm_val, prompt_chars);
            }
            completion_preview = extract_non_streaming_preview(&norm_val);
            let serialized = serde_json::to_string(&norm_val)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            let (scrubbed, post_redactions) = ctx.state.redactor.redact_and_count(&serialized);
            (
                scrubbed,
                usage,
                pre_redactions.saturating_add(post_redactions),
            )
        } else {
            let (scrubbed, count) = ctx.state.redactor.redact_and_count(&raw_text);
            let usage = UsageIr {
                prompt_tokens: estimate_tokens_from_chars(prompt_chars),
                completion_tokens: 0,
                cached_tokens: 0,
                reasoning_tokens: 0,
                estimated: true,
            };
            (scrubbed, usage, count)
        };

    ctx.state.health_registry.record_success(&ctx.track.id);

    let now_ms = unix_epoch_ms_i64();
    let cost = calculate_cost_and_savings(resolved_pricing, &usage, baseline_pricing);
    if let Some((ref ledger, ref role)) = ctx.quota_commit {
        let total_tokens = usage.prompt_tokens.saturating_add(usage.completion_tokens);
        if let Err(err) = ledger
            .commit_usage(
                role,
                ctx.effective_classification,
                ctx.effective_scene,
                total_tokens,
                cost.estimated_cost_usd,
                now_ms,
            )
            .await
        {
            tracing::warn!(
                error = %ctx.state.redactor.redact(&err.to_string()),
                "QuotaLedger commit_usage failed"
            );
        }
    }

    let bot_bus = ctx.state.bots.as_ref().map(|b| &b.event_bus);
    emit_telemetry_sampled(
        bot_bus,
        &ctx.track.id,
        usage.prompt_tokens,
        usage.cached_tokens,
    );
    emit_spot_escalation_recovered(
        bot_bus,
        &ctx.state.redactor,
        ctx.spot_recovery_hint.as_ref(),
        ctx.effective_scene,
        ctx.effective_classification,
        &completion_preview,
    );
    emit_tutor_session_completed(
        ctx.state.sleep_worker.as_ref(),
        &ctx.state.redactor,
        ctx.effective_scene,
        ctx.effective_classification,
        &ctx.user_topic,
        &completion_preview,
    );
    record_otel_span(
        ctx.otel_meta.as_ref(),
        ctx.effective_scene,
        ctx.effective_classification,
        &ctx.track.id,
        ctx.effective_tier,
        200,
    );

    if let Some(ref sink) = ctx.state.telemetry {
        let latency_ms = u64::try_from(ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: now_ms,
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            track_id: ctx.track.id.clone(),
            route_trust_level: ctx.track.trust_level,
            active_tier: ctx.effective_tier,
            model: ctx.model_label.clone(),
            status_code: 200,
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cached_tokens: usage.cached_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            usage_estimated: usage.estimated,
            estimated_cost_usd: cost.estimated_cost_usd,
            estimated_savings_usd: cost.estimated_savings_usd,
            redactions_count,
            latency_ms,
            error_code: None,
        });
    }

    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(Body::from(normalized_text))
        .map_err(|err| ApiError::internal(err.to_string()))?;
    attach_gateway_headers(&mut response, &ctx.gw_headers);
    Ok(response)
}

fn extract_non_streaming_preview(norm_val: &Value) -> String {
    let Some(msg) = norm_val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
    else {
        return String::new();
    };
    if let Some(content) = msg
        .get("content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return content.to_string();
    }
    msg.get("tool_calls").map_or_default(Value::to_string)
}

pub(super) fn build_scrubbed_upstream_error(
    ctx: &AttemptContext<'_>,
    status: StatusCode,
    err_body: &str,
) -> Response {
    let (scrubbed_body, redactions) = ctx.state.redactor.redact_and_count(err_body);
    record_otel_span(
        ctx.otel_meta.as_ref(),
        ctx.effective_scene,
        ctx.effective_classification,
        &ctx.track.id,
        ctx.effective_tier,
        status.as_u16(),
    );
    if let Some(ref sink) = ctx.state.telemetry {
        let latency_ms = u64::try_from(ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            track_id: ctx.track.id.clone(),
            route_trust_level: ctx.track.trust_level,
            active_tier: ctx.effective_tier,
            model: ctx.model_label.clone(),
            status_code: status.as_u16(),
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: redactions,
            latency_ms,
            error_code: Some(format!("upstream_http_{}", status.as_u16())),
        });
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(&scrubbed_body) {
        let mut resp = (status, axum::Json(parsed)).into_response();
        attach_gateway_headers(&mut resp, &ctx.gw_headers);
        return resp;
    }

    let message = if scrubbed_body.trim().is_empty() {
        format!("upstream returned HTTP {}", status.as_u16())
    } else {
        scrubbed_body
    };
    let body = json!({
        "error": {
            "message": message,
            "type": "upstream_error",
            "param": Value::Null,
            "code": "upstream_client_error",
        }
    });
    let mut resp = (status, axum::Json(body)).into_response();
    attach_gateway_headers(&mut resp, &ctx.gw_headers);
    resp
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_failed_telemetry(
    state: &ProxyState,
    workflow_run_id: Option<&str>,
    workflow_scene: WorkflowScene,
    project_classification: gw_core::ProjectClassification,
    inbound_model: &str,
    status_code: u16,
    error_code: &str,
    started_at: Instant,
) {
    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let fallback_track = state.config.tracks.first();
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: workflow_run_id.map(str::to_string),
            workflow_scene,
            project_classification,
            track_id: fallback_track.map_or_else(|| "none".to_string(), |t| t.id.clone()),
            route_trust_level: fallback_track
                .map_or(gw_core::RouteTrustLevel::Verified3rd, |t| t.trust_level),
            active_tier: fallback_track.map_or(ActiveTier::FlagshipMinimal, |t| t.tier),
            model: inbound_model.to_string(),
            status_code,
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: 0,
            latency_ms,
            error_code: Some(error_code.to_string()),
        });
    }
}
