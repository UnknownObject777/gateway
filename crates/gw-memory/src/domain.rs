use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::MemoryError;

/// Boxed `Send` future alias keeping [`MemoryBackend`] and [`EmbeddingProvider`] dyn-compatible.
pub type MemoryFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, MemoryError>> + Send + 'a>>;

/// Dual-threshold `Classification Sluice` context enforced on every memory and `Blackboard` read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SluiceWatermark {
    pub project_classification: ProjectClassification,
    pub route_trust_level: RouteTrustLevel,
}

impl SluiceWatermark {
    #[must_use]
    pub const fn new(
        project_classification: ProjectClassification,
        route_trust_level: RouteTrustLevel,
    ) -> Self {
        Self {
            project_classification,
            route_trust_level,
        }
    }

    /// Returns `true` iff `entry_classification <= self.project_classification`
    /// AND `self.route_trust_level.allows(entry_classification)`.
    #[must_use]
    pub fn allows(&self, entry_classification: ProjectClassification) -> bool {
        entry_classification <= self.project_classification
            && self.route_trust_level.allows(entry_classification)
    }

    /// Lists all [`ProjectClassification`] tiers permitted by this watermark for SQL pushdown.
    #[must_use]
    pub fn allowed_classifications(&self) -> Vec<ProjectClassification> {
        [
            ProjectClassification::PublicL1,
            ProjectClassification::InternalL2,
            ProjectClassification::SecretL3,
        ]
        .into_iter()
        .filter(|cls| self.allows(*cls))
        .collect()
    }
}

/// Canonical long-term memory category stored by [`MemoryBackend`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Pitfall,
    DiclExemplar,
    TutorProfile,
}

impl MemoryKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pitfall => "pitfall",
            Self::DiclExemplar => "dicl_exemplar",
            Self::TutorProfile => "tutor_profile",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, MemoryError> {
        match raw.trim() {
            "pitfall" => Ok(Self::Pitfall),
            "dicl_exemplar" => Ok(Self::DiclExemplar),
            "tutor_profile" => Ok(Self::TutorProfile),
            other => Err(MemoryError::Validation(format!(
                "unknown memory kind '{other}'"
            ))),
        }
    }
}

/// Persisted long-term cognitive memory record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub project_id: String,
    pub classification: ProjectClassification,
    pub kind: MemoryKind,
    pub scene: Option<WorkflowScene>,
    pub title: String,
    pub trigger_condition: String,
    pub error_pattern: String,
    pub recommended_fix: String,
    pub negative_snippet: Option<String>,
    pub positive_snippet: Option<String>,
    pub anchor_paths: Vec<String>,
    pub stale: bool,
    pub embedding_dim: usize,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Write payload accepted by [`MemoryBackend::record_memory`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordMemoryInput {
    pub id: Option<String>,
    pub project_id: String,
    pub classification: ProjectClassification,
    pub kind: MemoryKind,
    pub scene: Option<WorkflowScene>,
    pub title: String,
    pub trigger_condition: String,
    pub error_pattern: String,
    pub recommended_fix: String,
    pub negative_snippet: Option<String>,
    pub positive_snippet: Option<String>,
    pub anchor_paths: Vec<String>,
    pub now_ms: i64,
}

/// Retrieval query enforced by [`SluiceWatermark`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySearchQuery {
    pub watermark: SluiceWatermark,
    pub query: String,
    pub project_id: Option<String>,
    pub kinds: Option<Vec<MemoryKind>>,
    pub scene: Option<WorkflowScene>,
    pub include_stale: bool,
    pub limit: usize,
}

/// Hybrid retrieval hit combining lexical BM25 and vector cosine similarity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredMemory {
    pub record: MemoryRecord,
    pub score: f64,
    pub lexical_score: f64,
    pub vector_score: f64,
}

/// Non-secret anchor metadata inspected by `MemoryGardenerBot` to detect stale source paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryAnchorCandidate {
    pub id: String,
    pub project_id: String,
    pub anchor_paths: Vec<String>,
}

/// Operational counters returned by [`MemoryBackend::stats`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryStats {
    pub total_memories: u64,
    pub active_memories: u64,
    pub stale_memories: u64,
    pub active_blackboard_entries: u64,
    pub archived_blackboard_entries: u64,
}

impl MemoryStats {
    #[must_use]
    pub(crate) fn from_raw_counts(
        memory_counts: (i64, i64),
        blackboard_counts: (i64, i64),
    ) -> Self {
        let total_memories = u64::try_from(memory_counts.0).unwrap_or(0);
        let active_memories = u64::try_from(memory_counts.1)
            .unwrap_or(0)
            .min(total_memories);
        let total_blackboard = u64::try_from(blackboard_counts.0).unwrap_or(0);
        let active_blackboard_entries = u64::try_from(blackboard_counts.1)
            .unwrap_or(0)
            .min(total_blackboard);
        Self {
            total_memories,
            active_memories,
            stale_memories: total_memories.saturating_sub(active_memories),
            active_blackboard_entries,
            archived_blackboard_entries: total_blackboard.saturating_sub(active_blackboard_entries),
        }
    }
}

pub(crate) const MAX_LEXICAL_QUERY_TOKENS: usize = 32;
pub(crate) const HYBRID_LEXICAL_WEIGHT: f64 = 0.55;
pub(crate) const HYBRID_VECTOR_WEIGHT: f64 = 0.45;

#[must_use]
pub(crate) fn fuse_hybrid_score(lexical_norm: f64, vector_cos: f64) -> f64 {
    HYBRID_LEXICAL_WEIGHT * lexical_norm.max(0.0) + HYBRID_VECTOR_WEIGHT * vector_cos.max(0.0)
}

pub(crate) fn validate_embedding_vector(embedding: &[f32]) -> Result<(), MemoryError> {
    if embedding.is_empty() {
        return Err(MemoryError::Validation(
            "embedding vector must not be empty".to_string(),
        ));
    }
    if embedding.iter().any(|val| !val.is_finite()) {
        return Err(MemoryError::Validation(
            "embedding vector contains non-finite float".to_string(),
        ));
    }
    Ok(())
}

#[must_use]
pub(crate) fn extract_unique_lexical_tokens(raw_query: &str) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for tok in raw_query.split(|ch: char| !(ch.is_alphanumeric() || ch == '_')) {
        if tok.is_empty() {
            continue;
        }
        if seen.insert(tok.to_lowercase()) {
            tokens.push(tok);
            if tokens.len() >= MAX_LEXICAL_QUERY_TOKENS {
                break;
            }
        }
    }
    tokens
}

/// Cross-worktree short-lived interface-change broadcast stored in `Blackboard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlackboardEntry {
    pub id: String,
    pub batch_id: String,
    pub worktree_id: String,
    pub branch_name: Option<String>,
    pub classification: ProjectClassification,
    pub summary: String,
    pub affected_paths: Vec<String>,
    pub archived: bool,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
}

/// Write payload accepted by [`MemoryBackend::post_blackboard`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostBlackboardInput {
    pub id: Option<String>,
    pub batch_id: String,
    pub worktree_id: String,
    pub branch_name: Option<String>,
    pub classification: ProjectClassification,
    pub summary: String,
    pub affected_paths: Vec<String>,
    pub ttl_ms: i64,
    pub now_ms: i64,
}

/// Read query for `Blackboard` broadcasts enforced by [`SluiceWatermark`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlackboardQuery {
    pub watermark: SluiceWatermark,
    pub batch_id: Option<String>,
    pub exclude_worktree_id: Option<String>,
    pub include_archived: bool,
    pub now_ms: i64,
}

/// Dyn-compatible dual-tier storage seam implemented by [`crate::SqliteMemoryStore`]
/// and [`crate::PostgresRedisMemoryStore`].
pub trait MemoryBackend: Send + Sync {
    fn record_memory(&self, input: RecordMemoryInput) -> MemoryFuture<'_, MemoryRecord>;

    fn search_memories(&self, query: MemorySearchQuery) -> MemoryFuture<'_, Vec<ScoredMemory>>;

    fn mark_stale_memories<'a>(
        &'a self,
        memory_ids: &'a [String],
        now_ms: i64,
    ) -> MemoryFuture<'a, u64>;

    fn list_anchor_candidates(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>>;

    fn post_blackboard(&self, input: PostBlackboardInput) -> MemoryFuture<'_, BlackboardEntry>;

    fn list_blackboard(&self, query: BlackboardQuery) -> MemoryFuture<'_, Vec<BlackboardEntry>>;

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
        completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, u64>;

    fn stats(&self, now_ms: i64) -> MemoryFuture<'_, MemoryStats>;
}

pub(crate) fn prepare_scrubbed_memory(
    input: RecordMemoryInput,
    redactor: &SecretRedactor,
    embedding_dim: usize,
) -> Result<MemoryRecord, MemoryError> {
    if embedding_dim == 0 {
        return Err(MemoryError::Validation(
            "embedding dimension must be greater than zero".to_string(),
        ));
    }
    if input.title.trim().is_empty() {
        return Err(MemoryError::Validation(
            "memory title must not be empty".to_string(),
        ));
    }
    if input.recommended_fix.trim().is_empty() {
        return Err(MemoryError::Validation(
            "memory recommended_fix must not be empty".to_string(),
        ));
    }
    let id = match input.id {
        Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
        _ => format!("mem_{}", Uuid::new_v4().simple()),
    };
    let project_id = if input.project_id.trim().is_empty() {
        "default".to_string()
    } else {
        input.project_id.trim().to_string()
    };

    Ok(MemoryRecord {
        id,
        project_id,
        classification: input.classification,
        kind: input.kind,
        scene: input.scene,
        title: redactor.redact(input.title.trim()),
        trigger_condition: redactor.redact(input.trigger_condition.trim()),
        error_pattern: redactor.redact(input.error_pattern.trim()),
        recommended_fix: redactor.redact(input.recommended_fix.trim()),
        negative_snippet: input.negative_snippet.map(|s| redactor.redact(&s)),
        positive_snippet: input.positive_snippet.map(|s| redactor.redact(&s)),
        anchor_paths: input
            .anchor_paths
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| redactor.redact(p.trim()))
            .collect(),
        stale: false,
        embedding_dim,
        created_at_ms: input.now_ms,
        updated_at_ms: input.now_ms,
    })
}

pub(crate) fn scrub_memory_record(
    mut record: MemoryRecord,
    redactor: &SecretRedactor,
) -> MemoryRecord {
    record.title = redactor.redact(&record.title);
    record.trigger_condition = redactor.redact(&record.trigger_condition);
    record.error_pattern = redactor.redact(&record.error_pattern);
    record.recommended_fix = redactor.redact(&record.recommended_fix);
    record.negative_snippet = record.negative_snippet.map(|s| redactor.redact(&s));
    record.positive_snippet = record.positive_snippet.map(|s| redactor.redact(&s));
    record.anchor_paths = record
        .anchor_paths
        .into_iter()
        .map(|p| redactor.redact(&p))
        .collect();
    record
}

pub(crate) fn compose_memory_embedding_text(record: &MemoryRecord) -> String {
    let mut text = format!(
        "{}\n{}\n{}\n{}",
        record.title, record.trigger_condition, record.error_pattern, record.recommended_fix
    );
    if let Some(neg) = record.negative_snippet.as_deref() {
        text.push('\n');
        text.push_str(neg);
    }
    if let Some(pos) = record.positive_snippet.as_deref() {
        text.push('\n');
        text.push_str(pos);
    }
    text
}

pub(crate) fn prepare_scrubbed_blackboard(
    input: PostBlackboardInput,
    redactor: &SecretRedactor,
) -> Result<BlackboardEntry, MemoryError> {
    if input.worktree_id.trim().is_empty() {
        return Err(MemoryError::Validation(
            "blackboard worktree_id must not be empty".to_string(),
        ));
    }
    if input.summary.trim().is_empty() {
        return Err(MemoryError::Validation(
            "blackboard summary must not be empty".to_string(),
        ));
    }
    if input.ttl_ms <= 0 {
        return Err(MemoryError::Validation(
            "blackboard ttl_ms must be positive".to_string(),
        ));
    }
    let id = match input.id {
        Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
        _ => format!("bb_{}", Uuid::new_v4().simple()),
    };
    let batch_id = if input.batch_id.trim().is_empty() {
        "default".to_string()
    } else {
        input.batch_id.trim().to_string()
    };

    Ok(BlackboardEntry {
        id,
        batch_id,
        worktree_id: redactor.redact(input.worktree_id.trim()),
        branch_name: input
            .branch_name
            .filter(|b| !b.trim().is_empty())
            .map(|b| redactor.redact(b.trim())),
        classification: input.classification,
        summary: redactor.redact(input.summary.trim()),
        affected_paths: input
            .affected_paths
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| redactor.redact(p.trim()))
            .collect(),
        archived: false,
        expires_at_ms: input.now_ms.saturating_add(input.ttl_ms),
        created_at_ms: input.now_ms,
    })
}

pub(crate) fn scrub_blackboard_entry(
    mut entry: BlackboardEntry,
    redactor: &SecretRedactor,
) -> BlackboardEntry {
    entry.worktree_id = redactor.redact(&entry.worktree_id);
    entry.branch_name = entry.branch_name.map(|b| redactor.redact(&b));
    entry.summary = redactor.redact(&entry.summary);
    entry.affected_paths = entry
        .affected_paths
        .into_iter()
        .map(|p| redactor.redact(&p))
        .collect();
    entry
}
