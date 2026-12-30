use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use thiserror::Error;

use crate::casbin_gov::EgressMode;

/// Canonical error type across all `gw-enterprise` governance seams.
#[derive(Debug, Error)]
pub enum EnterpriseError {
    #[error("invalid enterprise configuration: {0}")]
    InvalidConfig(String),

    #[error("unauthorized request: {0}")]
    Unauthorized(String),

    #[error(
        "casbin egress denied for role='{role}', classification='{}', scene='{}', target_trust='{}', egress_mode='{}'",
        classification.as_header_value(),
        scene.as_header_value(),
        target_trust.as_header_value(),
        egress_mode.as_str()
    )]
    Forbidden {
        role: String,
        classification: ProjectClassification,
        scene: WorkflowScene,
        target_trust: RouteTrustLevel,
        egress_mode: EgressMode,
    },

    #[error(
        "quota exceeded for role='{role}', classification='{}', window={window_seconds}s (tokens: {used_tokens}+{requested_tokens}/{}, cost_usd: {used_cost_usd:.6}/{})",
        classification.as_header_value(),
        max_tokens.map_or_else(|| "unlimited".to_string(), |n| n.to_string()),
        max_cost_usd.map_or_else(|| "unlimited".to_string(), |c| format!("{c:.6}"))
    )]
    QuotaExceeded {
        role: String,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        window_seconds: u64,
        used_tokens: u64,
        requested_tokens: u64,
        max_tokens: Option<u64>,
        used_cost_usd: f64,
        max_cost_usd: Option<f64>,
    },

    #[error("casbin engine error: {0}")]
    Casbin(String),

    #[error("quota storage error: {0}")]
    Storage(String),

    #[error("pseudonym rule rejected: {0}")]
    PseudonymRuleRejected(String),

    #[error("otel tracer error: {0}")]
    Otel(String),
}
