use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use gw_bots::ForegroundLoadGuard;
use gw_compiler::{TargetShell, VirtualToolKind};
use gw_core::{ActiveTier, ResolvedModelPricing, TrackConfig, WorkflowScene};
use gw_enterprise::{PseudonymSession, QuotaLedger};
use serde_json::{Map, Value};

pub(super) use super::non_streaming::record_failed_telemetry;
use super::non_streaming::{build_scrubbed_upstream_error, handle_non_streaming_success};
use super::routing::resolve_baseline_pricing;
use super::{attach_gateway_headers, OtelSpanMeta, SpotRecoveryHint};
use crate::error::ApiError;
use crate::headers::HEADER_DROPPED_PARAMS;
use crate::nim::{is_stream_options_rejection, normalize_upstream_payload};
use crate::sse::{spawn_sse_normalizer, SseProxyContext};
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
    pub(super) pseudonym_session: PseudonymSession,
    pub(super) quota_commit: Option<(Arc<QuotaLedger>, String)>,
    pub(super) otel_meta: Option<OtelSpanMeta>,
    pub(super) spot_recovery_hint: Option<SpotRecoveryHint>,
    pub(super) user_topic: String,
    pub(super) fg_guard: Option<ForegroundLoadGuard>,
}

pub(super) enum TrackAttempt {
    Response(Response),
    Fatal(ApiError),
    SkipUnconfigured,
    Failover(ApiError),
}

pub(super) async fn execute_track_attempt(
    ctx: &mut AttemptContext<'_>,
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
        &resolved_pricing,
    );
    if !normalized.dropped_params.is_empty() {
        if let Ok(value) = HeaderValue::from_str(&normalized.dropped_params.join(",")) {
            ctx.gw_headers.insert(HEADER_DROPPED_PARAMS, value);
        }
    }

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
    ctx: &mut AttemptContext<'_>,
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
            pseudonym_session: ctx.pseudonym_session.clone(),
            bot_events: ctx.state.active_bot_events().cloned(),
            sleep_worker: ctx.state.sleep_worker.clone(),
            quota_commit: ctx.quota_commit.clone(),
            otel_meta: ctx.otel_meta.clone(),
            spot_recovery_hint: ctx.spot_recovery_hint.clone(),
            user_topic: ctx.user_topic.clone(),
            fg_guard: ctx.fg_guard.take(),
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
