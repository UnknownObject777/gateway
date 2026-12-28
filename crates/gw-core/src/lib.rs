//! Core IR, `Workflow Scene` policy contracts, and shared gateway domain types.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical `Workflow Scene` contract between `Thin Harness` and `Compute Plane`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowScene {
    Ask,
    Tutor,
    Refactor,
    Review,
    Migration,
}

impl WorkflowScene {
    /// Parses a `X-Workflow-Scene` header value (case-sensitive canonical `snake_case`).
    pub fn parse_header(raw: &str) -> Result<Self, CoreError> {
        match raw.trim() {
            "ask" => Ok(Self::Ask),
            "tutor" => Ok(Self::Tutor),
            "refactor" => Ok(Self::Refactor),
            "review" => Ok(Self::Review),
            "migration" => Ok(Self::Migration),
            other => Err(CoreError::InvalidWorkflowScene(other.to_string())),
        }
    }

    /// Maps the `Workflow Scene` to the physical `X-Harness-Policy` directive.
    #[must_use]
    pub const fn harness_policy(self) -> HarnessPolicy {
        match self {
            Self::Ask | Self::Tutor | Self::Review => HarnessPolicy::LockFileEdit,
            Self::Refactor | Self::Migration => HarnessPolicy::AllowScopedWrite,
        }
    }
}

/// Physical write/shell constraint returned to `Gateway Bridge` via `X-Harness-Policy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessPolicy {
    LockFileEdit,
    AllowScopedWrite,
    SuspendThrashing,
}

/// Data classification level enforced by `Classification Sluice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProjectClassification {
    #[serde(rename = "public_L1")]
    PublicL1 = 1,
    #[serde(rename = "internal_L2")]
    InternalL2 = 2,
    #[serde(rename = "secret_L3")]
    SecretL3 = 3,
}

/// Trust tier of an upstream `Compute Track`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteTrustLevel {
    UntrustedRelay,
    #[serde(rename = "verified_3rd")]
    Verified3rd,
    IntranetPrivate,
}

/// Capability tier reported via `X-Active-Tier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveTier {
    FlagshipMinimal,
    FlashGuided,
}

/// Health payload returned by `GET /healthz` and `gateway_health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthStatus {
    pub status: &'static str,
    pub service: &'static str,
    pub bind: String,
    pub version: &'static str,
}

impl HealthStatus {
    #[must_use]
    pub fn ok(bind: impl Into<String>) -> Self {
        Self {
            status: "ok",
            service: "agentic-ai-gateway",
            bind: bind.into(),
            version: env!("CARGO_PKG_VERSION"),
        }
    }
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid X-Workflow-Scene header value: {0}")]
    InvalidWorkflowScene(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_scene_maps_to_expected_harness_policy() {
        assert_eq!(
            WorkflowScene::Ask.harness_policy(),
            HarnessPolicy::LockFileEdit
        );
        assert_eq!(
            WorkflowScene::Tutor.harness_policy(),
            HarnessPolicy::LockFileEdit
        );
        assert_eq!(
            WorkflowScene::Review.harness_policy(),
            HarnessPolicy::LockFileEdit
        );
        assert_eq!(
            WorkflowScene::Refactor.harness_policy(),
            HarnessPolicy::AllowScopedWrite
        );
        assert_eq!(
            WorkflowScene::Migration.harness_policy(),
            HarnessPolicy::AllowScopedWrite
        );
    }

    #[test]
    fn invalid_workflow_scene_fails_closed() {
        assert!(WorkflowScene::parse_header("ask").is_ok());
        assert!(WorkflowScene::parse_header("unknown_mode").is_err());
    }

    #[test]
    fn classification_ordering_enforces_sluice_hierarchy() {
        assert!(ProjectClassification::PublicL1 < ProjectClassification::InternalL2);
        assert!(ProjectClassification::InternalL2 < ProjectClassification::SecretL3);
    }
}
