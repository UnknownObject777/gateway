use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gw_bots::{
    AnchoredMemoryItem, ApprovedPseudonymRule, BotError, CompletedWorktreeScope,
    DiclPromotionPayload, DiclPromotionSink, MemoryMaintenanceTarget, PseudonymRuleSink,
};
use gw_enterprise::ReversiblePseudonymizer;
use gw_memory::{MemoryBackend, MemoryError, MemoryKind, RecordMemoryInput};

type BoxStaticMemoryResult<T> = Pin<Box<dyn Future<Output = Result<T, MemoryError>> + Send>>;

fn run_memory_sync<T, F>(backend: Arc<dyn MemoryBackend>, op: F) -> Result<T, BotError>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn MemoryBackend>) -> BoxStaticMemoryResult<T> + Send + 'static,
{
    let outer_multi_handle = tokio::runtime::Handle::try_current()
        .ok()
        .filter(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);

    std::thread::spawn(move || {
        if let Some(handle) = outer_multi_handle {
            handle
                .block_on(op(backend))
                .map_err(|err| BotError::SinkFailed(err.to_string()))
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| {
                    BotError::SinkFailed(format!("tokio helper runtime failed: {err}"))
                })?;
            rt.block_on(op(backend))
                .map_err(|err| BotError::SinkFailed(err.to_string()))
        }
    })
    .join()
    .map_err(|_| BotError::SinkFailed("memory sync worker thread panicked".to_string()))?
}

/// Bridges synchronous `gw-bots` traits (`DiclPromotionSink` & `MemoryMaintenanceTarget`)
/// onto the async `gw-memory` `MemoryBackend`.
pub(crate) struct MemoryBackendBotAdapter(pub(crate) Arc<dyn MemoryBackend>);

impl DiclPromotionSink for MemoryBackendBotAdapter {
    fn promote_dicl(
        &self,
        proposal_id: &str,
        payload: &DiclPromotionPayload,
        approved_at_ms: i64,
    ) -> Result<(), BotError> {
        let input = RecordMemoryInput {
            id: Some(format!("mem_dicl_{proposal_id}")),
            project_id: payload.project_id.clone(),
            classification: payload.classification,
            kind: MemoryKind::DiclExemplar,
            scene: payload.scene,
            title: payload.title.clone(),
            trigger_condition: payload.trigger_condition.clone(),
            error_pattern: payload.error_pattern.clone(),
            recommended_fix: payload.recommended_fix.clone(),
            negative_snippet: Some(payload.negative_snippet.clone()),
            positive_snippet: Some(payload.positive_snippet.clone()),
            anchor_paths: payload.anchor_paths.clone(),
            now_ms: approved_at_ms,
        };
        run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.record_memory(input).await.map(|_| ()) })
        })
    }
}

impl MemoryMaintenanceTarget for MemoryBackendBotAdapter {
    fn list_active_memory_anchors(&self) -> Result<Vec<AnchoredMemoryItem>, BotError> {
        let candidates = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.list_anchor_candidates().await })
        })?;
        Ok(candidates
            .into_iter()
            .map(|c| AnchoredMemoryItem {
                memory_id: c.id,
                anchor_paths: c.anchor_paths,
            })
            .collect())
    }

    fn mark_memories_stale(&self, memory_ids: &[String], now_ms: i64) -> Result<usize, BotError> {
        let ids = memory_ids.to_vec();
        let marked = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.mark_stale_memories(&ids, now_ms).await })
        })?;
        Ok(usize::try_from(marked).unwrap_or(usize::MAX))
    }

    fn prune_blackboard(
        &self,
        now_ms: i64,
        completed_scopes: &[CompletedWorktreeScope],
    ) -> Result<usize, BotError> {
        let branches: Vec<String> = completed_scopes
            .iter()
            .filter_map(|scope| scope.branch_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let worktrees: Vec<String> = completed_scopes
            .iter()
            .map(|scope| scope.worktree_id.trim())
            .filter(|s| !s.is_empty() && *s != "default")
            .map(ToOwned::to_owned)
            .collect();
        let pruned = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move {
                backend
                    .prune_blackboard(now_ms, &branches, &worktrees)
                    .await
            })
        })?;
        Ok(usize::try_from(pruned).unwrap_or(usize::MAX))
    }
}

/// Hot-reloads approved `pseudonym_rule` proposals into `ReversiblePseudonymizer`.
pub(crate) struct PseudonymizerRuleSink(pub(crate) Arc<ReversiblePseudonymizer>);

impl PseudonymRuleSink for PseudonymizerRuleSink {
    fn on_pseudonym_rule_approved(&self, rule: &ApprovedPseudonymRule) -> Result<(), BotError> {
        self.0
            .register_rule(rule.rule_kind, &rule.pattern)
            .map_err(|err| BotError::SinkFailed(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use gw_bots::{
        BotEventBus, BotKind, ForegroundActivityTracker, GatewayRuntimeEvent, ProposalStore,
        ScavengerBotRuntime, ScavengerPolicy,
    };
    use gw_core::{ProjectClassification, RouteTrustLevel};
    use gw_memory::{
        BlackboardQuery, DeterministicHashEmbedder, PostBlackboardInput, SluiceWatermark,
        SqliteMemoryStore,
    };
    use gw_vault::SecretRedactor;
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn memory_gardener_prunes_blackboard_entries_for_completed_worktree_id_on_sqlite() {
        let tmp = TempDir::new().expect("tempdir");
        let db_path = tmp.path().join("gardener_wt.db");
        let redactor = Arc::new(SecretRedactor::new());
        let embedder = Arc::new(DeterministicHashEmbedder::default());
        let sqlite_store = Arc::new(
            SqliteMemoryStore::open(&db_path, Arc::clone(&redactor), embedder)
                .expect("open sqlite memory"),
        );

        // Post two unexpired Blackboard broadcasts WITHOUT branch_name (matching real MCP/REST usage):
        // one for `wt_card_done` and one for `wt_still_active`.
        sqlite_store
            .post_blackboard(PostBlackboardInput {
                id: Some("bb_wt_done".to_string()),
                batch_id: "default".to_string(),
                worktree_id: "wt_card_done".to_string(),
                branch_name: None,
                classification: ProjectClassification::InternalL2,
                summary: "Completed worktree interface broadcast".to_string(),
                affected_paths: vec!["crates/gw-proxy/src/api.rs".to_string()],
                ttl_ms: 60_000,
                now_ms: 1_000,
            })
            .await
            .expect("post bb_wt_done");
        sqlite_store
            .post_blackboard(PostBlackboardInput {
                id: Some("bb_wt_active".to_string()),
                batch_id: "default".to_string(),
                worktree_id: "wt_still_active".to_string(),
                branch_name: None,
                classification: ProjectClassification::InternalL2,
                summary: "Peer active worktree broadcast".to_string(),
                affected_paths: vec!["crates/gw-mcp/src/lib.rs".to_string()],
                ttl_ms: 60_000,
                now_ms: 1_000,
            })
            .await
            .expect("post bb_wt_active");

        let event_bus = Arc::new(BotEventBus::new());
        assert!(
            event_bus.publish_non_blocking(GatewayRuntimeEvent::KanbanCardCompleted {
                card_id: "card_wt_1".to_string(),
                worktree_id: "wt_card_done".to_string(),
                branch_name: None,
                batch_id: "default".to_string(),
                classification: ProjectClassification::InternalL2,
            })
        );

        let proposal_store =
            ProposalStore::open(&db_path, Arc::clone(&redactor)).expect("open proposal store");
        let runtime = ScavengerBotRuntime::new(
            event_bus,
            ForegroundActivityTracker::new(),
            ScavengerPolicy::default(),
            proposal_store,
            Arc::clone(&redactor),
        )
        .with_memory_maintenance(Arc::new(MemoryBackendBotAdapter(
            Arc::clone(&sqlite_store) as Arc<dyn MemoryBackend>
        )))
        .with_workspace_root(tmp.path().to_path_buf());

        let report = runtime
            .run_cycle(Some(BotKind::MemoryGardener), true, 5_000)
            .await
            .expect("run memory_gardener");
        let brief = report.morning_brief.expect("morning brief");
        assert_eq!(brief.completed_cards_processed, 1);
        assert_eq!(
            brief.pruned_blackboard_entries, 1,
            "MemoryGardenerBot must prune Blackboard entry matching completed worktree_id"
        );

        let remaining = sqlite_store
            .list_blackboard(BlackboardQuery {
                watermark: SluiceWatermark::new(
                    ProjectClassification::SecretL3,
                    RouteTrustLevel::IntranetPrivate,
                ),
                batch_id: None,
                exclude_worktree_id: None,
                include_archived: false,
                now_ms: 5_000,
            })
            .await
            .expect("list active blackboard");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "bb_wt_active");
    }
}
