use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use gw_bots::GatewayRuntimeEvent;
use gw_guards::GuardError;
use gw_memory::DistillationEvent;
use gw_workflow::{
    CreateCardInput, KanbanColumn, KanbanError, KanbanStore, LeaseError, MoveCardInput,
    ResolveBlockInput,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::ApiError;
use crate::ProxyState;

#[derive(Debug, Deserialize)]
pub(crate) struct TransitionCardRequest {
    pub target_column: KanbanColumn,
    #[serde(default)]
    pub review_rejected: bool,
    #[serde(default)]
    pub origin_model_family: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResolveBlockRequest {
    #[serde(default)]
    pub selected_choice_id: Option<String>,
    #[serde(default)]
    pub freeform_answer: Option<String>,
    #[serde(default)]
    pub target_column: Option<KanbanColumn>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BlobQuery {
    #[serde(default)]
    pub start_line: Option<usize>,
    #[serde(default)]
    pub end_line: Option<usize>,
}

pub(crate) async fn list_kanban_cards_handler(State(state): State<ProxyState>) -> Response {
    match handle_list_kanban_cards(&state).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_list_kanban_cards(state: &ProxyState) -> Result<Response, ApiError> {
    let store = state.kanban.clone().ok_or_else(|| {
        ApiError::service_unavailable(
            "kanban_store_unavailable",
            "Thin Kanban store is not attached",
        )
    })?;

    let snapshot =
        tokio::task::spawn_blocking(move || store.board_snapshot(KanbanStore::current_time_ms()))
            .await
            .map_err(|err| ApiError::internal(format!("kanban snapshot task failed: {err}")))?
            .map_err(map_kanban_error)?;

    let scrubbed = snapshot.scrubbed(&state.redactor);
    scrubbed_json_response(state, StatusCode::OK, &scrubbed)
}

pub(crate) async fn create_kanban_card_handler(
    State(state): State<ProxyState>,
    body: Bytes,
) -> Response {
    match handle_create_kanban_card(&state, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_create_kanban_card(state: &ProxyState, body: &[u8]) -> Result<Response, ApiError> {
    let store = state.kanban.clone().ok_or_else(|| {
        ApiError::service_unavailable(
            "kanban_store_unavailable",
            "Thin Kanban store is not attached",
        )
    })?;
    let input: CreateCardInput = serde_json::from_slice(body).map_err(|err| {
        ApiError::bad_request(
            "invalid_json",
            format!("invalid create card payload: {err}"),
        )
    })?;

    let card = tokio::task::spawn_blocking(move || {
        store.create_card(input, KanbanStore::current_time_ms())
    })
    .await
    .map_err(|err| ApiError::internal(format!("kanban create task failed: {err}")))?
    .map_err(map_kanban_error)?;

    let scrubbed = card.scrubbed(&state.redactor);
    scrubbed_json_response(state, StatusCode::CREATED, &scrubbed)
}

pub(crate) async fn transition_kanban_card_handler(
    State(state): State<ProxyState>,
    Path(card_id): Path<String>,
    body: Bytes,
) -> Response {
    match handle_transition_kanban_card(&state, card_id, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_transition_kanban_card(
    state: &ProxyState,
    card_id: String,
    body: &[u8],
) -> Result<Response, ApiError> {
    let store = state.kanban.clone().ok_or_else(|| {
        ApiError::service_unavailable(
            "kanban_store_unavailable",
            "Thin Kanban store is not attached",
        )
    })?;
    let req: TransitionCardRequest = serde_json::from_slice(body).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid transition payload: {err}"))
    })?;

    let was_review_rejected = req.review_rejected;
    let raw_reason = req.reason.clone();
    let input = MoveCardInput {
        card_id,
        target_column: req.target_column,
        lease_token: None,
        origin_model_family: req.origin_model_family,
        review_rejected: was_review_rejected,
        reason: req.reason,
        operator_override: true,
    };

    let (card, prev_wt) = tokio::task::spawn_blocking(move || {
        let now = KanbanStore::current_time_ms();
        let prev_wt = store
            .get_card(&input.card_id, now)
            .ok()
            .and_then(|c| c.lease_worktree_id);
        store.move_card(input, now).map(|c| (c, prev_wt))
    })
    .await
    .map_err(|err| ApiError::internal(format!("kanban transition task failed: {err}")))?
    .map_err(map_kanban_error)?;

    if matches!(card.column_state, KanbanColumn::Ready | KanbanColumn::Done) {
        state.thrashing_tracker.reset_run(Some(&card.id));
    }

    if was_review_rejected {
        let reason = state
            .redactor
            .redact(raw_reason.as_deref().unwrap_or("AI review rejected"));
        if let Some(ref bots) = state.bots {
            bots.event_bus
                .publish_non_blocking(GatewayRuntimeEvent::KanbanReviewRejected {
                    card_id: card.id.clone(),
                    classification: card.classification,
                    rejection_count: card.review_rejections,
                    reason: reason.clone(),
                });
        }
        if let Some(ref worker) = state.sleep_worker {
            let _ = worker.enqueue_non_blocking(DistillationEvent::ReviewRejected {
                project_id: "default".to_string(),
                classification: card.classification,
                scene: Some(card.scene),
                card_title: state.redactor.redact(&card.title),
                rejection_reason: reason.clone(),
                recommended_fix: reason,
                anchor_paths: Vec::new(),
                rejected_at_ms: card.updated_at_ms,
            });
        }
    } else if card.column_state == KanbanColumn::Done {
        let wt = state.redactor.redact(
            prev_wt
                .as_deref()
                .or(card.lease_worktree_id.as_deref())
                .unwrap_or("default"),
        );
        if let Some(ref bots) = state.bots {
            bots.event_bus
                .publish_non_blocking(GatewayRuntimeEvent::KanbanCardCompleted {
                    card_id: card.id.clone(),
                    worktree_id: wt,
                    branch_name: None,
                    batch_id: "default".to_string(),
                    classification: card.classification,
                });
        }
        if let Some(ref worker) = state.sleep_worker {
            let resolution = raw_reason
                .as_deref()
                .map(|s| state.redactor.redact(s))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| state.redactor.redact(&card.title));
            let _ = worker.enqueue_non_blocking(DistillationEvent::CardCompleted {
                project_id: "default".to_string(),
                classification: card.classification,
                scene: Some(card.scene),
                card_title: state.redactor.redact(&card.title),
                resolution_summary: resolution,
                pitfall_notes: None,
                anchor_paths: Vec::new(),
                completed_at_ms: card.updated_at_ms,
            });
        }
    }

    let scrubbed = card.scrubbed(&state.redactor);
    scrubbed_json_response(state, StatusCode::OK, &scrubbed)
}

pub(crate) async fn resolve_kanban_block_handler(
    State(state): State<ProxyState>,
    Path(card_id): Path<String>,
    body: Bytes,
) -> Response {
    match handle_resolve_kanban_block(&state, card_id, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_resolve_kanban_block(
    state: &ProxyState,
    card_id: String,
    body: &[u8],
) -> Result<Response, ApiError> {
    let store = state.kanban.clone().ok_or_else(|| {
        ApiError::service_unavailable(
            "kanban_store_unavailable",
            "Thin Kanban store is not attached",
        )
    })?;
    let req: ResolveBlockRequest = serde_json::from_slice(body).map_err(|err| {
        ApiError::bad_request(
            "invalid_json",
            format!("invalid resolve-block payload: {err}"),
        )
    })?;

    let reset_and_retry = req.selected_choice_id.as_deref() == Some("reset_and_retry");
    let input = ResolveBlockInput {
        card_id,
        selected_choice_id: req.selected_choice_id,
        freeform_answer: req.freeform_answer,
        target_column: req.target_column,
    };

    let card = tokio::task::spawn_blocking(move || {
        store.resolve_block(input, KanbanStore::current_time_ms())
    })
    .await
    .map_err(|err| ApiError::internal(format!("kanban resolve-block task failed: {err}")))?
    .map_err(map_kanban_error)?;

    if reset_and_retry
        || matches!(
            card.column_state,
            KanbanColumn::Ready | KanbanColumn::InProgress | KanbanColumn::Done
        )
    {
        state.thrashing_tracker.reset_run(Some(&card.id));
    }

    let scrubbed = card.scrubbed(&state.redactor);
    scrubbed_json_response(state, StatusCode::OK, &scrubbed)
}

pub(crate) async fn get_archived_blob_handler(
    State(state): State<ProxyState>,
    Path(blob_id): Path<String>,
    Query(query): Query<BlobQuery>,
) -> Response {
    match handle_get_archived_blob(&state, blob_id, query).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_get_archived_blob(
    state: &ProxyState,
    blob_id: String,
    query: BlobQuery,
) -> Result<Response, ApiError> {
    let archive = state.log_archive.clone().ok_or_else(|| {
        ApiError::service_unavailable(
            "log_archive_unavailable",
            "Log archive store is not attached",
        )
    })?;
    let start_line = query.start_line.unwrap_or(1);
    let end_line = query
        .end_line
        .unwrap_or_else(|| start_line.saturating_add(199));
    let redactor = Arc::clone(&state.redactor);

    let page = tokio::task::spawn_blocking(move || {
        archive.inspect_log(&blob_id, start_line, end_line, &redactor)
    })
    .await
    .map_err(|err| ApiError::internal(format!("log archive inspect task failed: {err}")))?
    .map_err(map_guard_error)?;

    scrubbed_json_response(state, StatusCode::OK, &page)
}

pub(crate) fn scrubbed_json_response<T: Serialize>(
    state: &ProxyState,
    status: StatusCode,
    payload: &T,
) -> Result<Response, ApiError> {
    let raw = serde_json::to_string(payload).map_err(|err| ApiError::internal(err.to_string()))?;
    let (scrubbed, count) = state.redactor.redact_and_count(&raw);
    if count > 0 {
        if let Some(ref sink) = state.telemetry {
            sink.increment_redactions(count);
        }
    }
    let parsed: Value =
        serde_json::from_str(&scrubbed).map_err(|err| ApiError::internal(err.to_string()))?;
    Ok((status, Json(parsed)).into_response())
}

fn map_kanban_error(err: KanbanError) -> ApiError {
    match err {
        KanbanError::InvalidInput(msg) => ApiError::bad_request("invalid_input", msg),
        KanbanError::SelfDependency(id) => ApiError::bad_request(
            "self_dependency",
            format!("card '{id}' cannot depend on itself"),
        ),
        KanbanError::UnknownDependency(id) => ApiError::bad_request(
            "unknown_dependency",
            format!("unknown dependency card id '{id}'"),
        ),
        KanbanError::CycleDetected(id) => ApiError::bad_request(
            "dependency_cycle",
            format!("dependency cycle detected involving '{id}'"),
        ),
        KanbanError::NotFound(id) => {
            ApiError::not_found("card_not_found", format!("card '{id}' not found"))
        }
        KanbanError::DuplicateCard(id) => {
            ApiError::conflict("duplicate_card", format!("card '{id}' already exists"))
        }
        KanbanError::TerminalState(id) => ApiError::conflict(
            "terminal_state",
            format!("card '{id}' is in terminal state 'done'"),
        ),
        KanbanError::IllegalTransition { from, to } => ApiError::conflict(
            "illegal_transition",
            format!("illegal kanban transition from '{from}' to '{to}'"),
        ),
        KanbanError::ActiveBlocker(id) => ApiError::conflict(
            "active_blocker",
            format!("card '{id}' has an unresolved ask blocker"),
        ),
        KanbanError::DependencyBlocked(id) => ApiError::conflict(
            "dependency_blocked",
            format!("card '{id}' is blocked on incomplete dependencies"),
        ),
        KanbanError::ActiveLeaseExists(id) => ApiError::conflict(
            "active_lease_exists",
            format!("card '{id}' already holds an active lease"),
        ),
        KanbanError::LeaseRequired => ApiError::unauthorized(
            "lease_required",
            "lease_token is required for this transition",
        ),
        KanbanError::Lease(lease_err) => match lease_err {
            LeaseError::Invalid => {
                ApiError::unauthorized("card_lease_invalid", lease_err.to_string())
            }
            LeaseError::Revoked => ApiError::forbidden("card_lease_revoked", lease_err.to_string()),
            LeaseError::Expired => ApiError::forbidden("card_lease_expired", lease_err.to_string()),
            LeaseError::CardMismatch { .. } => {
                ApiError::forbidden("card_lease_mismatch", lease_err.to_string())
            }
            LeaseError::Storage(msg) => ApiError::internal(msg),
        },
        KanbanError::HeterogeneousReviewUnavailable { origin_family } => ApiError::conflict(
            "heterogeneous_review_unavailable",
            format!("no healthy candidate differs from origin family '{origin_family}'"),
        ),
        KanbanError::Storage(msg) | KanbanError::Serialization(msg) => ApiError::internal(msg),
    }
}

fn map_guard_error(err: GuardError) -> ApiError {
    match err {
        GuardError::NotFound(id) => {
            ApiError::not_found("blob_not_found", format!("archived blob '{id}' not found"))
        }
        GuardError::InvalidRange {
            start_line,
            end_line,
            reason,
        } => ApiError::bad_request(
            "invalid_line_range",
            format!("invalid line range {start_line}..={end_line}: {reason}"),
        ),
        GuardError::InvalidPolicy(msg) => ApiError::bad_request("invalid_policy", msg),
        GuardError::Storage(msg) => ApiError::internal(msg),
        GuardError::Io(err) => ApiError::internal(err.to_string()),
    }
}
