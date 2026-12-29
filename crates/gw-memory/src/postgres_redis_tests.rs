use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_vault::SecretRedactor;

use super::*;
use crate::domain::{MemoryKind, SluiceWatermark};
use crate::embedder::DeterministicHashEmbedder;

#[derive(Default)]
struct FakePgAndRedis {
    memories: Mutex<Vec<(MemoryRecord, String)>>,
    last_search: Mutex<Option<PgSearchParams>>,
    blackboard: Mutex<Vec<BlackboardEntry>>,
    pg_batch_reads: Mutex<u64>,
    redis_kv: Mutex<HashMap<String, (String, u64)>>,
    redis_del_log: Mutex<Vec<String>>,
    fail_pg_error: Mutex<Option<String>>,
    fail_redis_error: Mutex<Option<String>>,
}

impl PgBackendOps for FakePgAndRedis {
    fn upsert_memory(
        &self,
        record: MemoryRecord,
        vector_literal: String,
    ) -> MemoryFuture<'_, MemoryRecord> {
        Box::pin(async move {
            if let Some(err) = self.fail_pg_error.lock().expect("lock").clone() {
                return Err(MemoryError::Postgres(err));
            }
            self.memories
                .lock()
                .expect("lock")
                .push((record.clone(), vector_literal));
            Ok(record)
        })
    }

    fn search_memories(&self, params: PgSearchParams) -> MemoryFuture<'_, Vec<ScoredMemory>> {
        Box::pin(async move {
            if let Some(err) = self.fail_pg_error.lock().expect("lock").clone() {
                return Err(MemoryError::Postgres(err));
            }
            *self.last_search.lock().expect("lock") = Some(params.clone());
            let guard = self.memories.lock().expect("lock");
            let hits = guard
                .iter()
                .filter(|(m, _)| {
                    params
                        .allowed_classifications
                        .iter()
                        .any(|c| c == m.classification.as_header_value())
                })
                .map(|(m, _)| ScoredMemory {
                    record: m.clone(),
                    score: 0.9,
                    lexical_score: 0.9,
                    vector_score: 0.9,
                })
                .collect();
            Ok(hits)
        })
    }

    fn mark_stale<'a>(&'a self, _memory_ids: &'a [String], _now_ms: i64) -> MemoryFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn list_anchors(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn upsert_blackboard(&self, entry: BlackboardEntry) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async move {
            self.blackboard.lock().expect("lock").push(entry.clone());
            Ok(entry)
        })
    }

    fn fetch_active_batch_blackboard<'a>(
        &'a self,
        batch_id: &'a str,
        now_ms: i64,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async move {
            *self.pg_batch_reads.lock().expect("lock") += 1;
            let guard = self.blackboard.lock().expect("lock");
            Ok(guard
                .iter()
                .filter(|e| e.batch_id == batch_id && !e.archived && e.expires_at_ms > now_ms)
                .cloned()
                .collect())
        })
    }

    fn query_blackboard<'a>(
        &'a self,
        _query: &'a BlackboardQuery,
        _allowed_classifications: Vec<String>,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
    ) -> MemoryFuture<'a, (u64, Vec<String>)> {
        let branches = completed_branches.to_vec();
        Box::pin(async move {
            let mut guard = self.blackboard.lock().expect("lock");
            let mut count = 0_u64;
            let mut batches = Vec::new();
            for entry in guard.iter_mut() {
                if !entry.archived
                    && (entry.expires_at_ms <= now_ms
                        || entry
                            .branch_name
                            .as_ref()
                            .is_some_and(|b| branches.contains(b)))
                {
                    entry.archived = true;
                    count += 1;
                    batches.push(entry.batch_id.clone());
                }
            }
            Ok((count, batches))
        })
    }

    fn stats(&self, _now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async { Ok(MemoryStats::default()) })
    }
}

impl BlackboardRedisCache for FakePgAndRedis {
    fn get_json<'a>(&'a self, key: &'a str) -> MemoryFuture<'a, Option<String>> {
        Box::pin(async move {
            if let Some(err) = self.fail_redis_error.lock().expect("lock").clone() {
                return Err(MemoryError::Redis(err));
            }
            Ok(self
                .redis_kv
                .lock()
                .expect("lock")
                .get(key)
                .map(|(v, _)| v.clone()))
        })
    }

    fn psetex_json<'a>(
        &'a self,
        key: &'a str,
        ttl_ms: u64,
        payload: &'a str,
    ) -> MemoryFuture<'a, ()> {
        Box::pin(async move {
            self.redis_kv
                .lock()
                .expect("lock")
                .insert(key.to_string(), (payload.to_string(), ttl_ms));
            Ok(())
        })
    }

    fn del_keys<'a>(&'a self, keys: &'a [String]) -> MemoryFuture<'a, ()> {
        let ks = keys.to_vec();
        Box::pin(async move {
            let mut kv = self.redis_kv.lock().expect("lock");
            let mut log = self.redis_del_log.lock().expect("lock");
            for k in ks {
                kv.remove(&k);
                log.push(k);
            }
            Ok(())
        })
    }
}

fn build_fake_store() -> (Arc<FakePgAndRedis>, Arc<dyn MemoryBackend>) {
    let fake = Arc::new(FakePgAndRedis::default());
    let redactor = Arc::new(SecretRedactor::new());
    redactor
        .register_secret("dummy-pg-secret-999")
        .expect("register secret");
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store: Arc<dyn MemoryBackend> = Arc::new(PostgresRedisMemoryStore::with_backends(
        Arc::clone(&fake) as Arc<dyn PgBackendOps>,
        Some(Arc::clone(&fake) as Arc<dyn BlackboardRedisCache>),
        redactor,
        embedder,
    ));
    (fake, store)
}

#[tokio::test]
async fn postgres_redis_store_pushes_sluice_sql_and_scrubs_memories() {
    let (fake, store) = build_fake_store();

    store
        .record_memory(RecordMemoryInput {
            id: Some("pg_mem_1".to_string()),
            project_id: "ent_proj".to_string(),
            classification: ProjectClassification::InternalL2,
            kind: MemoryKind::Pitfall,
            scene: Some(WorkflowScene::Review),
            title: "pgvector index rule".to_string(),
            trigger_condition: "enterprise search".to_string(),
            error_pattern: "leaked dummy-pg-secret-999".to_string(),
            recommended_fix: "push classification predicate".to_string(),
            negative_snippet: None,
            positive_snippet: None,
            anchor_paths: vec![],
            now_ms: 1_000,
        })
        .await
        .expect("record pg memory");

    let hits = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::Verified3rd,
            ),
            query: "pgvector classification".to_string(),
            project_id: Some("ent_proj".to_string()),
            kinds: Some(vec![MemoryKind::Pitfall]),
            scene: Some(WorkflowScene::Review),
            include_stale: false,
            limit: 3,
        })
        .await
        .expect("search pg memories");
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].record.error_pattern.contains("dummy-pg-secret-999"));

    let captured = fake
        .last_search
        .lock()
        .expect("lock")
        .clone()
        .expect("captured search");
    assert_eq!(
        captured.allowed_classifications,
        vec!["public_L1".to_string(), "internal_L2".to_string()]
    );
    assert_eq!(captured.query_dim, Some(64));
    assert!(captured
        .vector_literal
        .as_deref()
        .is_some_and(|v| v.starts_with('[') && v.ends_with(']')));

    store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::Verified3rd,
            ),
            query: " :: ** () ".to_string(),
            project_id: Some("ent_proj".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 3,
        })
        .await
        .expect("punctuation-only pg query must succeed");
    let punct_captured = fake
        .last_search
        .lock()
        .expect("lock")
        .clone()
        .expect("captured punctuation search");
    assert_eq!(punct_captured.tsquery, "");
    assert_eq!(punct_captured.query_dim, Some(64));
}

#[tokio::test]
async fn postgres_redis_store_enforces_redis_cache_ttl_invalidation_and_watermark() {
    let (fake, store) = build_fake_store();

    for (id, cls, ttl_ms, branch) in [
        ("bb_1", ProjectClassification::PublicL1, 600_000, "feat/a"),
        ("bb_2", ProjectClassification::InternalL2, 120_000, "feat/b"),
        ("bb_3", ProjectClassification::SecretL3, 500_000, "feat/c"),
    ] {
        store
            .post_blackboard(PostBlackboardInput {
                id: Some(id.to_string()),
                batch_id: "batch_ent".to_string(),
                worktree_id: format!("wt_{id}"),
                branch_name: Some(branch.to_string()),
                classification: cls,
                summary: format!("change {id}"),
                affected_paths: vec![],
                ttl_ms,
                now_ms: 10_000,
            })
            .await
            .expect("post blackboard");
    }
    assert_eq!(fake.redis_del_log.lock().expect("lock").len(), 3);

    // Miss -> PSETEX with min_remaining (120_000 - 5_000 = 115_000) and withhold L3 for Verified3rd
    let l2_list = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::Verified3rd,
            ),
            batch_id: Some("batch_ent".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 15_000,
        })
        .await
        .expect("list miss -> populate cache");
    assert_eq!(l2_list.len(), 2);
    assert_eq!(*fake.pg_batch_reads.lock().expect("lock"), 1);
    let (_, cached_ttl) = fake
        .redis_kv
        .lock()
        .expect("lock")
        .get("gw:blackboard:batch_ent")
        .cloned()
        .expect("cached entry");
    assert_eq!(cached_ttl, 115_000);

    // Hit -> UntrustedRelay still sees ONLY PublicL1 without touching Postgres
    let relay_list = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::UntrustedRelay,
            ),
            batch_id: Some("batch_ent".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 15_000,
        })
        .await
        .expect("list hit with untrusted relay sluice");
    assert_eq!(*fake.pg_batch_reads.lock().expect("lock"), 1);
    assert_eq!(relay_list.len(), 1);
    assert_eq!(relay_list[0].id, "bb_1");

    // Post-cache expiry check at t=135_000 filters out bb_2 (expires at 130_000)
    let after_bb2_expiry = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::Verified3rd,
            ),
            batch_id: Some("batch_ent".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 135_000,
        })
        .await
        .expect("list hit after bb_2 expiry");
    assert_eq!(after_bb2_expiry.len(), 1);
    assert_eq!(after_bb2_expiry[0].id, "bb_1");

    // Prune invalidates Redis cache via DEL
    let pruned = store
        .prune_blackboard(135_000, &["feat/c".to_string()])
        .await
        .expect("prune");
    assert_eq!(pruned, 2);
    assert!(!fake
        .redis_kv
        .lock()
        .expect("lock")
        .contains_key("gw:blackboard:batch_ent"));
}

#[tokio::test]
async fn postgres_redis_store_caps_blackboard_redis_cache_ttl_at_five_minutes() {
    let (fake, store) = build_fake_store();
    store
        .post_blackboard(PostBlackboardInput {
            id: Some("bb_long".to_string()),
            batch_id: "batch_cap".to_string(),
            worktree_id: "wt_long".to_string(),
            branch_name: Some("feat/long".to_string()),
            classification: ProjectClassification::PublicL1,
            summary: "long-lived broadcast".to_string(),
            affected_paths: vec![],
            ttl_ms: 900_000,
            now_ms: 10_000,
        })
        .await
        .expect("post long-lived blackboard");

    let hits = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::PublicL1,
                RouteTrustLevel::UntrustedRelay,
            ),
            batch_id: Some("batch_cap".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 15_000,
        })
        .await
        .expect("list blackboard");
    assert_eq!(hits.len(), 1);
    let (_, capped_ttl) = fake
        .redis_kv
        .lock()
        .expect("lock")
        .get("gw:blackboard:batch_cap")
        .cloned()
        .expect("cached entry");
    assert_eq!(capped_ttl, 300_000);
}

#[tokio::test]
async fn postgres_redis_store_scrubs_active_batch_before_writing_to_redis_cache() {
    let fake = Arc::new(FakePgAndRedis::default());
    let post_write_secret = "dummy-postwrite-redis-secret-7777";
    fake.blackboard.lock().expect("lock").push(BlackboardEntry {
        id: "bb_raw".to_string(),
        batch_id: "batch_scrub".to_string(),
        worktree_id: "wt_raw".to_string(),
        branch_name: Some(format!("fix/{post_write_secret}")),
        classification: ProjectClassification::InternalL2,
        summary: format!("legacy row containing {post_write_secret}"),
        affected_paths: vec![format!("configs/{post_write_secret}.yaml")],
        archived: false,
        expires_at_ms: 90_000,
        created_at_ms: 10_000,
    });

    let redactor = Arc::new(SecretRedactor::new());
    redactor
        .register_secret(post_write_secret)
        .expect("register post-write secret");
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store: Arc<dyn MemoryBackend> = Arc::new(PostgresRedisMemoryStore::with_backends(
        Arc::clone(&fake) as Arc<dyn PgBackendOps>,
        Some(Arc::clone(&fake) as Arc<dyn BlackboardRedisCache>),
        redactor,
        embedder,
    ));

    let hits = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::InternalL2,
                RouteTrustLevel::Verified3rd,
            ),
            batch_id: Some("batch_scrub".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 15_000,
        })
        .await
        .expect("populate redis cache from legacy pg row");
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].summary.contains(post_write_secret));

    let (cached_json, _) = fake
        .redis_kv
        .lock()
        .expect("lock")
        .get("gw:blackboard:batch_scrub")
        .cloned()
        .expect("redis cached payload");
    assert!(
        !cached_json.contains(post_write_secret),
        "raw secret must never be written into Redis PSETEX payload"
    );
    assert!(cached_json.contains(gw_vault::REDACTION_MARKER));
}

#[tokio::test]
async fn postgres_redis_store_scrubs_runtime_postgres_and_redis_errors() {
    let (fake, store) = build_fake_store();
    *fake.fail_pg_error.lock().expect("lock") =
        Some("auth error for password=dummy-pg-secret-999 on query".to_string());

    let pg_err = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::PublicL1,
                RouteTrustLevel::UntrustedRelay,
            ),
            query: "test".to_string(),
            project_id: None,
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect_err("expected pg failure");
    let pg_msg = pg_err.to_string();
    assert!(!pg_msg.contains("dummy-pg-secret-999"));
    assert!(pg_msg.contains(gw_vault::REDACTION_MARKER));

    *fake.fail_pg_error.lock().expect("lock") = None;
    *fake.fail_redis_error.lock().expect("lock") =
        Some("NOAUTH redis://:dummy-pg-secret-999@127.0.0.1:6379".to_string());

    let redis_err = store
        .list_blackboard(BlackboardQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::InternalL2,
                RouteTrustLevel::Verified3rd,
            ),
            batch_id: Some("batch_err".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 1_000,
        })
        .await
        .expect_err("expected redis failure");
    let redis_msg = redis_err.to_string();
    assert!(!redis_msg.contains("dummy-pg-secret-999"));
    assert!(redis_msg.contains(gw_vault::REDACTION_MARKER));
}
