use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_memory::{
    BlackboardQuery, MemoryBackend, MemoryError, MemoryKind, MemorySearchQuery,
    PostBlackboardInput, RecordMemoryInput, SluiceWatermark,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::scrubbed_json_response;
use crate::error::ApiError;
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

const DEFAULT_API_MEMORY_LIMIT: usize = 50;
const MAX_API_MEMORY_LIMIT: usize = 200;
const DEFAULT_API_BLACKBOARD_TTL_MS: i64 = 3_600_000;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListMemoriesQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub classification: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub include_stale: Option<bool>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateMemoryRequest {
    pub title: String,
    #[serde(default)]
    pub trigger_condition: String,
    pub recommended_fix: String,
    #[serde(default)]
    pub classification: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub error_pattern: Option<String>,
    #[serde(default)]
    pub negative_snippet: Option<String>,
    #[serde(default)]
    pub positive_snippet: Option<String>,
    #[serde(default)]
    pub anchor_paths: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListBlackboardQuery {
    #[serde(default)]
    pub classification: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateBlackboardRequest {
    pub worktree_id: String,
    pub summary: String,
    #[serde(default)]
    pub classification: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub affected_paths: Option<Vec<String>>,
    #[serde(default)]
    pub ttl_ms: Option<i64>,
}

pub(crate) async fn list_memory_entries_handler(
    State(state): State<ProxyState>,
    Query(query): Query<ListMemoriesQuery>,
) -> Response {
    match handle_list_memory_entries(&state, query).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_list_memory_entries(
    state: &ProxyState,
    query: ListMemoriesQuery,
) -> Result<Response, ApiError> {
    let memory = require_memory(state)?;
    let parsed_cls = parse_optional_cls(query.classification.as_deref())?;
    let parsed_kind = parse_optional_kind(query.kind.as_deref())?;
    let parsed_scene = parse_optional_scene(query.scene.as_deref())?;
    let limit = match query.limit {
        Some(0) => {
            return Err(ApiError::bad_request(
                "invalid_argument",
                "limit must be >= 1",
            ));
        }
        Some(n) => n.min(MAX_API_MEMORY_LIMIT),
        None => DEFAULT_API_MEMORY_LIMIT,
    };

    let watermark = SluiceWatermark::new(
        parsed_cls.unwrap_or(ProjectClassification::SecretL3),
        RouteTrustLevel::IntranetPrivate,
    );
    let q_str = query
        .q
        .as_deref()
        .map_or_default(|s| state.redactor.redact(s));
    let now_ms = unix_epoch_ms_i64();

    let entries = memory
        .search_memories(MemorySearchQuery {
            watermark,
            query: q_str,
            project_id: None,
            kinds: parsed_kind.map(|k| vec![k]),
            scene: parsed_scene,
            include_stale: query.include_stale.unwrap_or(false),
            limit,
        })
        .await
        .map_err(map_memory_error)?;
    let mem_stats = memory.stats(now_ms).await.map_err(map_memory_error)?;

    scrubbed_json_response(
        state,
        StatusCode::OK,
        &json!({
            "entries": entries,
            "stats": mem_stats,
        }),
    )
}

pub(crate) async fn create_memory_entry_handler(
    State(state): State<ProxyState>,
    body: Bytes,
) -> Response {
    match handle_create_memory_entry(&state, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_create_memory_entry(state: &ProxyState, body: &[u8]) -> Result<Response, ApiError> {
    let memory = require_memory(state)?;
    let req: CreateMemoryRequest = serde_json::from_slice(body).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid memory payload: {err}"))
    })?;

    let classification = parse_optional_cls(req.classification.as_deref())?
        .unwrap_or(ProjectClassification::InternalL2);
    let kind = parse_optional_kind(req.kind.as_deref())?.unwrap_or(MemoryKind::Pitfall);
    let scene = parse_optional_scene(req.scene.as_deref())?;

    let record = memory
        .record_memory(RecordMemoryInput {
            id: None,
            project_id: "default".to_string(),
            classification,
            kind,
            scene,
            title: state.redactor.redact(&req.title),
            trigger_condition: state.redactor.redact(&req.trigger_condition),
            error_pattern: req
                .error_pattern
                .as_deref()
                .map_or_else(String::new, |s| state.redactor.redact(s)),
            recommended_fix: state.redactor.redact(&req.recommended_fix),
            negative_snippet: req
                .negative_snippet
                .as_deref()
                .map(|s| state.redactor.redact(s)),
            positive_snippet: req
                .positive_snippet
                .as_deref()
                .map(|s| state.redactor.redact(s)),
            anchor_paths: req
                .anchor_paths
                .unwrap_or_default()
                .into_iter()
                .map(|p| state.redactor.redact(&p))
                .collect(),
            now_ms: unix_epoch_ms_i64(),
        })
        .await
        .map_err(map_memory_error)?;

    scrubbed_json_response(state, StatusCode::OK, &record)
}

pub(crate) async fn list_blackboard_entries_handler(
    State(state): State<ProxyState>,
    Query(query): Query<ListBlackboardQuery>,
) -> Response {
    match handle_list_blackboard_entries(&state, query).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_list_blackboard_entries(
    state: &ProxyState,
    query: ListBlackboardQuery,
) -> Result<Response, ApiError> {
    let memory = require_memory(state)?;
    let parsed_cls = parse_optional_cls(query.classification.as_deref())?;
    let watermark = SluiceWatermark::new(
        parsed_cls.unwrap_or(ProjectClassification::SecretL3),
        RouteTrustLevel::IntranetPrivate,
    );
    let batch_id = query
        .batch_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| state.redactor.redact(s));

    let entries = memory
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id,
            exclude_worktree_id: None,
            include_archived: query.include_archived.unwrap_or(false),
            now_ms: unix_epoch_ms_i64(),
        })
        .await
        .map_err(map_memory_error)?;

    scrubbed_json_response(state, StatusCode::OK, &json!({ "entries": entries }))
}

pub(crate) async fn create_blackboard_entry_handler(
    State(state): State<ProxyState>,
    body: Bytes,
) -> Response {
    match handle_create_blackboard_entry(&state, &body).await {
        Ok(resp) => resp,
        Err(err) => err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

async fn handle_create_blackboard_entry(
    state: &ProxyState,
    body: &[u8],
) -> Result<Response, ApiError> {
    let memory = require_memory(state)?;
    let req: CreateBlackboardRequest = serde_json::from_slice(body).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid blackboard payload: {err}"))
    })?;

    let classification = parse_optional_cls(req.classification.as_deref())?
        .unwrap_or(ProjectClassification::InternalL2);
    let ttl_ms = req.ttl_ms.unwrap_or(DEFAULT_API_BLACKBOARD_TTL_MS);
    if ttl_ms <= 0 {
        return Err(ApiError::bad_request(
            "invalid_argument",
            "ttl_ms must be > 0",
        ));
    }
    let batch_id = req
        .batch_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| "default".to_string(), |s| state.redactor.redact(s));

    let entry = memory
        .post_blackboard(PostBlackboardInput {
            id: None,
            batch_id,
            worktree_id: state.redactor.redact(&req.worktree_id),
            branch_name: req.branch_name.as_deref().map(|s| state.redactor.redact(s)),
            classification,
            summary: state.redactor.redact(&req.summary),
            affected_paths: req
                .affected_paths
                .unwrap_or_default()
                .into_iter()
                .map(|p| state.redactor.redact(&p))
                .collect(),
            ttl_ms,
            now_ms: unix_epoch_ms_i64(),
        })
        .await
        .map_err(map_memory_error)?;

    scrubbed_json_response(state, StatusCode::OK, &entry)
}

fn require_memory(state: &ProxyState) -> Result<&std::sync::Arc<dyn MemoryBackend>, ApiError> {
    state.memory.as_ref().ok_or_else(|| {
        ApiError::service_unavailable(
            "memory_backend_unavailable",
            "MemoryBackend is not attached",
        )
    })
}

fn parse_optional_cls(raw: Option<&str>) -> Result<Option<ProjectClassification>, ApiError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    ProjectClassification::parse_header(trimmed)
        .map(Some)
        .map_err(|err| ApiError::bad_request("invalid_argument", err.to_string()))
}

fn parse_optional_kind(raw: Option<&str>) -> Result<Option<MemoryKind>, ApiError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    MemoryKind::parse_str(trimmed)
        .map(Some)
        .map_err(|err| ApiError::bad_request("invalid_argument", err.to_string()))
}

fn parse_optional_scene(raw: Option<&str>) -> Result<Option<WorkflowScene>, ApiError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    WorkflowScene::parse_header(trimmed)
        .map(Some)
        .map_err(|err| ApiError::bad_request("invalid_argument", err.to_string()))
}

fn map_memory_error(err: MemoryError) -> ApiError {
    match err {
        MemoryError::Validation(msg) => ApiError::bad_request("invalid_argument", msg),
        other => ApiError::internal(other.to_string()),
    }
}
