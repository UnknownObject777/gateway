use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Json;
use axum::routing::{get, post};
use axum::Router;
use gw_core::{HealthStatus, TelemetrySnapshot};

use crate::api::{
    create_kanban_card_handler, get_archived_blob_handler, list_kanban_cards_handler,
    resolve_kanban_block_handler, transition_kanban_card_handler,
};
use crate::api_governance::{
    approve_bot_proposal_handler, get_bench_latest_handler, get_bots_status_handler,
    get_governance_status_handler, get_governance_traces_handler, list_bot_proposals_handler,
    reject_bot_proposal_handler, run_bench_handler, run_bots_handler,
};
use crate::api_memory::{
    create_blackboard_entry_handler, create_memory_entry_handler, list_blackboard_entries_handler,
    list_memory_entries_handler,
};
use crate::completions::chat_completions_handler;
use crate::console::{console_asset_handler, console_handler};
use crate::m3_handles::apply_oidc_layer;
use crate::models::models_handler;
use crate::ProxyState;

/// Builds the Axum `Router` for `gw-proxy` (`Compute Plane` + Console loopback API).
pub(crate) fn build_router(state: ProxyState) -> Router {
    let base = Router::new()
        .route("/v1/chat/completions", post(chat_completions_handler))
        .route("/v1/models", get(models_handler))
        .route("/healthz", get(healthz_handler))
        .route("/", get(console_handler))
        .route("/console", get(console_handler))
        .route("/console/", get(console_handler))
        .route("/assets/{*path}", get(console_asset_handler))
        .route(
            "/api/kanban/cards",
            get(list_kanban_cards_handler).post(create_kanban_card_handler),
        )
        .route(
            "/api/kanban/cards/{id}/transition",
            post(transition_kanban_card_handler),
        )
        .route(
            "/api/kanban/cards/{id}/resolve-block",
            post(resolve_kanban_block_handler),
        )
        .route("/api/blobs/{blob_id}", get(get_archived_blob_handler))
        .route(
            "/api/memory/entries",
            get(list_memory_entries_handler).post(create_memory_entry_handler),
        )
        .route(
            "/api/blackboard/entries",
            get(list_blackboard_entries_handler).post(create_blackboard_entry_handler),
        )
        .route("/api/bots/status", get(get_bots_status_handler))
        .route("/api/bots/proposals", get(list_bot_proposals_handler))
        .route(
            "/api/bots/proposals/{id}/approve",
            post(approve_bot_proposal_handler),
        )
        .route(
            "/api/bots/proposals/{id}/reject",
            post(reject_bot_proposal_handler),
        )
        .route("/api/bots/run", post(run_bots_handler))
        .route("/api/governance/status", get(get_governance_status_handler))
        .route("/api/governance/traces", get(get_governance_traces_handler))
        .route("/api/bench/latest", get(get_bench_latest_handler))
        .route("/api/bench/run", post(run_bench_handler));

    let oidc_state = state.clone();
    apply_oidc_layer(base.with_state(state), &oidc_state)
}

async fn healthz_handler(
    State(state): State<ProxyState>,
) -> Result<(StatusCode, HeaderMap, Json<serde_json::Value>), StatusCode> {
    let tracks = state.health_registry.snapshot();
    let telemetry = state.telemetry.as_ref().map_or_else(
        || TelemetrySnapshot {
            tracks: tracks.clone(),
            ..TelemetrySnapshot::default()
        },
        gw_core::TelemetrySink::snapshot,
    );

    let mut status = HealthStatus::with_runtime(state.bind_addr.clone(), tracks, telemetry);
    if let Some(first_track) = state.config.tracks.first() {
        status.active_tier = first_track.tier;
        status.route_trust_level = first_track.trust_level;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        "X-Active-Tier",
        HeaderValue::from_static(status.active_tier.as_header_value()),
    );
    headers.insert(
        "X-Route-Trust-Level",
        HeaderValue::from_static(status.route_trust_level.as_header_value()),
    );
    headers.insert(
        "X-Harness-Policy",
        HeaderValue::from_static(status.harness_policy.as_header_value()),
    );

    let serialized =
        serde_json::to_string(&status).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let (scrubbed, redactions) = state.redactor.redact_and_count(&serialized);
    if redactions > 0 {
        if let Some(ref sink) = state.telemetry {
            sink.increment_redactions(redactions);
        }
    }
    let value: serde_json::Value =
        serde_json::from_str(&scrubbed).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((StatusCode::OK, headers, Json(value)))
}
