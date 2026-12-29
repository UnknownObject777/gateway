use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use gw_bots::{BotError, BotKind, ProposalStatus};
use gw_enterprise::OtelTracesSnapshot;
use serde::Deserialize;
use serde_json::json;

use crate::api::scrubbed_json_response;
use crate::error::ApiError;
use crate::m3_handles::BotsProxyHandle;
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListProposalsQuery {
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RejectProposalRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RunBotsRequest {
    #[serde(default)]
    pub bot: Option<String>,
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RunBenchRequest {
    #[serde(default)]
    pub suite: Option<String>,
}

pub(crate) async fn get_bots_status_handler(State(state): State<ProxyState>) -> Response {
    match handle_get_bots_status(&state).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_get_bots_status(state: &ProxyState) -> Result<Response, ApiError> {
    let bots = require_bots(state)?.clone();
    let now_ms = bots.activity_tracker.now_ms_i64();
    let queued_events = bots
        .event_bus
        .queued_events()
        .saturating_add(bots.runtime.staged_events_len());
    let runtime = bots.runtime;

    let snap = tokio::task::spawn_blocking(move || runtime.status_snapshot(now_ms))
        .await
        .map_err(|err| ApiError::internal(format!("bots status task failed: {err}")))?
        .map_err(map_bot_error)?;

    scrubbed_json_response(
        state,
        StatusCode::OK,
        &json!({
            "enabled": state.config.bots.enabled,
            "queued_events": queued_events,
            "dropped_events": snap.dropped_events,
            "inflight_requests": snap.inflight_requests,
            "last_active_ms": snap.last_active_ms,
            "can_scavenge": snap.can_scavenge,
            "pending_proposals": snap.pending_proposals,
            "recent_runs": snap.recent_runs,
            "latest_morning_brief": snap.latest_morning_brief,
        }),
    )
}

pub(crate) async fn list_bot_proposals_handler(
    State(state): State<ProxyState>,
    Query(query): Query<ListProposalsQuery>,
) -> Response {
    match handle_list_bot_proposals(&state, query).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_list_bot_proposals(
    state: &ProxyState,
    query: ListProposalsQuery,
) -> Result<Response, ApiError> {
    let bots = require_bots(state)?;
    let parsed_status = match query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => Some(
            ProposalStatus::parse_str(raw)
                .map_err(|err| ApiError::bad_request("invalid_argument", err.to_string()))?,
        ),
    };
    let store = bots.proposal_store.clone();
    let proposals = tokio::task::spawn_blocking(move || store.list_proposals(parsed_status))
        .await
        .map_err(|err| ApiError::internal(format!("list proposals task failed: {err}")))?
        .map_err(map_bot_error)?;

    scrubbed_json_response(state, StatusCode::OK, &json!({ "proposals": proposals }))
}

pub(crate) async fn approve_bot_proposal_handler(
    State(state): State<ProxyState>,
    Path(proposal_id): Path<String>,
) -> Response {
    match handle_approve_bot_proposal(&state, proposal_id).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_approve_bot_proposal(
    state: &ProxyState,
    proposal_id: String,
) -> Result<Response, ApiError> {
    let bots = require_bots(state)?;
    let store = bots.proposal_store.clone();
    let now_ms = bots.activity_tracker.now_ms_i64();
    let proposal =
        tokio::task::spawn_blocking(move || store.approve_proposal(&proposal_id, now_ms))
            .await
            .map_err(|err| ApiError::internal(format!("approve proposal task failed: {err}")))?
            .map_err(map_bot_error)?;

    scrubbed_json_response(state, StatusCode::OK, &json!({ "proposal": proposal }))
}

pub(crate) async fn reject_bot_proposal_handler(
    State(state): State<ProxyState>,
    Path(proposal_id): Path<String>,
    body: Bytes,
) -> Response {
    match handle_reject_bot_proposal(&state, proposal_id, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_reject_bot_proposal(
    state: &ProxyState,
    proposal_id: String,
    body: &[u8],
) -> Result<Response, ApiError> {
    let bots = require_bots(state)?;
    let req: RejectProposalRequest = if body.iter().all(u8::is_ascii_whitespace) {
        RejectProposalRequest::default()
    } else {
        serde_json::from_slice(body).map_err(|err| {
            ApiError::bad_request("invalid_json", format!("invalid reject payload: {err}"))
        })?
    };

    let store = bots.proposal_store.clone();
    let now_ms = bots.activity_tracker.now_ms_i64();
    let reason = req.reason.map(|r| state.redactor.redact(&r));
    let proposal = tokio::task::spawn_blocking(move || {
        store.reject_proposal(&proposal_id, reason.as_deref(), now_ms)
    })
    .await
    .map_err(|err| ApiError::internal(format!("reject proposal task failed: {err}")))?
    .map_err(map_bot_error)?;

    scrubbed_json_response(state, StatusCode::OK, &json!({ "proposal": proposal }))
}

pub(crate) async fn run_bots_handler(State(state): State<ProxyState>, body: Bytes) -> Response {
    match handle_run_bots(&state, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_run_bots(state: &ProxyState, body: &[u8]) -> Result<Response, ApiError> {
    let bots = require_bots(state)?;
    let req: RunBotsRequest = if body.iter().all(u8::is_ascii_whitespace) {
        RunBotsRequest::default()
    } else {
        serde_json::from_slice(body).map_err(|err| {
            ApiError::bad_request("invalid_json", format!("invalid bots run payload: {err}"))
        })?
    };

    let filter = match req.bot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => None,
        Some(raw) => Some(
            BotKind::parse_str(raw)
                .map_err(|err| ApiError::bad_request("invalid_argument", err.to_string()))?,
        ),
    };
    let force = req.force.unwrap_or(true);
    let now_ms = bots.activity_tracker.now_ms_i64();
    let report = bots
        .runtime
        .run_cycle(filter, force, now_ms)
        .await
        .map_err(map_bot_error)?;

    scrubbed_json_response(state, StatusCode::OK, &report)
}

pub(crate) async fn get_governance_status_handler(State(state): State<ProxyState>) -> Response {
    match handle_get_governance_status(&state).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_get_governance_status(state: &ProxyState) -> Result<Response, ApiError> {
    let ent_cfg = &state.config.enterprise;
    let enterprise_enabled = ent_cfg.enabled;
    let oidc_enabled = enterprise_enabled && ent_cfg.oidc.enabled;
    let casbin_enabled = enterprise_enabled && ent_cfg.casbin.enabled;
    let pseudonymization_enabled = enterprise_enabled && ent_cfg.pseudonymization.enabled;
    let otel_enabled = enterprise_enabled && ent_cfg.otel.enabled;

    let (pseudonym_pattern_count, approved_dynamic_rules_count) = if enterprise_enabled {
        state.enterprise.pseudonymizer.as_ref().map_or((0, 0), |p| {
            (p.pattern_count(), p.approved_dynamic_rules_count())
        })
    } else {
        (0, 0)
    };

    let quotas: Vec<serde_json::Value> = if casbin_enabled {
        if let Some(ref ledger) = state.enterprise.quota_ledger {
            ledger
                .snapshot(unix_epoch_ms_i64())
                .await
                .map_err(|err| ApiError::internal(err.to_string()))?
                .into_iter()
                .map(|q| {
                    let max_tokens = (q.max_tokens != u64::MAX).then_some(q.max_tokens);
                    #[allow(clippy::float_cmp)]
                    let max_cost_usd = (q.max_cost_usd != f64::MAX).then_some(q.max_cost_usd);
                    json!({
                        "role": q.role,
                        "classification": q.classification,
                        "scene": q.scene,
                        "window_seconds": q.window_seconds,
                        "max_tokens": max_tokens,
                        "used_tokens": q.used_tokens,
                        "max_cost_usd": max_cost_usd,
                        "used_cost_usd": q.used_cost_usd,
                    })
                })
                .collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    scrubbed_json_response(
        state,
        StatusCode::OK,
        &json!({
            "enterprise_enabled": enterprise_enabled,
            "oidc_enabled": oidc_enabled,
            "casbin_enabled": casbin_enabled,
            "pseudonymization_enabled": pseudonymization_enabled,
            "otel_enabled": otel_enabled,
            "default_role": ent_cfg.casbin.default_role,
            "pseudonym_pattern_count": pseudonym_pattern_count,
            "approved_dynamic_rules_count": approved_dynamic_rules_count,
            "quotas": quotas,
        }),
    )
}

pub(crate) async fn get_governance_traces_handler(State(state): State<ProxyState>) -> Response {
    match handle_get_governance_traces(&state) {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

fn handle_get_governance_traces(state: &ProxyState) -> Result<Response, ApiError> {
    let ent_cfg = &state.config.enterprise;
    let snap = if ent_cfg.enabled && ent_cfg.otel.enabled {
        state
            .enterprise
            .otel_tracer
            .as_ref()
            .map_or_else(OtelTracesSnapshot::default, |t| t.snapshot())
    } else {
        OtelTracesSnapshot::default()
    };
    scrubbed_json_response(state, StatusCode::OK, &snap)
}

pub(crate) async fn get_bench_latest_handler(State(state): State<ProxyState>) -> Response {
    let available = state.bench_runner.is_some();
    let report = state
        .bench_runner
        .as_ref()
        .and_then(|hook| hook.latest_report());
    match scrubbed_json_response(
        &state,
        StatusCode::OK,
        &json!({
            "available": available,
            "report": report,
        }),
    ) {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

pub(crate) async fn run_bench_handler(State(state): State<ProxyState>, body: Bytes) -> Response {
    match handle_run_bench(&state, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_run_bench(state: &ProxyState, body: &[u8]) -> Result<Response, ApiError> {
    let hook = state.bench_runner.as_ref().ok_or_else(|| {
        ApiError::service_unavailable(
            "bench_runner_unavailable",
            "BenchRunnerHook is not attached",
        )
    })?;
    let req: RunBenchRequest = if body.iter().all(u8::is_ascii_whitespace) {
        RunBenchRequest::default()
    } else {
        serde_json::from_slice(body).map_err(|err| {
            ApiError::bad_request("invalid_json", format!("invalid bench run payload: {err}"))
        })?
    };
    let suite = req
        .suite
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let report = hook.run_suite(suite).await.map_err(ApiError::internal)?;
    scrubbed_json_response(state, StatusCode::OK, &json!({ "report": report }))
}

fn require_bots(state: &ProxyState) -> Result<&BotsProxyHandle, ApiError> {
    state.bots.as_ref().ok_or_else(|| {
        ApiError::service_unavailable(
            "bots_runtime_unavailable",
            "Scavenger Bot runtime is not attached",
        )
    })
}

fn map_bot_error(err: BotError) -> ApiError {
    match err {
        BotError::ProposalNotFound(id) => {
            ApiError::not_found("proposal_not_found", format!("proposal '{id}' not found"))
        }
        BotError::ProposalNotPending { id, status } => ApiError::conflict(
            "proposal_not_pending",
            format!("proposal '{id}' is already '{status}'"),
        ),
        BotError::InvalidInput(msg) | BotError::ConfinementViolation(msg) => {
            ApiError::bad_request("invalid_argument", msg)
        }
        BotError::Storage(msg)
        | BotError::SinkFailed(msg)
        | BotError::Transport(msg)
        | BotError::Serialization(msg) => ApiError::internal(msg),
    }
}
