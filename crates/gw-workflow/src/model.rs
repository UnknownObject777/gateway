use std::collections::BTreeMap;

use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};

use crate::error::KanbanError;

/// Default maximum AI review rejections before routing to `backlog_ask`.
pub const DEFAULT_MAX_REVIEW_REJECTIONS: u32 = 3;

/// Default `Card Lease` TTL in milliseconds (1 hour).
pub const DEFAULT_LEASE_TTL_MS: i64 = 3_600_000;

/// Maximum permitted `Card Lease` TTL in milliseconds (24 hours).
pub const MAX_LEASE_TTL_MS: i64 = 86_400_000;

/// Canonical columns of the `Thin Kanban` state machine.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum KanbanColumn {
    BacklogAsk,
    #[default]
    Ready,
    InProgress,
    AiReview,
    HumanGate,
    Done,
}

impl KanbanColumn {
    /// All six columns in canonical board order.
    pub const ALL: [Self; 6] = [
        Self::BacklogAsk,
        Self::Ready,
        Self::InProgress,
        Self::AiReview,
        Self::HumanGate,
        Self::Done,
    ];

    /// Canonical `snake_case` string persisted in SQLite and JSON payloads.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BacklogAsk => "backlog_ask",
            Self::Ready => "ready",
            Self::InProgress => "in_progress",
            Self::AiReview => "ai_review",
            Self::HumanGate => "human_gate",
            Self::Done => "done",
        }
    }

    /// Parses a `snake_case` column name.
    pub fn parse(raw: &str) -> Result<Self, KanbanError> {
        match raw.trim() {
            "backlog_ask" => Ok(Self::BacklogAsk),
            "ready" => Ok(Self::Ready),
            "in_progress" => Ok(Self::InProgress),
            "ai_review" => Ok(Self::AiReview),
            "human_gate" => Ok(Self::HumanGate),
            "done" => Ok(Self::Done),
            other => Err(KanbanError::InvalidInput(format!(
                "unknown kanban column '{other}'"
            ))),
        }
    }

    /// Enforces the legal `Thin Kanban` transition matrix (`SPEC.md` §3.1).
    ///
    /// `done -> *` and `ready -> done` are strictly forbidden.
    #[must_use]
    pub const fn is_legal_transition(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::BacklogAsk, Self::Ready)
                | (Self::Ready, Self::InProgress | Self::BacklogAsk)
                | (
                    Self::InProgress,
                    Self::AiReview | Self::BacklogAsk | Self::Ready
                )
                | (
                    Self::AiReview,
                    Self::HumanGate | Self::InProgress | Self::BacklogAsk | Self::Done
                )
                | (
                    Self::HumanGate,
                    Self::Done | Self::InProgress | Self::BacklogAsk
                )
        )
    }
}

impl std::fmt::Display for KanbanColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A selectable option presented in a structured `AskBlocker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskChoice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Structured human-decision prompt attached when a card enters `backlog_ask` as blocked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskBlocker {
    pub question: String,
    #[serde(default)]
    pub choices: Vec<AskChoice>,
    #[serde(default)]
    pub allow_freeform: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at_ms: i64,
}

impl AskBlocker {
    /// Returns a copy with user-facing text scrubbed through `SecretRedactor`.
    #[must_use]
    pub fn scrubbed(&self, redactor: &SecretRedactor) -> Self {
        Self {
            question: redactor.redact(&self.question),
            choices: self
                .choices
                .iter()
                .map(|c| AskChoice {
                    id: c.id.clone(),
                    label: redactor.redact(&c.label),
                    description: c.description.as_deref().map(|d| redactor.redact(d)),
                })
                .collect(),
            allow_freeform: self.allow_freeform,
            reason: self.reason.as_deref().map(|r| redactor.redact(r)),
            created_at_ms: self.created_at_ms,
        }
    }
}

/// Recorded human resolution for a previously blocked card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskResolution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_choice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeform_answer: Option<String>,
    pub resolved_at_ms: i64,
}

impl AskResolution {
    /// Returns a copy with freeform response text scrubbed through `SecretRedactor`.
    #[must_use]
    pub fn scrubbed(&self, redactor: &SecretRedactor) -> Self {
        Self {
            selected_choice_id: self.selected_choice_id.clone(),
            freeform_answer: self
                .freeform_answer
                .as_deref()
                .map(|ans| redactor.redact(ans)),
            resolved_at_ms: self.resolved_at_ms,
        }
    }
}

/// Stored `Thin Kanban` card domain model (excludes secret `lease_token_hash`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanCard {
    pub id: String,
    pub title: String,
    pub description: String,
    pub column_state: KanbanColumn,
    pub scene: WorkflowScene,
    pub classification: ProjectClassification,
    pub depends_on: Vec<String>,
    pub review_rejections: u32,
    pub max_review_rejections: u32,
    pub ask_blocker: Option<AskBlocker>,
    pub ask_resolution: Option<AskResolution>,
    pub origin_model_family: Option<String>,
    pub lease_worktree_id: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub lease_revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Sanitized public representation returned by MCP tools and Console REST endpoints.
///
/// Never contains `lease_token_hash` or raw lease tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPublicView {
    pub id: String,
    pub title: String,
    pub description: String,
    pub column_state: KanbanColumn,
    pub scene: WorkflowScene,
    pub classification: ProjectClassification,
    pub depends_on: Vec<String>,
    pub is_unblocked: bool,
    pub review_rejections: u32,
    pub max_review_rejections: u32,
    pub ask_blocker: Option<AskBlocker>,
    pub ask_resolution: Option<AskResolution>,
    pub origin_model_family: Option<String>,
    pub has_active_lease: bool,
    pub lease_worktree_id: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub lease_revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl CardPublicView {
    /// Scrubs all text fields through `SecretRedactor` before outbound serialization.
    #[must_use]
    pub fn scrubbed(&self, redactor: &SecretRedactor) -> Self {
        Self {
            id: self.id.clone(),
            title: redactor.redact(&self.title),
            description: redactor.redact(&self.description),
            column_state: self.column_state,
            scene: self.scene,
            classification: self.classification,
            depends_on: self.depends_on.clone(),
            is_unblocked: self.is_unblocked,
            review_rejections: self.review_rejections,
            max_review_rejections: self.max_review_rejections,
            ask_blocker: self.ask_blocker.as_ref().map(|b| b.scrubbed(redactor)),
            ask_resolution: self.ask_resolution.as_ref().map(|r| r.scrubbed(redactor)),
            origin_model_family: self
                .origin_model_family
                .as_deref()
                .map(|f| redactor.redact(f)),
            has_active_lease: self.has_active_lease,
            lease_worktree_id: self
                .lease_worktree_id
                .as_deref()
                .map(|w| redactor.redact(w)),
            lease_expires_at_ms: self.lease_expires_at_ms,
            lease_revoked_at_ms: self.lease_revoked_at_ms,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

/// Validated `Card Lease` context bound to an inbound Compute Plane request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardLeaseContext {
    pub card_id: String,
    pub column_state: KanbanColumn,
    pub effective_scene: WorkflowScene,
    pub classification: ProjectClassification,
    pub worktree_id: String,
    pub origin_model_family: Option<String>,
}

/// Input payload for creating a new `Thin Kanban` card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateCardInput {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub column_state: Option<KanbanColumn>,
    #[serde(default = "default_scene")]
    pub scene: WorkflowScene,
    #[serde(default = "default_classification")]
    pub classification: ProjectClassification,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub max_review_rejections: Option<u32>,
    #[serde(default)]
    pub origin_model_family: Option<String>,
}

impl Default for CreateCardInput {
    fn default() -> Self {
        Self {
            id: None,
            title: String::new(),
            description: String::new(),
            column_state: None,
            scene: default_scene(),
            classification: default_classification(),
            depends_on: Vec::new(),
            max_review_rejections: None,
            origin_model_family: None,
        }
    }
}

const fn default_scene() -> WorkflowScene {
    WorkflowScene::Refactor
}

const fn default_classification() -> ProjectClassification {
    ProjectClassification::InternalL2
}

/// Input payload for claiming a `ready` card and issuing a `Card Lease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimCardInput {
    pub card_id: String,
    pub worktree_id: String,
    #[serde(default)]
    pub origin_model_family: Option<String>,
    #[serde(default)]
    pub lease_ttl_ms: Option<i64>,
}

/// Input payload for moving a card between `KanbanColumn` states.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoveCardInput {
    pub card_id: String,
    pub target_column: KanbanColumn,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub origin_model_family: Option<String>,
    #[serde(default)]
    pub review_rejected: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub operator_override: bool,
}

/// Input payload for blocking a card into `backlog_ask` with an `AskBlocker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockCardInput {
    pub card_id: String,
    pub question: String,
    #[serde(default)]
    pub choices: Vec<AskChoice>,
    #[serde(default)]
    pub allow_freeform: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub operator_override: bool,
}

/// Input payload for resolving an active `AskBlocker` via operator or Console action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolveBlockInput {
    pub card_id: String,
    #[serde(default)]
    pub selected_choice_id: Option<String>,
    #[serde(default)]
    pub freeform_answer: Option<String>,
    #[serde(default)]
    pub target_column: Option<KanbanColumn>,
}

/// Input payload for completing a card into `done` and immediately revoking its lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteCardInput {
    pub card_id: String,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub operator_override: bool,
}

/// Result returned by `KanbanStore::list_ready`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyCardsList {
    pub cards: Vec<CardPublicView>,
    pub blocked_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_cards: Vec<CardPublicView>,
}

/// Full board snapshot returned by `KanbanStore::board_snapshot` and `GET /api/kanban/cards`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub cards: Vec<CardPublicView>,
    pub counts: BTreeMap<KanbanColumn, usize>,
}

impl BoardSnapshot {
    /// Scrubs every card view in the snapshot via `SecretRedactor`.
    #[must_use]
    pub fn scrubbed(&self, redactor: &SecretRedactor) -> Self {
        Self {
            cards: self.cards.iter().map(|c| c.scrubbed(redactor)).collect(),
            counts: self.counts.clone(),
        }
    }
}
