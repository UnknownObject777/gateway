use std::sync::Arc;

#[path = "postgres_redis_fake.rs"]
mod fake;

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};

use self::fake::{build_fake_store, wrap_fake_store, FakePgAndRedis};
use super::*;
use crate::domain::{MemoryKind, SluiceWatermark};

fn bb_input(
    id: &str,
    batch_id: &str,
    branch: &str,
    cls: ProjectClassification,
    ttl_ms: i64,
) -> PostBlackboardInput {
    PostBlackboardInput {
        id: Some(id.to_string()),
        batch_id: batch_id.to_string(),
        worktree_id: format!("wt_{id}"),
        branch_name: Some(branch.to_string()),
        classification: cls,
        summary: format!("change {id}"),
        affected_paths: vec![],
        ttl_ms,
        now_ms: 10_000,
    }
}

fn mem_query(
    cls: ProjectClassification,
    trust: RouteTrustLevel,
    query: &str,
    project_id: Option<&str>,
    kinds: Option<Vec<MemoryKind>>,
    scene: Option<WorkflowScene>,
) -> MemorySearchQuery {
    MemorySearchQuery {
        watermark: SluiceWatermark::new(cls, trust),
        query: query.to_string(),
        project_id: project_id.map(ToOwned::to_owned),
        kinds,
        scene,
        include_stale: false,
        limit: 3,
    }
}

fn bb_query(
    cls: ProjectClassification,
    trust: RouteTrustLevel,
    batch_id: &str,
    now_ms: i64,
) -> BlackboardQuery {
    BlackboardQuery {
        watermark: SluiceWatermark::new(cls, trust),
        batch_id: Some(batch_id.to_string()),
        exclude_worktree_id: None,
        include_archived: false,
        now_ms,
    }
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
        .search_memories(mem_query(
            ProjectClassification::SecretL3,
            RouteTrustLevel::Verified3rd,
            "pgvector classification",
            Some("ent_proj"),
            Some(vec![MemoryKind::Pitfall]),
            Some(WorkflowScene::Review),
        ))
        .await
        .expect("search pg memories");
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].record.error_pattern.contains("dummy-pg-secret-999"));

    let captured = fake.last_search.lock().expect("lock").clone().expect("hit");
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
        .search_memories(mem_query(
            ProjectClassification::SecretL3,
            RouteTrustLevel::Verified3rd,
            " :: ** () ",
            Some("ent_proj"),
            None,
            None,
        ))
        .await
        .expect("punctuation-only pg query must succeed");
    let punct_captured = fake.last_search.lock().expect("lock").clone().expect("hit");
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
            .post_blackboard(bb_input(id, "batch_ent", branch, cls, ttl_ms))
            .await
            .expect("post blackboard");
    }
    assert_eq!(fake.redis_del_log.lock().expect("lock").len(), 3);

    // Miss -> PSETEX with min_remaining (120_000 - 5_000 = 115_000) and withhold L3 for Verified3rd
    let l2_list = store
        .list_blackboard(bb_query(
            ProjectClassification::SecretL3,
            RouteTrustLevel::Verified3rd,
            "batch_ent",
            15_000,
        ))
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
        .list_blackboard(bb_query(
            ProjectClassification::SecretL3,
            RouteTrustLevel::UntrustedRelay,
            "batch_ent",
            15_000,
        ))
        .await
        .expect("list hit with untrusted relay sluice");
    assert_eq!(*fake.pg_batch_reads.lock().expect("lock"), 1);
    assert_eq!(relay_list.len(), 1);
    assert_eq!(relay_list[0].id, "bb_1");

    // Post-cache expiry check at t=135_000 filters out bb_2 (expires at 130_000)
    let after_bb2_expiry = store
        .list_blackboard(bb_query(
            ProjectClassification::SecretL3,
            RouteTrustLevel::Verified3rd,
            "batch_ent",
            135_000,
        ))
        .await
        .expect("list hit after bb_2 expiry");
    assert_eq!(after_bb2_expiry.len(), 1);
    assert_eq!(after_bb2_expiry[0].id, "bb_1");

    // Prune invalidates Redis cache via DEL
    let pruned = store
        .prune_blackboard(135_000, &["feat/c".to_string()], &[])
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
        .post_blackboard(bb_input(
            "bb_long",
            "batch_cap",
            "feat/long",
            ProjectClassification::PublicL1,
            900_000,
        ))
        .await
        .expect("post long-lived blackboard");

    let hits = store
        .list_blackboard(bb_query(
            ProjectClassification::PublicL1,
            RouteTrustLevel::UntrustedRelay,
            "batch_cap",
            15_000,
        ))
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

    let store = wrap_fake_store(Arc::clone(&fake), post_write_secret);

    let hits = store
        .list_blackboard(bb_query(
            ProjectClassification::InternalL2,
            RouteTrustLevel::Verified3rd,
            "batch_scrub",
            15_000,
        ))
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
        .search_memories(mem_query(
            ProjectClassification::PublicL1,
            RouteTrustLevel::UntrustedRelay,
            "test",
            None,
            None,
            None,
        ))
        .await
        .expect_err("expected pg failure");
    let pg_msg = pg_err.to_string();
    assert!(!pg_msg.contains("dummy-pg-secret-999"));
    assert!(pg_msg.contains(gw_vault::REDACTION_MARKER));

    *fake.fail_pg_error.lock().expect("lock") = None;
    *fake.fail_redis_error.lock().expect("lock") =
        Some("NOAUTH redis://:dummy-pg-secret-999@127.0.0.1:6379".to_string());

    let redis_err = store
        .list_blackboard(bb_query(
            ProjectClassification::InternalL2,
            RouteTrustLevel::Verified3rd,
            "batch_err",
            1_000,
        ))
        .await
        .expect_err("expected redis failure");
    let redis_msg = redis_err.to_string();
    assert!(!redis_msg.contains("dummy-pg-secret-999"));
    assert!(redis_msg.contains(gw_vault::REDACTION_MARKER));
}
