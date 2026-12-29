use std::fmt::Write as _;

use gw_core::{ActiveTier, ChatMessageIr, ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_memory::{BlackboardQuery, MemoryKind, MemorySearchQuery, SluiceWatermark};

use super::m3_taps::{extract_latest_user_text, truncate_chars};
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

pub(super) struct PerTrackMemoryQuery<'a> {
    pub messages: &'a [ChatMessageIr],
    pub effective_tier: ActiveTier,
    pub effective_scene: WorkflowScene,
    pub effective_classification: ProjectClassification,
    pub raw_track_trust_level: RouteTrustLevel,
    pub exclude_worktree_id: Option<String>,
}

pub(super) async fn query_per_track_memory_reminders(
    state: &ProxyState,
    query: PerTrackMemoryQuery<'_>,
) -> Vec<String> {
    let Some(ref memory) = state.memory else {
        return Vec::new();
    };

    // CRITICAL [A1]/[C2] invariant: ALWAYS filter with raw `target.track.trust_level`
    // (never elevated by `Reversible Pseudonymization`).
    let watermark =
        SluiceWatermark::new(query.effective_classification, query.raw_track_trust_level);
    let mut reminders = Vec::new();

    let auto_kinds = match (query.effective_tier, query.effective_scene) {
        (ActiveTier::FlashGuided, WorkflowScene::Tutor) => Some(vec![
            MemoryKind::Pitfall,
            MemoryKind::DiclExemplar,
            MemoryKind::TutorProfile,
        ]),
        (ActiveTier::FlashGuided, _) => Some(vec![MemoryKind::Pitfall, MemoryKind::DiclExemplar]),
        (ActiveTier::FlagshipMinimal, WorkflowScene::Tutor) => Some(vec![MemoryKind::TutorProfile]),
        (ActiveTier::FlagshipMinimal, _) => None,
    };

    if let Some(kinds) = auto_kinds {
        let query_text = state
            .redactor
            .redact(&extract_latest_user_text(query.messages));
        match memory
            .search_memories(MemorySearchQuery {
                watermark,
                query: query_text,
                project_id: Some("default".to_string()),
                kinds: Some(kinds),
                scene: Some(query.effective_scene),
                include_stale: false,
                limit: state.config.memory.top_k,
            })
            .await
        {
            Ok(scored) if !scored.is_empty() => {
                let mut lines = vec!["[Cognitive Memory]".to_string()];
                for hit in scored {
                    let rec = hit.record;
                    let mut line = format!(
                        "- [{}] {}: trigger=`{}` | fix=`{}`",
                        rec.kind.as_str(),
                        rec.title,
                        rec.trigger_condition,
                        rec.recommended_fix
                    );
                    if let Some(pos) = rec.positive_snippet.as_deref().filter(|s| !s.is_empty()) {
                        let _ = write!(line, " | exemplar=`{}`", truncate_chars(pos, 180));
                    }
                    lines.push(state.redactor.redact(&line));
                }
                reminders.push(lines.join("\n"));
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(
                    error = %state.redactor.redact(&err.to_string()),
                    "per-track cognitive memory query failed; proceeding without memories"
                );
            }
        }
    }

    match memory
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id: Some("default".to_string()),
            exclude_worktree_id: query.exclude_worktree_id,
            include_archived: false,
            now_ms: unix_epoch_ms_i64(),
        })
        .await
    {
        Ok(entries) if !entries.is_empty() => {
            let mut lines = vec!["[Parallel Blackboard]".to_string()];
            for entry in entries {
                let paths = if entry.affected_paths.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", entry.affected_paths.join(", "))
                };
                lines.push(state.redactor.redact(&format!(
                    "- [{}]{}: {}",
                    entry.worktree_id, paths, entry.summary
                )));
            }
            reminders.push(lines.join("\n"));
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(
                error = %state.redactor.redact(&err.to_string()),
                "per-track blackboard query failed; proceeding without blackboard entries"
            );
        }
    }

    reminders
}
