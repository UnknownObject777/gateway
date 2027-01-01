use axum::http::{HeaderMap, HeaderName, HeaderValue};
use gw_compiler::TargetShell;
use gw_core::{ActiveTier, HarnessPolicy, ProjectClassification, RouteTrustLevel, WorkflowScene};

use crate::error::ApiError;

pub const HEADER_WORKFLOW_RUN_ID: &str = "X-Workflow-Run-Id";
pub const HEADER_WORKFLOW_SCENE: &str = "X-Workflow-Scene";
pub const HEADER_PROJECT_CLASSIFICATION: &str = "X-Project-Classification";
pub const HEADER_WORKTREE_ID: &str = "X-Worktree-Id";
pub const HEADER_LOCAL_DIAGNOSTICS: &str = "X-Local-Diagnostics";
pub const HEADER_ORIGIN_MODEL: &str = "X-Origin-Model";
pub const HEADER_CARD_LEASE: &str = "X-Card-Lease";
pub const HEADER_DROPPED_PARAMS: HeaderName = HeaderName::from_static("x-gateway-dropped-params");
pub const HEADER_TARGET_SHELL: &str = "X-Target-Shell";

/// Validated inbound `X-Workflow-*`, `X-Project-Classification`, `X-Card-Lease`, `X-Origin-Model`,
/// and `X-Target-Shell` context.
#[derive(Debug, Clone)]
pub(crate) struct InboundWorkflowHeaders {
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub scene_explicit: bool,
    pub project_classification: ProjectClassification,
    pub classification_explicit: bool,
    pub worktree_id: Option<String>,
    pub local_diagnostics: Option<String>,
    pub origin_model: Option<String>,
    pub card_lease: Option<String>,
    pub target_shell: Option<String>,
}

impl InboundWorkflowHeaders {
    /// Parses inbound headers using strict fail-closed validation.
    ///
    /// - Omitted `X-Workflow-Scene` defaults to `refactor` (`scene_explicit = false`).
    /// - Omitted `X-Project-Classification` defaults to `internal_L2` (`classification_explicit = false`).
    /// - Any present invalid or non-UTF-8 value fails with `400 Bad Request`.
    pub fn parse(headers: &HeaderMap) -> Result<Self, ApiError> {
        let (workflow_scene, scene_explicit) = match headers.get(HEADER_WORKFLOW_SCENE) {
            None => (WorkflowScene::Refactor, false),
            Some(raw) => {
                let text = raw.to_str().map_err(|_| {
                    ApiError::bad_request(
                        "invalid_workflow_scene",
                        "X-Workflow-Scene header must be valid UTF-8",
                    )
                })?;
                let parsed = WorkflowScene::parse_header(text).map_err(|err| {
                    ApiError::bad_request("invalid_workflow_scene", err.to_string())
                })?;
                (parsed, true)
            }
        };

        let (project_classification, classification_explicit) =
            match headers.get(HEADER_PROJECT_CLASSIFICATION) {
                None => (ProjectClassification::InternalL2, false),
                Some(raw) => {
                    let text = raw.to_str().map_err(|_| {
                        ApiError::bad_request(
                            "invalid_project_classification",
                            "X-Project-Classification header must be valid UTF-8",
                        )
                    })?;
                    let parsed = ProjectClassification::parse_header(text).map_err(|err| {
                        ApiError::bad_request("invalid_project_classification", err.to_string())
                    })?;
                    (parsed, true)
                }
            };

        let workflow_run_id = optional_header_string(headers, HEADER_WORKFLOW_RUN_ID)?;
        let worktree_id = optional_header_string(headers, HEADER_WORKTREE_ID)?;
        let local_diagnostics = optional_header_string(headers, HEADER_LOCAL_DIAGNOSTICS)?;
        let origin_model = optional_header_string(headers, HEADER_ORIGIN_MODEL)?;
        let card_lease = optional_header_string(headers, HEADER_CARD_LEASE)?;
        let target_shell = match optional_header_string(headers, HEADER_TARGET_SHELL)? {
            Some(raw_shell) => {
                let parsed = TargetShell::parse_header(&raw_shell).map_err(|err| {
                    ApiError::bad_request("invalid_target_shell", err.to_string())
                })?;
                Some(parsed.as_header_value().to_string())
            }
            None => None,
        };

        Ok(Self {
            workflow_run_id,
            workflow_scene,
            scene_explicit,
            project_classification,
            classification_explicit,
            worktree_id,
            local_diagnostics,
            origin_model,
            card_lease,
            target_shell,
        })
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

/// Builds the canonical outbound `X-Harness-Policy`, `X-Active-Tier`, `X-Route-Trust-Level`,
/// and `X-Workflow-Scene` headers.
pub(crate) fn build_gateway_response_headers(
    policy: HarnessPolicy,
    tier: ActiveTier,
    trust_level: RouteTrustLevel,
    scene: WorkflowScene,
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
    headers.insert(
        HeaderName::from_static("x-workflow-scene"),
        HeaderValue::from_static(scene.as_header_value()),
    );
    headers
}
