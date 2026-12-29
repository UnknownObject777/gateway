use std::fmt;

use gw_core::{ProjectClassification, WorkflowScene};
use serde::{Deserialize, Serialize};

use crate::error::BotError;

/// Canonical `Scavenger Bot` roles (`scavenger-bots-and-flywheel.md` §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotKind {
    FlywheelEval,
    SreFinOps,
    SkillSmith,
    SecOpsAuditor,
    MemoryGardener,
}

impl BotKind {
    pub const ALL: [Self; 5] = [
        Self::FlywheelEval,
        Self::SreFinOps,
        Self::SkillSmith,
        Self::SecOpsAuditor,
        Self::MemoryGardener,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FlywheelEval => "flywheel_eval",
            Self::SreFinOps => "sre_finops",
            Self::SkillSmith => "skill_smith",
            Self::SecOpsAuditor => "secops_auditor",
            Self::MemoryGardener => "memory_gardener",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, BotError> {
        match raw.trim() {
            "flywheel_eval" => Ok(Self::FlywheelEval),
            "sre_finops" => Ok(Self::SreFinOps),
            "skill_smith" => Ok(Self::SkillSmith),
            "secops_auditor" => Ok(Self::SecOpsAuditor),
            "memory_gardener" => Ok(Self::MemoryGardener),
            other => Err(BotError::InvalidInput(format!(
                "unknown bot_kind '{other}'"
            ))),
        }
    }
}

impl fmt::Display for BotKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Four-category uniform `Proposal Ack` taxonomy (`scavenger-bots-and-flywheel.md` §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalCategory {
    SkillPatch,
    RoutePolicy,
    PseudonymRule,
    DiclPromotion,
}

impl ProposalCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SkillPatch => "skill_patch",
            Self::RoutePolicy => "route_policy",
            Self::PseudonymRule => "pseudonym_rule",
            Self::DiclPromotion => "dicl_promotion",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, BotError> {
        match raw.trim() {
            "skill_patch" => Ok(Self::SkillPatch),
            "route_policy" => Ok(Self::RoutePolicy),
            "pseudonym_rule" => Ok(Self::PseudonymRule),
            "dicl_promotion" => Ok(Self::DiclPromotion),
            other => Err(BotError::InvalidInput(format!(
                "unknown proposal category '{other}'"
            ))),
        }
    }
}

impl fmt::Display for ProposalCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of a `Scavenger Bot` proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
}

impl ProposalStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, BotError> {
        match raw.trim() {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            other => Err(BotError::InvalidInput(format!(
                "unknown proposal status '{other}'"
            ))),
        }
    }
}

impl fmt::Display for ProposalStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Scrubbed `bot_proposals` record compatible with `@gateway/ui`'s `ProposalItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProposal {
    pub id: String,
    pub bot_kind: BotKind,
    pub category: ProposalCategory,
    pub title: String,
    pub summary: String,
    pub classification: ProjectClassification,
    pub target_path: Option<String>,
    pub proposed_content: Option<String>,
    pub diff: String,
    pub status: ProposalStatus,
    pub decision_reason: Option<String>,
    pub created_at_ms: i64,
    pub decided_at_ms: Option<i64>,
    pub created_at: String,
}

/// Input payload for staging a new `pending` proposal into `ProposalStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateProposalInput {
    pub id: Option<String>,
    pub bot_kind: BotKind,
    pub category: ProposalCategory,
    pub title: String,
    pub summary: String,
    pub classification: ProjectClassification,
    pub target_path: Option<String>,
    pub proposed_content: Option<String>,
    pub diff: String,
}

/// Execution telemetry row persisted in `bot_runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotRunRecord {
    pub id: String,
    pub bot_kind: BotKind,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub deferred_by_load: bool,
    pub events_processed: u64,
    pub proposals_created: u64,
    pub alerts_raised: u64,
    pub morning_brief_json: Option<String>,
    pub summary: String,
}

/// Structured `dicl_promotion` payload promoted to `MemoryBackend` upon human approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiclPromotionPayload {
    #[serde(default = "default_project_id")]
    pub project_id: String,
    #[serde(default)]
    pub scene: Option<WorkflowScene>,
    pub title: String,
    pub trigger_condition: String,
    #[serde(default)]
    pub error_pattern: String,
    pub recommended_fix: String,
    pub negative_snippet: String,
    pub positive_snippet: String,
    #[serde(default)]
    pub anchor_paths: Vec<String>,
    pub classification: ProjectClassification,
}

fn default_project_id() -> String {
    "default".to_string()
}

/// Rule kind for `Reversible Pseudonymization` dictionary expansion (`approved_pseudonym_rules`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PseudonymRuleKind {
    Literal,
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

    pub fn parse_str(raw: &str) -> Result<Self, BotError> {
        match raw.trim() {
            "literal" => Ok(Self::Literal),
            "domain" => Ok(Self::Domain),
            other => Err(BotError::InvalidInput(format!(
                "unknown pseudonym rule_kind '{other}'"
            ))),
        }
    }
}

/// Structured `pseudonym_rule` proposal payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PseudonymRulePayload {
    pub rule_kind: PseudonymRuleKind,
    pub pattern: String,
}

/// Persisted `approved_pseudonym_rules` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedPseudonymRule {
    pub id: String,
    pub proposal_id: String,
    pub rule_kind: PseudonymRuleKind,
    pub pattern: String,
    pub classification: ProjectClassification,
    pub approved_at_ms: i64,
}

/// Structured `route_policy` proposal payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutePolicyPayload {
    pub track_id: String,
    #[serde(default)]
    pub priority_override: Option<u32>,
    #[serde(default)]
    pub demoted: bool,
    pub reason: String,
}

/// Persisted `approved_route_overrides` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedRouteOverride {
    pub track_id: String,
    pub proposal_id: String,
    pub priority_override: Option<u32>,
    pub demoted: bool,
    pub reason: String,
    pub approved_at_ms: i64,
}

/// Structured overnight/idle summary persisted by `MemoryGardenerBot` in `bot_runs.morning_brief_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorningBrief {
    pub generated_at_ms: i64,
    pub pruned_blackboard_entries: usize,
    pub stale_memories_marked: usize,
    pub broken_anchor_paths: Vec<String>,
    pub completed_cards_processed: usize,
    pub pending_proposals_count: usize,
    pub total_alerts_last_24h: u64,
    pub headline: String,
}

/// Formats a UTC Unix epoch millisecond timestamp as RFC 3339 / ISO-8601 (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
#[must_use]
pub(crate) fn format_utc_iso8601_ms(epoch_ms: i64) -> String {
    let clamped = epoch_ms.max(0);
    let total_secs = clamped.div_euclid(1_000);
    let millis = clamped.rem_euclid(1_000);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);

    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (proleptic Gregorian calendar)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}
