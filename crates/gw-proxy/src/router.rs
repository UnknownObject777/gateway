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
use crate::completions::chat_completions_handler;
use crate::console::{console_asset_handler, console_handler};
use crate::models::models_handler;
use crate::ProxyState;

/// Builds the Axum `Router` for `gw-proxy` (`Compute Plane` + Console loopback API).
pub(crate) fn build_router(state: ProxyState) -> Router {
    Router::new()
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
        .with_state(state)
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
