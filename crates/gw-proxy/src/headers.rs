use axum::http::{HeaderMap, HeaderName, HeaderValue};
use gw_core::{ActiveTier, HarnessPolicy, ProjectClassification, RouteTrustLevel, WorkflowScene};

use crate::error::ApiError;

pub const HEADER_WORKFLOW_RUN_ID: &str = "X-Workflow-Run-Id";
pub const HEADER_WORKFLOW_SCENE: &str = "X-Workflow-Scene";
pub const HEADER_PROJECT_CLASSIFICATION: &str = "X-Project-Classification";
pub const HEADER_WORKTREE_ID: &str = "X-Worktree-Id";
pub const HEADER_LOCAL_DIAGNOSTICS: &str = "X-Local-Diagnostics";

/// Validated inbound `X-Workflow-*` and `X-Project-Classification` context.
#[derive(Debug, Clone)]
pub(crate) struct InboundWorkflowHeaders {
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub project_classification: ProjectClassification,
    pub worktree_id: Option<String>,
    pub local_diagnostics: Option<String>,
}

impl InboundWorkflowHeaders {
    /// Parses inbound headers using strict fail-closed validation.
    ///
    /// - Omitted `X-Workflow-Scene` defaults to `refactor`.
    /// - Omitted `X-Project-Classification` defaults to `internal_L2`.
    /// - Any present invalid or non-UTF-8 value fails with `400 Bad Request`.
    pub fn parse(headers: &HeaderMap) -> Result<Self, ApiError> {
        let workflow_scene = match headers.get(HEADER_WORKFLOW_SCENE) {
            None => WorkflowScene::Refactor,
            Some(raw) => {
                let text = raw.to_str().map_err(|_| {
                    ApiError::bad_request(
                        "invalid_workflow_scene",
                        "X-Workflow-Scene header must be valid UTF-8",
                    )
                })?;
                WorkflowScene::parse_header(text).map_err(|err| {
                    ApiError::bad_request("invalid_workflow_scene", err.to_string())
                })?
            }
        };

        let project_classification = match headers.get(HEADER_PROJECT_CLASSIFICATION) {
            None => ProjectClassification::InternalL2,
            Some(raw) => {
                let text = raw.to_str().map_err(|_| {
                    ApiError::bad_request(
                        "invalid_project_classification",
                        "X-Project-Classification header must be valid UTF-8",
                    )
                })?;
                ProjectClassification::parse_header(text).map_err(|err| {
                    ApiError::bad_request("invalid_project_classification", err.to_string())
                })?
            }
        };

        let workflow_run_id = optional_header_string(headers, HEADER_WORKFLOW_RUN_ID)?;
        let worktree_id = optional_header_string(headers, HEADER_WORKTREE_ID)?;
        let local_diagnostics = optional_header_string(headers, HEADER_LOCAL_DIAGNOSTICS)?;

        Ok(Self {
            workflow_run_id,
            workflow_scene,
            project_classification,
            worktree_id,
            local_diagnostics,
        })
    }

    pub const fn harness_policy(&self) -> HarnessPolicy {
        self.workflow_scene.harness_policy()
    }
}

fn optional_header_string(headers: &HeaderMap, name: &str) -> Result<Option<String>, ApiError> {
    let Some(raw) = headers.get(name) else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| {
        ApiError::bad_request(
            "invalid_header_encoding",
            format!("{name} header must be valid UTF-8"),
        )
    })?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

/// Builds the canonical outbound `X-Harness-Policy`, `X-Active-Tier`, and `X-Route-Trust-Level` headers.
pub(crate) fn build_gateway_response_headers(
    policy: HarnessPolicy,
    tier: ActiveTier,
    trust_level: RouteTrustLevel,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("x-harness-policy"),
        HeaderValue::from_static(policy.as_header_value()),
    );
    headers.insert(
        HeaderName::from_static("x-active-tier"),
        HeaderValue::from_static(tier.as_header_value()),
    );
    headers.insert(
        HeaderName::from_static("x-route-trust-level"),
        HeaderValue::from_static(trust_level.as_header_value()),
    );
    headers
}
