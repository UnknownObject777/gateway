use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::health::TrackHealth;
use crate::telemetry::TelemetrySnapshot;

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

    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Tutor => "tutor",
            Self::Refactor => "refactor",
            Self::Review => "review",
            Self::Migration => "migration",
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

impl HarnessPolicy {
    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        match self {
            Self::LockFileEdit => "lock_file_edit",
            Self::AllowScopedWrite => "allow_scoped_write",
            Self::SuspendThrashing => "suspend_thrashing",
        }
    }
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

impl ProjectClassification {
    /// Parses a `X-Project-Classification` header value (case-sensitive fail-closed).
    pub fn parse_header(raw: &str) -> Result<Self, CoreError> {
        match raw.trim() {
            "public_L1" => Ok(Self::PublicL1),
            "internal_L2" => Ok(Self::InternalL2),
            "secret_L3" => Ok(Self::SecretL3),
            other => Err(CoreError::InvalidProjectClassification(other.to_string())),
        }
    }

    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        match self {
            Self::PublicL1 => "public_L1",
            Self::InternalL2 => "internal_L2",
            Self::SecretL3 => "secret_L3",
        }
    }
}

/// Trust tier of an upstream `Compute Track`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteTrustLevel {
    UntrustedRelay = 1,
    #[serde(rename = "verified_3rd")]
    Verified3rd = 2,
    IntranetPrivate = 3,
}

impl RouteTrustLevel {
    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        match self {
            Self::UntrustedRelay => "untrusted_relay",
            Self::Verified3rd => "verified_3rd",
            Self::IntranetPrivate => "intranet_private",
        }
    }

    /// Enforces `Classification Sluice`: permits routing iff `project_classification <= track.trust_level`.
    #[must_use]
    pub const fn allows(self, classification: ProjectClassification) -> bool {
        (classification as u8) <= (self as u8)
    }
}

/// Capability tier reported via `X-Active-Tier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveTier {
    FlagshipMinimal,
    FlashGuided,
}

impl ActiveTier {
    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        match self {
            Self::FlagshipMinimal => "flagship_minimal",
            Self::FlashGuided => "flash_guided",
        }
    }
}

/// Controls upstream `stream_options: { "include_usage": true }` injection on streaming requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamOptionsMode {
    #[default]
    Auto,
    Always,
    Never,
}

/// Rule kind for `Reversible Pseudonymization` dictionary entries and approved dynamic rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PseudonymRuleKind {
    /// Business identifier, table name, or literal token (`gw_ident_0001`).
    #[serde(alias = "identifier")]
    Literal,
    /// Internal domain or hostname (`gw_dom_0001.example`).
    Domain,
}

impl PseudonymRuleKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::Domain => "domain",
        }
    }

    /// Parses `"literal"` / `"identifier"` -> [`Self::Literal`] and `"domain"` -> [`Self::Domain`],
    /// failing closed with [`CoreError::InvalidPseudonymRuleKind`] on any unknown value.
    pub fn parse_str(raw: &str) -> Result<Self, CoreError> {
        match raw.trim() {
            "literal" | "identifier" => Ok(Self::Literal),
            "domain" => Ok(Self::Domain),
            other => Err(CoreError::InvalidPseudonymRuleKind(other.to_string())),
        }
    }
}

impl fmt::Display for PseudonymRuleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Health payload returned by `GET /healthz` and `gateway_health`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthStatus {
    pub status: &'static str,
    pub service: &'static str,
    pub bind: String,
    pub version: &'static str,
    pub active_tier: ActiveTier,
    pub route_trust_level: RouteTrustLevel,
    pub harness_policy: HarnessPolicy,
    #[serde(default)]
    pub tracks: Vec<TrackHealth>,
    #[serde(default)]
    pub telemetry: TelemetrySnapshot,
}

impl HealthStatus {
    #[must_use]
    pub fn ok(bind: impl Into<String>) -> Self {
        Self {
            status: "ok",
            service: "agentic-ai-gateway",
            bind: bind.into(),
            version: env!("CARGO_PKG_VERSION"),
            active_tier: ActiveTier::FlagshipMinimal,
            route_trust_level: RouteTrustLevel::Verified3rd,
            harness_policy: HarnessPolicy::AllowScopedWrite,
            tracks: Vec::new(),
            telemetry: TelemetrySnapshot::default(),
        }
    }

    #[must_use]
    pub fn with_runtime(
        bind: impl Into<String>,
        tracks: Vec<TrackHealth>,
        telemetry: TelemetrySnapshot,
    ) -> Self {
        let mut status = Self::ok(bind);
        status.tracks = tracks;
        status.telemetry = telemetry;
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pseudonym_rule_kind_unifies_literal_and_identifier_aliases_fail_closed() {
        assert_eq!(PseudonymRuleKind::Literal.as_str(), "literal");
        assert_eq!(PseudonymRuleKind::Domain.as_str(), "domain");
        assert_eq!(PseudonymRuleKind::Literal.to_string(), "literal");
        assert_eq!(PseudonymRuleKind::Domain.to_string(), "domain");

        assert_eq!(
            PseudonymRuleKind::parse_str("literal").expect("literal"),
            PseudonymRuleKind::Literal
        );
        assert_eq!(
            PseudonymRuleKind::parse_str("identifier").expect("identifier alias"),
            PseudonymRuleKind::Literal
        );
        assert_eq!(
            PseudonymRuleKind::parse_str("domain").expect("domain"),
            PseudonymRuleKind::Domain
        );
        assert!(PseudonymRuleKind::parse_str("LITERAL").is_err());
        assert!(PseudonymRuleKind::parse_str("regex").is_err());

        assert_eq!(
            serde_json::to_string(&PseudonymRuleKind::Literal).expect("ser literal"),
            "\"literal\""
        );
        assert_eq!(
            serde_json::from_str::<PseudonymRuleKind>("\"identifier\"").expect("de alias"),
            PseudonymRuleKind::Literal
        );
        assert_eq!(
            serde_json::from_str::<PseudonymRuleKind>("\"domain\"").expect("de domain"),
            PseudonymRuleKind::Domain
        );
    }
}
