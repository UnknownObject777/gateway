use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_core::{
    calculate_cost_and_savings, MiddlewareContext, ResolvedModelPricing, TelemetryEvent,
    TrackConfig, UsageIr,
};
use serde_json::{Map, Value};

use crate::error::ApiError;
use crate::headers::{build_gateway_response_headers, InboundWorkflowHeaders};
use crate::nim::{
    count_prompt_chars, into_chat_request_ir, is_stream_options_rejection,
    normalize_non_streaming_response, normalize_upstream_payload, validate_inbound_chat_request,
};
use crate::sse::{spawn_sse_normalizer, unix_epoch_ms_i64, SseProxyContext};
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

async fn handle_chat_completions(
    state: &ProxyState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<Response, ApiError> {
    let started_at = Instant::now();
    let inbound = InboundWorkflowHeaders::parse(headers)?;
    if inbound.worktree_id.is_some() || inbound.local_diagnostics.is_some() {
        tracing::debug!(
            workflow_run_id = ?inbound.workflow_run_id,
            worktree_id = ?inbound.worktree_id,
            local_diagnostics = ?inbound.local_diagnostics,
            "captured workflow diagnostic context"
        );
    }

    let mut body_map: Map<String, Value> = serde_json::from_slice(body_bytes).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid JSON request body: {err}"))
    })?;

    let (inbound_model, stream) = validate_inbound_chat_request(&body_map)?;
    run_inbound_hooks(state, &inbound, &mut body_map)?;
    let prompt_chars = count_prompt_chars(&body_map);

    let alias_match = state.config.model_aliases.get(&inbound_model);
    let available_tracks = select_eligible_tracks(state, &inbound, &inbound_model, alias_match)?;

    let mut last_failover_err: Option<ApiError> = None;

    for track in available_tracks {
        match execute_track_attempt(
            state,
            track,
            &inbound,
            &inbound_model,
            alias_match,
            &body_map,
            stream,
            prompt_chars,
            started_at,
        )
        .await
        {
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
            &inbound,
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
    inbound: &InboundWorkflowHeaders,
    body_map: &mut Map<String, Value>,
) -> Result<(), ApiError> {
    if state.inbound_hooks.is_empty() {
        return Ok(());
    }
    let mut ir = into_chat_request_ir(body_map);
    ir.workflow_scene = Some(inbound.workflow_scene);
    ir.project_classification = Some(inbound.project_classification);
    ir.workflow_run_id.clone_from(&inbound.workflow_run_id);

    let hook_ctx = MiddlewareContext {
        workflow_run_id: inbound.workflow_run_id.clone(),
        workflow_scene: inbound.workflow_scene,
        project_classification: inbound.project_classification,
        active_tier: state
            .config
            .tracks
            .first()
            .map_or(gw_core::ActiveTier::FlagshipMinimal, |t| t.tier),
        track_id: None,
    };
    for hook in &state.inbound_hooks {
        hook.on_inbound(&hook_ctx, &mut ir)
            .map_err(|err| ApiError::bad_request("middleware_rejected", err.to_string()))?;
    }
    apply_ir_updates_back(body_map, &ir);
    Ok(())
}

fn select_eligible_tracks<'a>(
    state: &'a ProxyState,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    alias_match: Option<&gw_core::ModelAliasConfig>,
) -> Result<Vec<&'a TrackConfig>, ApiError> {
    if state.config.tracks.is_empty() {
        return Err(ApiError::service_unavailable(
            "no_tracks_configured",
            "no compute tracks configured",
        ));
    }

    let ordered_tracks = select_ordered_tracks(
        &state.config.tracks,
        inbound_model,
        alias_match.map(|a| a.track.as_str()),
    );

    if let Some(alias) = alias_match {
        if let Some(pinned) = ordered_tracks.iter().find(|t| t.id == alias.track) {
            if !pinned.trust_level.allows(inbound.project_classification) {
                return Err(ApiError::forbidden(
                    "classification_sluice_blocked",
                    format!(
                        "classification `{}` cannot route to track `{}` (trust_level `{}`)",
                        inbound.project_classification.as_header_value(),
                        pinned.id,
                        pinned.trust_level.as_header_value()
                    ),
                ));
            }
        }
    }

    let sluice_allowed: Vec<&TrackConfig> = ordered_tracks
        .into_iter()
        .filter(|track| track.trust_level.allows(inbound.project_classification))
        .collect();

    if sluice_allowed.is_empty() {
        return Err(ApiError::forbidden(
            "classification_sluice_blocked",
            format!(
                "all configured compute tracks are blocked by Classification Sluice for `{}`",
                inbound.project_classification.as_header_value()
            ),
        ));
    }

    let available_tracks: Vec<&TrackConfig> = sluice_allowed
        .into_iter()
        .filter(|track| state.health_registry.is_available(&track.id))
        .collect();

    if available_tracks.is_empty() {
        return Err(ApiError::service_unavailable(
            "no_available_tracks",
            "all classification-eligible compute tracks are currently unconfigured or circuit-open",
        ));
    }

    Ok(available_tracks)
}

enum TrackAttempt {
    Response(Response),
    Fatal(ApiError),
    SkipUnconfigured,
    Failover(ApiError),
}

#[allow(clippy::too_many_arguments)]
async fn execute_track_attempt(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    alias_match: Option<&gw_core::ModelAliasConfig>,
    body_map: &Map<String, Value>,
    stream: bool,
    prompt_chars: usize,
    started_at: Instant,
) -> TrackAttempt {
    let Ok(api_key) = state.broker.resolve(&track.api_key_ref) else {
        tracing::warn!(
            track_id = %track.id,
            api_key_ref = %track.api_key_ref,
            "credential resolution failed for compute track; marking unconfigured"
        );
        state.health_registry.set_configured(&track.id, false);
        return TrackAttempt::SkipUnconfigured;
    };

    let upstream_model = resolve_upstream_model(inbound_model, alias_match, track);
    let resolved_pricing = state.pricing_catalog.resolve(
        inbound_model,
        Some(&track.provider),
        &state.config.model_aliases,
        &state.config.models,
    );
    let baseline_pricing = resolve_baseline_pricing(state, track, inbound_model);

    let mut normalized = normalize_upstream_payload(
        body_map,
        &track.provider,
        &upstream_model,
        stream,
        track.stream_options_mode,
        resolved_pricing.supports_logprobs,
    );

    let upstream_url = format!("{}/chat/completions", track.base_url.trim_end_matches('/'));
    let gw_headers =
        build_gateway_response_headers(inbound.harness_policy(), track.tier, track.trust_level);

    let upstream_resp = match send_with_stream_options_retry(
        state,
        track,
        inbound,
        inbound_model,
        &upstream_url,
        &api_key,
        &mut normalized.payload,
        stream && normalized.can_strip_retry_stream_options,
        &gw_headers,
        started_at,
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
                state,
                track,
                inbound,
                inbound_model,
                prompt_chars,
                resolved_pricing,
                baseline_pricing,
                &gw_headers,
                upstream_resp,
                started_at,
            );
        }

        return match handle_non_streaming_success(
            state,
            track,
            inbound,
            inbound_model,
            prompt_chars,
            &resolved_pricing,
            baseline_pricing.as_ref(),
            gw_headers,
            upstream_resp,
            started_at,
        )
        .await
        {
            Ok(resp) => TrackAttempt::Response(resp),
            Err(err) => TrackAttempt::Fatal(err),
        };
    }

    classify_upstream_error(
        state,
        track,
        inbound,
        inbound_model,
        status,
        upstream_resp,
        gw_headers,
        started_at,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn send_with_stream_options_retry(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    upstream_url: &str,
    api_key: &str,
    payload: &mut Map<String, Value>,
    allow_strip_retry: bool,
    gw_headers: &HeaderMap,
    started_at: Instant,
) -> Result<reqwest::Response, TrackAttempt> {
    let mut response_res =
        send_upstream_request(&state.http_client, upstream_url, api_key, payload).await;

    if allow_strip_retry {
        if let Ok(resp) = response_res {
            let status = resp.status();
            if status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY {
                let err_text = resp.text().await.unwrap_or_default();
                if is_stream_options_rejection(status, &err_text) {
                    payload.remove("stream_options");
                    response_res =
                        send_upstream_request(&state.http_client, upstream_url, api_key, payload)
                            .await;
                } else {
                    return Err(TrackAttempt::Response(build_scrubbed_upstream_error(
                        state,
                        track,
                        inbound,
                        inbound_model,
                        status,
                        &err_text,
                        gw_headers.clone(),
                        started_at,
                    )));
                }
            } else {
                response_res = Ok(resp);
            }
        }
    }

    response_res.map_err(|err| {
        let msg = format!("upstream transport error on track `{}`: {err}", track.id);
        tracing::warn!(track_id = %track.id, error = %state.redactor.redact(&msg));
        state.health_registry.record_failure(&track.id, None);
        TrackAttempt::Failover(
            ApiError::bad_gateway("upstream_transport_error", msg).with_headers(gw_headers.clone()),
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn build_sse_response(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    prompt_chars: usize,
    resolved_pricing: ResolvedModelPricing,
    baseline_pricing: Option<ResolvedModelPricing>,
    gw_headers: &HeaderMap,
    upstream_resp: reqwest::Response,
    started_at: Instant,
) -> TrackAttempt {
    let sse_stream = spawn_sse_normalizer(
        upstream_resp,
        SseProxyContext {
            track_id: track.id.clone(),
            model_label: inbound_model.to_string(),
            active_tier: track.tier,
            route_trust_level: track.trust_level,
            workflow_run_id: inbound.workflow_run_id.clone(),
            workflow_scene: inbound.workflow_scene,
            project_classification: inbound.project_classification,
            prompt_chars,
            resolved_pricing,
            baseline_pricing,
            redactor: Arc::clone(&state.redactor),
            health_registry: Arc::clone(&state.health_registry),
            telemetry: state.telemetry.clone(),
            outbound_hooks: state.outbound_hooks.clone(),
            started_at,
        },
    );

    match Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(sse_stream))
    {
        Ok(mut resp) => {
            for (name, val) in gw_headers {
                resp.headers_mut().insert(name, val.clone());
            }
            TrackAttempt::Response(resp)
        }
        Err(err) => TrackAttempt::Fatal(ApiError::internal(err.to_string())),
    }
}

#[allow(clippy::too_many_arguments)]
async fn classify_upstream_error(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    status: StatusCode,
    upstream_resp: reqwest::Response,
    gw_headers: HeaderMap,
    started_at: Instant,
) -> TrackAttempt {
    let err_body = upstream_resp.text().await.unwrap_or_default();
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        state
            .health_registry
            .record_failure(&track.id, Some(status.as_u16()));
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
                    track.id,
                    status.as_u16()
                )
            } else {
                err_body
            },
            headers: gw_headers,
        });
    }

    TrackAttempt::Response(build_scrubbed_upstream_error(
        state,
        track,
        inbound,
        inbound_model,
        status,
        &err_body,
        gw_headers,
        started_at,
    ))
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

#[allow(clippy::too_many_arguments)]
async fn handle_non_streaming_success(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    prompt_chars: usize,
    resolved_pricing: &ResolvedModelPricing,
    baseline_pricing: Option<&ResolvedModelPricing>,
    gw_headers: HeaderMap,
    upstream_resp: reqwest::Response,
    started_at: Instant,
) -> Result<Response, ApiError> {
    let raw_bytes = upstream_resp.bytes().await.map_err(|err| {
        state.health_registry.record_failure(&track.id, Some(502));
        ApiError::bad_gateway(
            "upstream_read_error",
            format!("failed reading upstream response: {err}"),
        )
    })?;

    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let (normalized_text, usage, redactions_count) =
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw_text) {
            let (norm_val, usage) = normalize_non_streaming_response(parsed, prompt_chars);
            let serialized = serde_json::to_string(&norm_val)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            let (scrubbed, count) = state.redactor.redact_and_count(&serialized);
            (scrubbed, usage, count)
        } else {
            let (scrubbed, count) = state.redactor.redact_and_count(&raw_text);
            let usage = UsageIr {
                prompt_tokens: crate::nim::estimate_tokens_from_chars(prompt_chars),
                completion_tokens: 0,
                cached_tokens: 0,
                reasoning_tokens: 0,
                estimated: true,
            };
            (scrubbed, usage, count)
        };

    state.health_registry.record_success(&track.id);

    let cost = calculate_cost_and_savings(resolved_pricing, &usage, baseline_pricing);
    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: inbound.workflow_run_id.clone(),
            workflow_scene: inbound.workflow_scene,
            project_classification: inbound.project_classification,
            track_id: track.id.clone(),
            route_trust_level: track.trust_level,
            active_tier: track.tier,
            model: inbound_model.to_string(),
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
    for (name, val) in &gw_headers {
        response.headers_mut().insert(name, val.clone());
    }
    Ok(response)
}

#[allow(clippy::too_many_arguments)]
fn build_scrubbed_upstream_error(
    state: &ProxyState,
    track: &TrackConfig,
    inbound: &InboundWorkflowHeaders,
    inbound_model: &str,
    status: StatusCode,
    err_body: &str,
    gw_headers: HeaderMap,
    started_at: Instant,
) -> Response {
    let (scrubbed_body, redactions) = state.redactor.redact_and_count(err_body);
    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: inbound.workflow_run_id.clone(),
            workflow_scene: inbound.workflow_scene,
            project_classification: inbound.project_classification,
            track_id: track.id.clone(),
            route_trust_level: track.trust_level,
            active_tier: track.tier,
            model: inbound_model.to_string(),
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
        for (name, val) in &gw_headers {
            resp.headers_mut().insert(name, val.clone());
        }
        return resp;
    }

    ApiError {
        status,
        code: "upstream_client_error",
        error_type: "upstream_error",
        message: if scrubbed_body.trim().is_empty() {
            format!("upstream returned HTTP {}", status.as_u16())
        } else {
            scrubbed_body
        },
        headers: gw_headers,
    }
    .into_scrubbed_response(&state.redactor, None)
}

fn record_failed_telemetry(
    state: &ProxyState,
    inbound: &InboundWorkflowHeaders,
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
            workflow_run_id: inbound.workflow_run_id.clone(),
            workflow_scene: inbound.workflow_scene,
            project_classification: inbound.project_classification,
            track_id: fallback_track.map_or_else(|| "none".to_string(), |t| t.id.clone()),
            route_trust_level: fallback_track
                .map_or(gw_core::RouteTrustLevel::Verified3rd, |t| t.trust_level),
            active_tier: fallback_track.map_or(gw_core::ActiveTier::FlagshipMinimal, |t| t.tier),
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

fn select_ordered_tracks<'a>(
    tracks: &'a [TrackConfig],
    inbound_model: &str,
    alias_track_id: Option<&str>,
) -> Vec<&'a TrackConfig> {
    let mut primary_id = alias_track_id.map(str::to_string);
    if primary_id.is_none() {
        if let Some((prefix, _)) = inbound_model.split_once('/') {
            if let Some(found) = tracks
                .iter()
                .find(|t| t.id == prefix || t.provider == prefix)
            {
                primary_id = Some(found.id.clone());
            }
        }
    }

    let mut ordered: Vec<&TrackConfig> = tracks.iter().collect();
    ordered.sort_by(|a, b| {
        let a_primary = primary_id.as_deref() == Some(a.id.as_str());
        let b_primary = primary_id.as_deref() == Some(b.id.as_str());
        b_primary
            .cmp(&a_primary)
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| a.id.cmp(&b.id))
    });
    ordered
}

fn resolve_upstream_model(
    inbound_model: &str,
    alias_match: Option<&gw_core::ModelAliasConfig>,
    track: &TrackConfig,
) -> String {
    if let Some(alias) = alias_match {
        return alias.upstream_model.clone();
    }
    let track_prefix = format!("{}/", track.id);
    if let Some(rest) = inbound_model.strip_prefix(&track_prefix) {
        return rest.to_string();
    }
    let provider_prefix = format!("{}/", track.provider);
    if let Some(rest) = inbound_model.strip_prefix(&provider_prefix) {
        return rest.to_string();
    }
    inbound_model.to_string()
}

fn resolve_baseline_pricing(
    state: &ProxyState,
    track: &TrackConfig,
    inbound_model: &str,
) -> Option<ResolvedModelPricing> {
    let baseline_id = track.baseline_track.as_deref()?;
    let baseline_track = state.config.tracks.iter().find(|t| t.id == baseline_id)?;
    Some(state.pricing_catalog.resolve(
        inbound_model,
        Some(&baseline_track.provider),
        &state.config.model_aliases,
        &state.config.models,
    ))
}

fn apply_ir_updates_back(body: &mut Map<String, Value>, ir: &gw_core::ChatRequestIr) {
    body.insert("model".to_string(), Value::String(ir.model.clone()));
    if let Ok(msgs) = serde_json::to_value(&ir.messages) {
        body.insert("messages".to_string(), msgs);
    }
    body.insert("stream".to_string(), Value::Bool(ir.stream));
    if let Some(ref tools) = ir.tools {
        body.insert("tools".to_string(), Value::Array(tools.clone()));
    }
    if let Some(ref tc) = ir.tool_choice {
        body.insert("tool_choice".to_string(), tc.clone());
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
