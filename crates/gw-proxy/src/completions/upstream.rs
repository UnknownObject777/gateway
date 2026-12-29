use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_compiler::{TargetShell, VirtualToolKind};
use gw_core::{
    calculate_cost_and_savings, ActiveTier, ResolvedModelPricing, TelemetryEvent, TrackConfig,
    UsageIr, WorkflowScene,
};
use serde_json::{json, Map, Value};

use super::attach_gateway_headers;
use super::lowering::{lower_non_streaming_virtual_tool_calls, recompute_estimated_usage};
use super::routing::resolve_baseline_pricing;
use crate::error::ApiError;
use crate::nim::{
    estimate_tokens_from_chars, is_stream_options_rejection, normalize_non_streaming_response,
    normalize_upstream_payload,
};
use crate::sse::{spawn_sse_normalizer, unix_epoch_ms_i64, SseProxyContext};
use crate::ProxyState;

pub(super) struct AttemptContext<'a> {
    pub(super) state: &'a ProxyState,
    pub(super) track: &'a TrackConfig,
    pub(super) effective_tier: ActiveTier,
    pub(super) target_shell: TargetShell,
    pub(super) exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    pub(super) effective_scene: WorkflowScene,
    pub(super) effective_classification: gw_core::ProjectClassification,
    pub(super) effective_run_id: Option<String>,
    pub(super) model_label: String,
    pub(super) upstream_model: String,
    pub(super) gw_headers: HeaderMap,
    pub(super) started_at: Instant,
}

pub(super) enum TrackAttempt {
    Response(Response),
    Fatal(ApiError),
    SkipUnconfigured,
    Failover(ApiError),
}

pub(super) async fn execute_track_attempt(
    ctx: &AttemptContext<'_>,
    body_map: &Map<String, Value>,
    stream: bool,
    prompt_chars: usize,
) -> TrackAttempt {
    let Ok(api_key) = ctx.state.broker.resolve(&ctx.track.api_key_ref) else {
        tracing::warn!(
            track_id = %ctx.track.id,
            api_key_ref = %ctx.track.api_key_ref,
            "credential resolution failed for compute track; marking unconfigured"
        );
        ctx.state
            .health_registry
            .set_configured(&ctx.track.id, false);
        return TrackAttempt::SkipUnconfigured;
    };

    let resolved_pricing = ctx.state.pricing_catalog.resolve(
        &ctx.model_label,
        Some(&ctx.track.provider),
        &ctx.state.config.model_aliases,
        &ctx.state.config.models,
    );
    let baseline_pricing = resolve_baseline_pricing(ctx.state, ctx.track, &ctx.model_label);

    let mut normalized = normalize_upstream_payload(
        body_map,
        &ctx.track.provider,
        &ctx.upstream_model,
        stream,
        ctx.track.stream_options_mode,
        resolved_pricing.supports_logprobs,
    );

    let upstream_url = format!(
        "{}/chat/completions",
        ctx.track.base_url.trim_end_matches('/')
    );

    let upstream_resp = match send_with_stream_options_retry(
        ctx,
        &upstream_url,
        &api_key,
        &mut normalized.payload,
        stream && normalized.can_strip_retry_stream_options,
    )
    .await
    {
        Ok(resp) => resp,
        Err(attempt) => return attempt,
    };

    let status = upstream_resp.status();
    if status.is_success() {
        if stream {
            return build_sse_response(
                ctx,
                prompt_chars,
                resolved_pricing,
                baseline_pricing,
                upstream_resp,
            );
        }

        return match handle_non_streaming_success(
            ctx,
            prompt_chars,
            &resolved_pricing,
            baseline_pricing.as_ref(),
            upstream_resp,
        )
        .await
        {
            Ok(resp) => TrackAttempt::Response(resp),
            Err(err) => TrackAttempt::Fatal(err),
        };
    }

    classify_upstream_error(ctx, status, upstream_resp).await
}

async fn send_with_stream_options_retry(
    ctx: &AttemptContext<'_>,
    upstream_url: &str,
    api_key: &str,
    payload: &mut Map<String, Value>,
    allow_strip_retry: bool,
) -> Result<reqwest::Response, TrackAttempt> {
    let mut response_res =
        send_upstream_request(&ctx.state.http_client, upstream_url, api_key, payload).await;

    if allow_strip_retry {
        if let Ok(resp) = response_res {
            let status = resp.status();
            if status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY {
                let err_text = resp.text().await.unwrap_or_default();
                if is_stream_options_rejection(status, &err_text) {
                    payload.remove("stream_options");
                    response_res = send_upstream_request(
                        &ctx.state.http_client,
                        upstream_url,
                        api_key,
                        payload,
                    )
                    .await;
                } else {
                    return Err(TrackAttempt::Response(build_scrubbed_upstream_error(
                        ctx, status, &err_text,
                    )));
                }
            } else {
                response_res = Ok(resp);
            }
        }
    }

    response_res.map_err(|err| {
        let msg = format!(
            "upstream transport error on track `{}`: {err}",
            ctx.track.id
        );
        tracing::warn!(track_id = %ctx.track.id, error = %ctx.state.redactor.redact(&msg));
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, None);
        TrackAttempt::Failover(
            ApiError::bad_gateway("upstream_transport_error", msg)
                .with_headers(ctx.gw_headers.clone()),
        )
    })
}

fn build_sse_response(
    ctx: &AttemptContext<'_>,
    prompt_chars: usize,
    resolved_pricing: ResolvedModelPricing,
    baseline_pricing: Option<ResolvedModelPricing>,
    upstream_resp: reqwest::Response,
) -> TrackAttempt {
    let sse_stream = spawn_sse_normalizer(
        upstream_resp,
        SseProxyContext {
            track_id: ctx.track.id.clone(),
            model_label: ctx.model_label.clone(),
            bind_addr: ctx.state.bind_addr.clone(),
            target_shell: ctx.target_shell,
            exposed_virtual_tools: ctx.exposed_virtual_tools.clone(),
            active_tier: ctx.effective_tier,
            route_trust_level: ctx.track.trust_level,
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            prompt_chars,
            resolved_pricing,
            baseline_pricing,
            redactor: Arc::clone(&ctx.state.redactor),
            health_registry: Arc::clone(&ctx.state.health_registry),
            telemetry: ctx.state.telemetry.clone(),
            outbound_hooks: ctx.state.outbound_hooks.clone(),
            started_at: ctx.started_at,
        },
    );

    match Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(sse_stream))
    {
        Ok(mut resp) => {
            attach_gateway_headers(&mut resp, &ctx.gw_headers);
            TrackAttempt::Response(resp)
        }
        Err(err) => TrackAttempt::Fatal(ApiError::internal(err.to_string())),
    }
}

async fn classify_upstream_error(
    ctx: &AttemptContext<'_>,
    status: StatusCode,
    upstream_resp: reqwest::Response,
) -> TrackAttempt {
    let err_body = upstream_resp.text().await.unwrap_or_default();
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, Some(status.as_u16()));
        return TrackAttempt::Failover(ApiError {
            status,
            code: if status == StatusCode::TOO_MANY_REQUESTS {
                "upstream_rate_limited"
            } else {
                "upstream_server_error"
            },
            error_type: "upstream_error",
            message: if err_body.trim().is_empty() {
                format!(
                    "upstream track `{}` returned HTTP {}",
                    ctx.track.id,
                    status.as_u16()
                )
            } else {
                err_body
            },
            headers: ctx.gw_headers.clone(),
        });
    }

    TrackAttempt::Response(build_scrubbed_upstream_error(ctx, status, &err_body))
}

async fn send_upstream_request(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    payload: &Map<String, Value>,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .post(url)
        .bearer_auth(api_key)
        .json(payload)
        .send()
        .await
}

async fn handle_non_streaming_success(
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
    let (normalized_text, usage, redactions_count) =
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw_text) {
            let (mut norm_val, mut usage) = normalize_non_streaming_response(parsed, prompt_chars);
            let lowered_any = lower_non_streaming_virtual_tool_calls(
                &mut norm_val,
                ctx.target_shell,
                &ctx.state.bind_addr,
                &ctx.exposed_virtual_tools,
            )
            .map_err(|err| {
                ctx.state
                    .health_registry
                    .record_failure(&ctx.track.id, Some(502));
                err.with_headers(ctx.gw_headers.clone())
            })?;
            if lowered_any && usage.estimated {
                usage = recompute_estimated_usage(&norm_val, prompt_chars);
            }
            let serialized = serde_json::to_string(&norm_val)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            let (scrubbed, count) = ctx.state.redactor.redact_and_count(&serialized);
            (scrubbed, usage, count)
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

    let cost = calculate_cost_and_savings(resolved_pricing, &usage, baseline_pricing);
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

fn build_scrubbed_upstream_error(
    ctx: &AttemptContext<'_>,
    status: StatusCode,
    err_body: &str,
) -> Response {
    let (scrubbed_body, redactions) = ctx.state.redactor.redact_and_count(err_body);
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
