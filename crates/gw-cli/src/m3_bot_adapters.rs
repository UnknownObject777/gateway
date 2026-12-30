use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gw_bots::{
    AnchoredMemoryItem, ApprovedPseudonymRule, BotError, CompletedWorktreeScope,
    DiclPromotionPayload, DiclPromotionSink, MemoryMaintenanceTarget, PseudonymRuleSink,
};
use gw_core::ProjectClassification;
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
                title: String::new(),
                classification: ProjectClassification::InternalL2,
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
        let pruned = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.prune_blackboard(now_ms, &branches).await })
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
