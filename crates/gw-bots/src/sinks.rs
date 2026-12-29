use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use gw_core::{ProjectClassification, TrackHealthRegistry};
use serde::{Deserialize, Serialize};

use crate::error::BotError;
use crate::model::{ApprovedPseudonymRule, ApprovedRouteOverride, DiclPromotionPayload};

#[derive(Debug)]
struct InMemorySinkBuffer<T> {
    label: &'static str,
    items: Mutex<Vec<T>>,
    fail_next: AtomicBool,
}

impl<T: Clone> InMemorySinkBuffer<T> {
    const fn new(label: &'static str) -> Self {
        Self {
            label,
            items: Mutex::new(Vec::new()),
            fail_next: AtomicBool::new(false),
        }
    }

    fn set_fail_next(&self, fail: bool) {
        self.fail_next.store(fail, Ordering::SeqCst);
    }

    fn snapshot(&self) -> Vec<T> {
        self.items.lock().map_or_default(|g| g.clone())
    }

    fn mutate(&self, mutator: impl FnOnce(&mut Vec<T>)) -> Result<(), BotError> {
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(BotError::SinkFailed(format!(
                "simulated {} failure",
                self.label
            )));
        }
        let mut guard = self
            .items
            .lock()
            .map_err(|_| BotError::SinkFailed(format!("{} mutex poisoned", self.label)))?;
        mutator(&mut guard);
        Ok(())
    }
}

/// Decoupled seam invoked when a `dicl_promotion` proposal is approved.
/// Implemented in `M3-T4` by `gw-memory`'s `MemoryBackend` (`DiclExemplar` insertion).
pub trait DiclPromotionSink: Send + Sync {
    fn promote_dicl(
        &self,
        proposal_id: &str,
        payload: &DiclPromotionPayload,
        approved_at_ms: i64,
    ) -> Result<(), BotError>;
}

/// Captured record inside [`InMemoryDiclPromotionSink`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedDiclRecord {
    pub proposal_id: String,
    pub payload: DiclPromotionPayload,
    pub approved_at_ms: i64,
}

/// Standalone / test adapter for [`DiclPromotionSink`].
#[derive(Debug)]
pub struct InMemoryDiclPromotionSink {
    buf: InMemorySinkBuffer<ApprovedDiclRecord>,
}

impl Default for InMemoryDiclPromotionSink {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryDiclPromotionSink {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: InMemorySinkBuffer::new("DiclPromotionSink"),
        }
    }

    pub fn set_fail_next(&self, fail: bool) {
        self.buf.set_fail_next(fail);
    }

    #[must_use]
    pub fn records(&self) -> Vec<ApprovedDiclRecord> {
        self.buf.snapshot()
    }
}

impl DiclPromotionSink for InMemoryDiclPromotionSink {
    fn promote_dicl(
        &self,
        proposal_id: &str,
        payload: &DiclPromotionPayload,
        approved_at_ms: i64,
    ) -> Result<(), BotError> {
        self.buf.mutate(|records| {
            records.push(ApprovedDiclRecord {
                proposal_id: proposal_id.to_string(),
                payload: payload.clone(),
                approved_at_ms,
            });
        })
    }
}

/// Decoupled seam invoked when a `pseudonym_rule` proposal is approved.
/// Implemented in `M3-T4` to hot-reload `gw-enterprise`'s `ReversiblePseudonymizer`.
pub trait PseudonymRuleSink: Send + Sync {
    fn on_pseudonym_rule_approved(&self, rule: &ApprovedPseudonymRule) -> Result<(), BotError>;
}

/// Standalone / test adapter for [`PseudonymRuleSink`].
#[derive(Debug)]
pub struct InMemoryPseudonymRuleSink {
    buf: InMemorySinkBuffer<ApprovedPseudonymRule>,
}

impl Default for InMemoryPseudonymRuleSink {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryPseudonymRuleSink {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: InMemorySinkBuffer::new("PseudonymRuleSink"),
        }
    }

    pub fn set_fail_next(&self, fail: bool) {
        self.buf.set_fail_next(fail);
    }

    #[must_use]
    pub fn rules(&self) -> Vec<ApprovedPseudonymRule> {
        self.buf.snapshot()
    }
}

impl PseudonymRuleSink for InMemoryPseudonymRuleSink {
    fn on_pseudonym_rule_approved(&self, rule: &ApprovedPseudonymRule) -> Result<(), BotError> {
        self.buf.mutate(|rules| rules.push(rule.clone()))
    }
}

/// Decoupled seam invoked when a `route_policy` proposal is approved.
pub trait RouteOverrideSink: Send + Sync {
    fn on_route_override_approved(
        &self,
        route_override: &ApprovedRouteOverride,
    ) -> Result<(), BotError>;
}

impl RouteOverrideSink for TrackHealthRegistry {
    fn on_route_override_approved(
        &self,
        route_override: &ApprovedRouteOverride,
    ) -> Result<(), BotError> {
        self.apply_route_override(
            &route_override.track_id,
            route_override.priority_override,
            route_override.demoted,
        );
        Ok(())
    }
}

/// Standalone / test adapter for [`RouteOverrideSink`].
#[derive(Debug)]
pub struct InMemoryRouteOverrideSink {
    buf: InMemorySinkBuffer<ApprovedRouteOverride>,
}

impl Default for InMemoryRouteOverrideSink {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryRouteOverrideSink {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: InMemorySinkBuffer::new("RouteOverrideSink"),
        }
    }

    pub fn set_fail_next(&self, fail: bool) {
        self.buf.set_fail_next(fail);
    }

    #[must_use]
    pub fn overrides(&self) -> Vec<ApprovedRouteOverride> {
        self.buf.snapshot()
    }
}

impl RouteOverrideSink for InMemoryRouteOverrideSink {
    fn on_route_override_approved(
        &self,
        route_override: &ApprovedRouteOverride,
    ) -> Result<(), BotError> {
        self.buf.mutate(|overrides| {
            overrides.retain(|existing| existing.track_id != route_override.track_id);
            overrides.push(route_override.clone());
        })
    }
}

/// Active memory anchor metadata inspected by `MemoryGardenerBot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchoredMemoryItem {
    pub memory_id: String,
    pub title: String,
    pub classification: ProjectClassification,
    pub anchor_paths: Vec<String>,
}

/// Completed card worktree/branch scope whose `Blackboard` broadcasts can be archived.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CompletedWorktreeScope {
    pub batch_id: String,
    pub worktree_id: String,
    pub branch_name: Option<String>,
}

/// Decoupled seam used by `MemoryGardenerBot` to audit stale `anchor_paths` and prune `Blackboard`.
/// Implemented in `M3-T4` by `gw-memory`'s `MemoryBackend`.
pub trait MemoryMaintenanceTarget: Send + Sync {
    fn list_active_memory_anchors(&self) -> Result<Vec<AnchoredMemoryItem>, BotError>;
    fn mark_memories_stale(&self, memory_ids: &[String], now_ms: i64) -> Result<usize, BotError>;
    fn prune_blackboard(
        &self,
        now_ms: i64,
        completed_scopes: &[CompletedWorktreeScope],
    ) -> Result<usize, BotError>;
}

#[derive(Debug, Clone)]
struct SimBlackboardItem {
    batch_id: String,
    worktree_id: String,
    branch_name: Option<String>,
    expires_at_ms: i64,
    archived: bool,
}

#[derive(Debug, Default)]
struct MaintenanceState {
    memories: Vec<AnchoredMemoryItem>,
    stale_ids: HashSet<String>,
    blackboard: Vec<SimBlackboardItem>,
}

/// Standalone / test adapter for [`MemoryMaintenanceTarget`].
#[derive(Debug, Default)]
pub struct InMemoryMaintenanceTarget {
    state: Mutex<MaintenanceState>,
}

impl InMemoryMaintenanceTarget {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_memory_anchor(&self, item: AnchoredMemoryItem) -> Result<(), BotError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| BotError::Storage("InMemoryMaintenanceTarget poisoned".to_string()))?;
        guard.memories.push(item);
        Ok(())
    }

    pub fn add_blackboard_entry(
        &self,
        batch_id: impl Into<String>,
        worktree_id: impl Into<String>,
        branch_name: Option<String>,
        expires_at_ms: i64,
    ) -> Result<(), BotError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| BotError::Storage("InMemoryMaintenanceTarget poisoned".to_string()))?;
        guard.blackboard.push(SimBlackboardItem {
            batch_id: batch_id.into(),
            worktree_id: worktree_id.into(),
            branch_name,
            expires_at_ms,
            archived: false,
        });
        Ok(())
    }

    #[must_use]
    pub fn stale_memory_ids(&self) -> Vec<String> {
        let Ok(guard) = self.state.lock() else {
            return Vec::new();
        };
        let mut ids: Vec<String> = guard.stale_ids.iter().cloned().collect();
        ids.sort();
        ids
    }

    #[must_use]
    pub fn active_blackboard_count(&self) -> usize {
        let Ok(guard) = self.state.lock() else {
            return 0;
        };
        guard.blackboard.iter().filter(|b| !b.archived).count()
    }
}

impl MemoryMaintenanceTarget for InMemoryMaintenanceTarget {
    fn list_active_memory_anchors(&self) -> Result<Vec<AnchoredMemoryItem>, BotError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| BotError::Storage("InMemoryMaintenanceTarget poisoned".to_string()))?;
        Ok(guard
            .memories
            .iter()
            .filter(|m| !guard.stale_ids.contains(&m.memory_id))
            .cloned()
            .collect())
    }

    fn mark_memories_stale(&self, memory_ids: &[String], _now_ms: i64) -> Result<usize, BotError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| BotError::Storage("InMemoryMaintenanceTarget poisoned".to_string()))?;
        let mut newly_marked = 0usize;
        for id in memory_ids {
            if guard.memories.iter().any(|m| &m.memory_id == id)
                && guard.stale_ids.insert(id.clone())
            {
                newly_marked += 1;
            }
        }
        Ok(newly_marked)
    }

    fn prune_blackboard(
        &self,
        now_ms: i64,
        completed_scopes: &[CompletedWorktreeScope],
    ) -> Result<usize, BotError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| BotError::Storage("InMemoryMaintenanceTarget poisoned".to_string()))?;
        let mut pruned = 0usize;
        for entry in &mut guard.blackboard {
            if entry.archived {
                continue;
            }
            let expired = entry.expires_at_ms <= now_ms;
            let scope_completed = completed_scopes.iter().any(|scope| {
                scope.batch_id == entry.batch_id
                    && (scope.worktree_id == entry.worktree_id
                        || (scope.branch_name.is_some() && scope.branch_name == entry.branch_name))
            });
            if expired || scope_completed {
                entry.archived = true;
                pruned += 1;
            }
        }
        Ok(pruned)
    }
}
