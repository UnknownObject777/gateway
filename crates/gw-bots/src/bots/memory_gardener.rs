use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use gw_vault::SecretRedactor;

use super::BotStepStats;
use crate::approval::is_symlink_or_reparse;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{MorningBrief, ProposalStatus};
use crate::sinks::{CompletedWorktreeScope, MemoryMaintenanceTarget};
use crate::store::ProposalStore;

const TWENTY_FOUR_HOURS_MS: i64 = 86_400_000;

/// `Memory Gardener Bot`: prunes expired/completed `Blackboard` broadcasts, marks broken workspace
/// `anchor_paths` stale, and compiles a structured `MorningBrief` into `bot_runs`.
#[derive(Debug)]
pub(crate) struct MemoryGardenerBot {
    workspace_root: PathBuf,
}

impl Default for MemoryGardenerBot {
    fn default() -> Self {
        Self::new(PathBuf::from("."))
    }
}

impl MemoryGardenerBot {
    #[must_use]
    pub(crate) const fn new(workspace_root: PathBuf) -> Self {
        Self { workspace_root }
    }

    pub(crate) fn set_workspace_root(&mut self, workspace_root: PathBuf) {
        self.workspace_root = workspace_root;
    }

    pub(crate) fn run(
        &self,
        events: &[GatewayRuntimeEvent],
        target: &dyn MemoryMaintenanceTarget,
        store: &ProposalStore,
        redactor: &SecretRedactor,
        now_ms: i64,
    ) -> Result<(BotStepStats, MorningBrief), BotError> {
        let mut events_processed = 0_u64;
        let mut completed_cards_processed = 0_usize;
        let mut completed_scopes = Vec::new();

        for event in events {
            let GatewayRuntimeEvent::KanbanCardCompleted {
                worktree_id,
                branch_name,
                batch_id,
                ..
            } = event
            else {
                continue;
            };
            events_processed += 1;
            completed_cards_processed += 1;
            completed_scopes.push(CompletedWorktreeScope {
                batch_id: batch_id.clone(),
                worktree_id: worktree_id.clone(),
                branch_name: branch_name.clone(),
            });
        }

        // 1. Archive expired and completed-branch Blackboard broadcasts
        let pruned_blackboard_entries = target.prune_blackboard(now_ms, &completed_scopes)?;

        // 2. Audit active memory anchor_paths against workspace_root on disk
        let active_anchors = target.list_active_memory_anchors()?;
        let mut stale_ids = Vec::new();
        let mut broken_set = BTreeSet::new();

        for item in active_anchors {
            if item.anchor_paths.is_empty() {
                continue;
            }
            let mut item_broken = false;
            for rel_anchor in &item.anchor_paths {
                if !is_existing_confined_anchor(&self.workspace_root, rel_anchor) {
                    item_broken = true;
                    broken_set.insert(redactor.redact(rel_anchor));
                }
            }
            if item_broken {
                stale_ids.push(item.memory_id);
            }
        }

        let stale_memories_marked = if stale_ids.is_empty() {
            0
        } else {
            target.mark_memories_stale(&stale_ids, now_ms)?
        };

        let pending_proposals_count = store.list_proposals(Some(ProposalStatus::Pending))?.len();
        let since_ms = now_ms.saturating_sub(TWENTY_FOUR_HOURS_MS);
        let total_alerts_last_24h = store.count_alerts_since(since_ms)?;

        let broken_anchor_paths: Vec<String> = broken_set.into_iter().collect();
        let headline = redactor.redact(&format!(
            "Pruned {pruned_blackboard_entries} Blackboard item(s), marked {stale_memories_marked} stale memory item(s), {pending_proposals_count} proposal(s) awaiting human approval"
        ));

        let brief = MorningBrief {
            generated_at_ms: now_ms,
            pruned_blackboard_entries,
            stale_memories_marked,
            broken_anchor_paths,
            completed_cards_processed,
            pending_proposals_count,
            total_alerts_last_24h,
            headline: headline.clone(),
        };

        Ok((
            BotStepStats {
                events_processed,
                proposals_created: 0,
                alerts_raised: 0,
                summary: headline,
            },
            brief,
        ))
    }
}

fn is_existing_confined_anchor(workspace_root: &Path, anchor_path: &str) -> bool {
    let trimmed = anchor_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return false;
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute() {
        return false;
    }
    let Ok(canon_root) = fs::canonicalize(workspace_root) else {
        return false;
    };

    let mut current = canon_root.clone();
    let mut saw_normal = false;
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(segment) => {
                saw_normal = true;
                current.push(segment);
                let Ok(meta) = fs::symlink_metadata(&current) else {
                    return false;
                };
                if meta.file_type().is_symlink() || is_symlink_or_reparse(&meta) {
                    return false;
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    if !saw_normal {
        return false;
    }

    let Ok(canon_target) = fs::canonicalize(&current) else {
        return false;
    };
    canon_target.starts_with(&canon_root)
}
