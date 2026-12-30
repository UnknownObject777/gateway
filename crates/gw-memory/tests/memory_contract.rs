use std::path::Path;
use std::sync::Arc;

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_memory::{
    BlackboardEntry, BlackboardQuery, DeterministicHashEmbedder, DistillationEvent,
    EmbeddingProvider, HttpOpenAiEmbedder, MemoryAnchorCandidate, MemoryBackend, MemoryFuture,
    MemoryKind, MemoryRecord, MemorySearchQuery, MemoryStats, PostBlackboardInput,
    PostgresRedisMemoryStore, RecordMemoryInput, ScoredMemory, SleepCycleWorker, SluiceWatermark,
    SqliteMemoryStore,
};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn sample_memory_input(
    id: &str,
    classification: ProjectClassification,
    kind: MemoryKind,
    scene: Option<WorkflowScene>,
    title: &str,
    error_pattern: &str,
    recommended_fix: &str,
    now_ms: i64,
) -> RecordMemoryInput {
    RecordMemoryInput {
        id: Some(id.to_string()),
        project_id: "proj_alpha".to_string(),
        classification,
        kind,
        scene,
        title: title.to_string(),
        trigger_condition: format!("when working on {title}"),
        error_pattern: error_pattern.to_string(),
        recommended_fix: recommended_fix.to_string(),
        negative_snippet: None,
        positive_snippet: None,
        anchor_paths: vec!["crates/gw-memory/src/lib.rs".to_string()],
        now_ms,
    }
}

#[test]
fn dyn_compatibility_check_for_memory_backend_and_embedding_provider() {
    fn accepts_backend(_b: Option<Arc<dyn MemoryBackend>>) {}
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    assert_eq!(embedder.dim(), 64);
    accepts_backend(None);
}

#[test]
fn sluice_watermark_enforces_all_27_classification_and_trust_combinations() {
    use ProjectClassification::{InternalL2, PublicL1, SecretL3};
    use RouteTrustLevel::{IntranetPrivate, UntrustedRelay, Verified3rd};

    let cases: &[(
        ProjectClassification,
        RouteTrustLevel,
        &[ProjectClassification],
    )] = &[
        (PublicL1, UntrustedRelay, &[PublicL1]),
        (PublicL1, Verified3rd, &[PublicL1]),
        (PublicL1, IntranetPrivate, &[PublicL1]),
        (InternalL2, UntrustedRelay, &[PublicL1]),
        (InternalL2, Verified3rd, &[PublicL1, InternalL2]),
        (InternalL2, IntranetPrivate, &[PublicL1, InternalL2]),
        (SecretL3, UntrustedRelay, &[PublicL1]),
        (SecretL3, Verified3rd, &[PublicL1, InternalL2]),
        (SecretL3, IntranetPrivate, &[PublicL1, InternalL2, SecretL3]),
    ];

    for (proj_cls, trust_lvl, expected_allowed) in cases {
        let watermark = SluiceWatermark::new(*proj_cls, *trust_lvl);
        for entry_cls in [PublicL1, InternalL2, SecretL3] {
            let should_allow = expected_allowed.contains(&entry_cls);
            assert_eq!(
                watermark.allows(entry_cls),
                should_allow,
                "mismatch for watermark=({proj_cls:?}, {trust_lvl:?}), entry={entry_cls:?}"
            );
        }
        assert_eq!(
            watermark.allowed_classifications().as_slice(),
            *expected_allowed
        );
    }
}

#[tokio::test]
async fn deterministic_hash_embedder_produces_normalized_semantic_vectors() {
    assert!(DeterministicHashEmbedder::new(0).is_err());

    let embedder = DeterministicHashEmbedder::default();
    assert_eq!(embedder.dim(), 64);

    let v1 = embedder
        .embed("rusqlite PRAGMA busy_timeout WAL database locked")
        .await
        .expect("embed v1");
    let v1_repeat = embedder
        .embed("rusqlite PRAGMA busy_timeout WAL database locked")
        .await
        .expect("embed repeat");
    assert_eq!(v1, v1_repeat, "must be 100% deterministic");
    assert_eq!(v1.len(), 64);

    let norm_sq: f64 = v1.iter().map(|x| f64::from(*x) * f64::from(*x)).sum();
    assert!((norm_sq - 1.0).abs() < 1e-5, "expected unit norm");

    let v_related = embedder
        .embed("SQLite busy_timeout before journal_mode WAL avoids database locked")
        .await
        .expect("embed related");
    let v_unrelated = embedder
        .embed("CSS grid flexbox tailwind button padding")
        .await
        .expect("embed unrelated");

    assert!(cosine(&v1, &v_related) > cosine(&v1, &v_unrelated) + 0.15);
}

#[tokio::test]
async fn http_openai_embedder_posts_to_v1_embeddings_and_normalizes_vector() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(header("authorization", "Bearer dummy-embed-token-001"))
        .and(body_json(json!({
            "model": "text-embedding-3-small",
            "input": "borrow checker lifetime error"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [{ "object": "embedding", "index": 0, "embedding": [3.0, 4.0, 0.0, 0.0] }]
        })))
        .mount(&server)
        .await;

    let redactor = Arc::new(SecretRedactor::new());
    let embedder = HttpOpenAiEmbedder::new(
        reqwest::Client::new(),
        format!("{}/v1", server.uri()),
        "text-embedding-3-small",
        Some("dummy-embed-token-001".to_string()),
        4,
        Arc::clone(&redactor),
    )
    .expect("construct http embedder");

    assert_eq!(embedder.dim(), 4);
    let vec = embedder
        .embed("borrow checker lifetime error")
        .await
        .expect("http embedding");
    assert_eq!(vec.len(), 4);
    assert!((vec[0] - 0.6).abs() < 1e-6);
    assert!((vec[1] - 0.8).abs() < 1e-6);

    let wrong_dim = HttpOpenAiEmbedder::new(
        reqwest::Client::new(),
        server.uri(),
        "text-embedding-3-small",
        Some("dummy-embed-token-001".to_string()),
        8,
        redactor,
    )
    .expect("construct wrong dim embedder");
    assert!(wrong_dim
        .embed("borrow checker lifetime error")
        .await
        .is_err());
}

#[tokio::test]
async fn http_openai_embedder_redacts_api_key_in_debug_and_upstream_error_responses() {
    let server = MockServer::start().await;
    let secret_token = "dummy-embed-secret-401-token";

    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(header("authorization", format!("Bearer {secret_token}")))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": {
                "message": format!("Incorrect API key provided: Bearer {secret_token}"),
                "type": "invalid_request_error"
            }
        })))
        .mount(&server)
        .await;

    let redactor = Arc::new(SecretRedactor::new());
    let embedder = HttpOpenAiEmbedder::new(
        reqwest::Client::new(),
        server.uri(),
        "text-embedding-3-small",
        Some(secret_token.to_string()),
        4,
        redactor,
    )
    .expect("construct http embedder with secret");

    let debug_repr = format!("{embedder:?}");
    assert!(
        !debug_repr.contains(secret_token),
        "Debug output leaked plaintext api_key: {debug_repr}"
    );
    assert!(debug_repr.contains("[REDACTED]"));

    let err = embedder
        .embed("test redaction on 401")
        .await
        .expect_err("401 response must return error");
    let err_msg = err.to_string();
    assert!(
        !err_msg.contains(secret_token),
        "upstream 401 error leaked plaintext api_key: {err_msg}"
    );
    assert!(err_msg.contains(REDACTION_MARKER));
}

async fn assert_watermark_row_set(
    store: &dyn MemoryBackend,
    watermark: SluiceWatermark,
    expected_mems: &[&str],
    expected_bbs: &[&str],
) {
    for q in ["sqlite wal busy_timeout", "   "] {
        let hits = store
            .search_memories(MemorySearchQuery {
                watermark,
                query: q.to_string(),
                project_id: Some("proj_alpha".to_string()),
                kinds: None,
                scene: None,
                include_stale: false,
                limit: 10,
            })
            .await
            .expect("search memories");
        let mut got_ids: Vec<&str> = hits.iter().map(|h| h.record.id.as_str()).collect();
        got_ids.sort_unstable();
        assert_eq!(
            got_ids.as_slice(),
            expected_mems,
            "query={q:?} {watermark:?}"
        );
    }

    let bb_hits = store
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id: Some("batch_sluice".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 2_000,
        })
        .await
        .expect("list blackboard");
    let mut got_bb: Vec<&str> = bb_hits.iter().map(|b| b.id.as_str()).collect();
    got_bb.sort_unstable();
    assert_eq!(got_bb.as_slice(), expected_bbs, "{watermark:?}");
}

#[tokio::test]
async fn sqlite_store_enforces_all_9_sluice_watermarks_on_memories_and_blackboard() {
    use ProjectClassification::{InternalL2, PublicL1, SecretL3};
    use RouteTrustLevel::{IntranetPrivate, UntrustedRelay, Verified3rd};

    let redactor = Arc::new(SecretRedactor::new());
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store: Arc<dyn MemoryBackend> =
        Arc::new(SqliteMemoryStore::open_in_memory(redactor, embedder).expect("open sqlite"));

    for (id, cls) in [
        ("mem_l1", PublicL1),
        ("mem_l2", InternalL2),
        ("mem_l3", SecretL3),
    ] {
        store
            .record_memory(sample_memory_input(
                id,
                cls,
                MemoryKind::Pitfall,
                None,
                &format!("shared sqlite wal rule {id}"),
                "database is locked",
                "set busy_timeout before WAL",
                1_000,
            ))
            .await
            .expect("record memory");
    }

    for (id, cls) in [
        ("bb_l1", PublicL1),
        ("bb_l2", InternalL2),
        ("bb_l3", SecretL3),
    ] {
        store
            .post_blackboard(PostBlackboardInput {
                id: Some(id.to_string()),
                batch_id: "batch_sluice".to_string(),
                worktree_id: format!("wt_{id}"),
                branch_name: Some(format!("feat/{id}")),
                classification: cls,
                summary: format!("updated MemoryBackend signature in {id}"),
                affected_paths: vec!["crates/gw-memory/src/lib.rs".to_string()],
                ttl_ms: 60_000,
                now_ms: 1_000,
            })
            .await
            .expect("post blackboard");
    }

    let matrix: &[(ProjectClassification, RouteTrustLevel, &[&str], &[&str])] = &[
        (PublicL1, UntrustedRelay, &["mem_l1"], &["bb_l1"]),
        (PublicL1, Verified3rd, &["mem_l1"], &["bb_l1"]),
        (PublicL1, IntranetPrivate, &["mem_l1"], &["bb_l1"]),
        (InternalL2, UntrustedRelay, &["mem_l1"], &["bb_l1"]),
        (
            InternalL2,
            Verified3rd,
            &["mem_l1", "mem_l2"],
            &["bb_l1", "bb_l2"],
        ),
        (
            InternalL2,
            IntranetPrivate,
            &["mem_l1", "mem_l2"],
            &["bb_l1", "bb_l2"],
        ),
        (SecretL3, UntrustedRelay, &["mem_l1"], &["bb_l1"]),
        (
            SecretL3,
            Verified3rd,
            &["mem_l1", "mem_l2"],
            &["bb_l1", "bb_l2"],
        ),
        (
            SecretL3,
            IntranetPrivate,
            &["mem_l1", "mem_l2", "mem_l3"],
            &["bb_l1", "bb_l2", "bb_l3"],
        ),
    ];

    for (proj_cls, trust, expected_mems, expected_bbs) in matrix {
        assert_watermark_row_set(
            store.as_ref(),
            SluiceWatermark::new(*proj_cls, *trust),
            expected_mems,
            expected_bbs,
        )
        .await;
    }
}

async fn seed_hybrid_test_memories(store: &SqliteMemoryStore) {
    store
        .record_memory(sample_memory_input(
            "mem_e0308",
            ProjectClassification::InternalL2,
            MemoryKind::Pitfall,
            Some(WorkflowScene::Refactor),
            "Rust E0308 mismatched types in async Pin<Box<dyn Future>>",
            r#"error[E0308]: "mismatched" * types (foo::bar) expected Pin<Box<dyn Future>>"#,
            "Box::pin(async move { ... }) so trait return type unifies across branches",
            1_000,
        ))
        .await
        .expect("record mem_e0308");

    store
        .record_memory(sample_memory_input(
            "mem_tutor",
            ProjectClassification::InternalL2,
            MemoryKind::TutorProfile,
            Some(WorkflowScene::Tutor),
            "Learner struggles with ownership borrowing",
            "cannot borrow x as mutable more than once",
            "Use visual stack/heap timeline diagrams before introducing lifetimes",
            2_000,
        ))
        .await
        .expect("record mem_tutor");

    store
        .record_memory(sample_memory_input(
            "mem_dicl",
            ProjectClassification::PublicL1,
            MemoryKind::DiclExemplar,
            None,
            "PowerShell 5.1 command chaining exemplar",
            "&& token is not a valid statement separator in Windows PowerShell 5.1",
            "Use semicolon ; and check $LASTEXITCODE instead of &&",
            3_000,
        ))
        .await
        .expect("record mem_dicl");
}

#[tokio::test]
async fn sqlite_hybrid_ranking_sanitizes_fts5_operators_and_supports_blank_fallback_and_stale_lifecycle(
) {
    let redactor = Arc::new(SecretRedactor::new());
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store = SqliteMemoryStore::open_in_memory(redactor, embedder).expect("open sqlite");
    seed_hybrid_test_memories(&store).await;

    let watermark = SluiceWatermark::new(
        ProjectClassification::InternalL2,
        RouteTrustLevel::Verified3rd,
    );

    let hits = store
        .search_memories(MemorySearchQuery {
            watermark,
            query: r#"error[E0308]: "mismatched" * types (foo::bar) AND NOT NEAR ~ ^ : - +"#
                .to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect("operator-heavy FTS5 query must succeed");
    assert_eq!(hits[0].record.id, "mem_e0308");
    assert!(hits[0].lexical_score > 0.0 && hits[0].vector_score > 0.0);

    let backend_ref: &dyn MemoryBackend = &store;
    let punct_hits = backend_ref
        .search_memories(MemorySearchQuery {
            watermark,
            query: " :: ** () ".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect("punctuation-only query must succeed without FTS5 syntax error");
    assert_eq!(punct_hits.len(), 3);
    assert!(punct_hits
        .iter()
        .all(|hit| hit.lexical_score.abs() < f64::EPSILON));

    let flash_refactor_hits = store
        .search_memories(MemorySearchQuery {
            watermark,
            query: "   ".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: Some(vec![MemoryKind::Pitfall, MemoryKind::DiclExemplar]),
            scene: Some(WorkflowScene::Refactor),
            include_stale: false,
            limit: 10,
        })
        .await
        .expect("blank fallback with multi-kind filter");
    let ids: Vec<&str> = flash_refactor_hits
        .iter()
        .map(|h| h.record.id.as_str())
        .collect();
    assert_eq!(ids, vec!["mem_dicl", "mem_e0308"]);

    assert_eq!(
        store.list_anchor_candidates().await.expect("anchors").len(),
        3
    );
    assert_eq!(
        store
            .mark_stale_memories(&["mem_e0308".to_string()], 4_000)
            .await
            .expect("mark stale"),
        1
    );

    let active_after = store
        .search_memories(MemorySearchQuery {
            watermark,
            query: "E0308 mismatched types".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect("search excluding stale");
    assert!(active_after.iter().all(|h| h.record.id != "mem_e0308"));

    let with_stale = store
        .search_memories(MemorySearchQuery {
            watermark,
            query: "E0308 mismatched types".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: true,
            limit: 5,
        })
        .await
        .expect("search including stale");
    assert_eq!(with_stale[0].record.id, "mem_e0308");
    assert!(with_stale[0].record.stale);
}

#[tokio::test]
async fn sqlite_blackboard_suppresses_self_worktree_and_prunes_expired_or_completed_branches() {
    let redactor = Arc::new(SecretRedactor::new());
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store = SqliteMemoryStore::open_in_memory(redactor, embedder).expect("open sqlite");

    for (id, wt, branch, ttl, now) in [
        ("bb_self", "wt_1", "feat/wt-1", 10_000, 1_000),
        ("bb_peer_short", "wt_2", "feat/wt-2", 2_000, 1_000),
        (
            "bb_peer_branch",
            "wt_3",
            "feat/merged-branch",
            20_000,
            1_500,
        ),
    ] {
        store
            .post_blackboard(PostBlackboardInput {
                id: Some(id.to_string()),
                batch_id: "wave_1".to_string(),
                worktree_id: wt.to_string(),
                branch_name: Some(branch.to_string()),
                classification: ProjectClassification::InternalL2,
                summary: format!("Interface update in {id}"),
                affected_paths: vec!["crates/gw-memory/src/lib.rs".to_string()],
                ttl_ms: ttl,
                now_ms: now,
            })
            .await
            .expect("post blackboard");
    }

    let watermark = SluiceWatermark::new(
        ProjectClassification::InternalL2,
        RouteTrustLevel::Verified3rd,
    );

    let active_t2000 = store
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id: Some("wave_1".to_string()),
            exclude_worktree_id: Some("wt_1".to_string()),
            include_archived: false,
            now_ms: 2_000,
        })
        .await
        .expect("list at t=2000");
    let ids_t2000: Vec<&str> = active_t2000.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids_t2000, vec!["bb_peer_branch", "bb_peer_short"]);

    let active_t3500 = store
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id: Some("wave_1".to_string()),
            exclude_worktree_id: Some("wt_1".to_string()),
            include_archived: false,
            now_ms: 3_500,
        })
        .await
        .expect("list at t=3500");
    let ids_t3500: Vec<&str> = active_t3500.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids_t3500, vec!["bb_peer_branch"]);

    let pruned = store
        .prune_blackboard(3_500, &["feat/merged-branch".to_string()], &[])
        .await
        .expect("prune blackboard");
    assert_eq!(pruned, 2);

    let stats = store.stats(3_500).await.expect("stats");
    assert_eq!(stats.active_blackboard_entries, 1);
    assert_eq!(stats.archived_blackboard_entries, 2);
}

fn verify_sqlite_disk_scrub_and_constraints(db_path: &Path, pre_write_secret: &str) {
    let raw_conn = rusqlite::Connection::open(db_path).expect("open raw sqlite");
    let journal_mode: String = raw_conn
        .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
        .expect("query journal_mode");
    assert_eq!(journal_mode.to_lowercase(), "wal");

    for sql in [
        "SELECT title || '|' || recommended_fix FROM memories WHERE id = 'mem_scrub'",
        "SELECT title || '|' || recommended_fix FROM memories_fts WHERE memory_id = 'mem_scrub'",
        "SELECT summary || '|' || affected_paths_json FROM blackboard_entries WHERE id = 'bb_scrub'",
    ] {
        let dump: String = raw_conn.query_row(sql, [], |row| row.get(0)).expect("raw row");
        assert!(!dump.contains(pre_write_secret), "secret hit disk in {sql}");
        assert!(dump.contains(REDACTION_MARKER));
    }

    assert!(raw_conn
        .execute(
            "INSERT INTO memories (id, project_id, classification, kind, scene, title, trigger_condition, error_pattern, recommended_fix, anchor_paths_json, stale, embedding_dim, embedding_blob, created_at_ms, updated_at_ms)
             VALUES ('bad_scene', 'default', 'public_L1', 'pitfall', 'invalid_scene', 't', 'tc', '', 'fix', '[]', 0, 4, X'00000000000000000000000000000000', 1, 1)",
            [],
        )
        .is_err());
    assert!(raw_conn
        .execute(
            "INSERT INTO memories (id, project_id, classification, kind, scene, title, trigger_condition, error_pattern, recommended_fix, anchor_paths_json, stale, embedding_dim, embedding_blob, created_at_ms, updated_at_ms)
             VALUES ('bad_dim', 'default', 'public_L1', 'pitfall', 'ask', 't', 'tc', '', 'fix', '[]', 0, 0, X'', 1, 1)",
            [],
        )
        .is_err());
}

#[tokio::test]
async fn sqlite_double_scrubs_secrets_before_disk_persistence_and_on_outbound_reads() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("memory_scrub.db");
    let pre_write_secret = "dummy-prewrite-secret-token-1111";
    let post_write_secret = "dummy-postwrite-secret-token-2222";

    let redactor = Arc::new(SecretRedactor::new());
    redactor
        .register_secret(pre_write_secret)
        .expect("register pre-write secret");
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store =
        SqliteMemoryStore::open(&db_path, Arc::clone(&redactor), embedder).expect("open file db");

    store
        .record_memory(sample_memory_input(
            "mem_scrub",
            ProjectClassification::InternalL2,
            MemoryKind::Pitfall,
            None,
            &format!("Auth failure with {pre_write_secret}"),
            &format!("Header leaked {post_write_secret}"),
            &format!("Rotate {pre_write_secret} and {post_write_secret}"),
            1_000,
        ))
        .await
        .expect("record memory with secrets");

    store
        .post_blackboard(PostBlackboardInput {
            id: Some("bb_scrub".to_string()),
            batch_id: "batch_sec".to_string(),
            worktree_id: "wt_sec".to_string(),
            branch_name: Some(format!("fix/{post_write_secret}")),
            classification: ProjectClassification::InternalL2,
            summary: format!("Scrubbed {pre_write_secret} and {post_write_secret}"),
            affected_paths: vec![format!("configs/{pre_write_secret}.yaml")],
            ttl_ms: 60_000,
            now_ms: 1_000,
        })
        .await
        .expect("post blackboard with secrets");

    verify_sqlite_disk_scrub_and_constraints(&db_path, pre_write_secret);

    redactor
        .register_secret(post_write_secret)
        .expect("register post-write secret");
    let watermark = SluiceWatermark::new(
        ProjectClassification::InternalL2,
        RouteTrustLevel::Verified3rd,
    );

    let mem_hits = store
        .search_memories(MemorySearchQuery {
            watermark,
            query: "   ".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect("read memories");
    let rec = &mem_hits[0].record;
    assert!(!rec.title.contains(pre_write_secret));
    assert!(!rec.error_pattern.contains(post_write_secret));
    assert!(!rec.recommended_fix.contains(post_write_secret));
    assert!(rec.error_pattern.contains(REDACTION_MARKER));

    let bb_hits = store
        .list_blackboard(BlackboardQuery {
            watermark,
            batch_id: Some("batch_sec".to_string()),
            exclude_worktree_id: None,
            include_archived: false,
            now_ms: 2_000,
        })
        .await
        .expect("read blackboard");
    assert!(!bb_hits[0].summary.contains(post_write_secret));
    assert!(!bb_hits[0]
        .branch_name
        .as_deref()
        .unwrap_or_default()
        .contains(post_write_secret));
}

#[tokio::test]
async fn postgres_redis_optional_live_integration_when_dsn_configured() {
    let Ok(pg_dsn) = std::env::var("GW_TEST_POSTGRES_DSN") else {
        return;
    };
    if pg_dsn.trim().is_empty() {
        return;
    }
    let redis_url = std::env::var("GW_TEST_REDIS_URL").ok();
    let redactor = Arc::new(SecretRedactor::new());
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store =
        PostgresRedisMemoryStore::connect(pg_dsn.trim(), redis_url.as_deref(), redactor, embedder)
            .await
            .expect("connect live postgres/redis");

    store
        .record_memory(sample_memory_input(
            "live_pg_mem_l2",
            ProjectClassification::InternalL2,
            MemoryKind::Pitfall,
            Some(WorkflowScene::Refactor),
            "Live pgvector hybrid roundtrip",
            "pgvector cosine distance operator",
            "Use unconstrained vector column with embedding_dim predicate",
            10_000,
        ))
        .await
        .expect("live pg record_memory");

    let allowed = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::InternalL2,
                RouteTrustLevel::Verified3rd,
            ),
            query: "pgvector cosine distance".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect("live pg search");
    assert!(allowed.iter().any(|h| h.record.id == "live_pg_mem_l2"));
}

fn enqueue_sample_sleep_events(worker: &SleepCycleWorker, secret: &str) {
    assert!(
        worker.enqueue_non_blocking(DistillationEvent::CardCompleted {
            project_id: "proj_sleep".to_string(),
            classification: ProjectClassification::SecretL3,
            scene: Some(WorkflowScene::Migration),
            card_title: "Migrate internal auth".to_string(),
            resolution_summary: format!(
                "Avoided leaking {secret} by routing through Credential Broker"
            ),
            pitfall_notes: Some("Never embed raw token in migration SQL".to_string()),
            anchor_paths: vec!["crates/gw-vault/src/lib.rs".to_string()],
            completed_at_ms: 10_000,
        })
    );
    assert!(
        worker.enqueue_non_blocking(DistillationEvent::ReviewRejected {
            project_id: "proj_sleep".to_string(),
            classification: ProjectClassification::InternalL2,
            scene: None,
            card_title: "Add SQLite writer".to_string(),
            rejection_reason: "PRAGMA journal_mode = WAL ran before busy_timeout".to_string(),
            recommended_fix: "Run PRAGMA busy_timeout = 5000 before PRAGMA journal_mode = WAL"
                .to_string(),
            anchor_paths: vec!["crates/gw-memory/src/sqlite.rs".to_string()],
            rejected_at_ms: 11_000,
        })
    );
    assert!(
        worker.enqueue_non_blocking(DistillationEvent::TutorSessionCompleted {
            project_id: "proj_sleep".to_string(),
            classification: ProjectClassification::PublicL1,
            topic: "Rust Send + Sync trait objects".to_string(),
            knowledge_gap: "Confused Pin<Box<dyn Future + Send>> lifetime bounds".to_string(),
            coaching_strategy: "Walk through desugared lifetime elision on async trait methods"
                .to_string(),
            anchor_paths: vec![],
            completed_at_ms: 12_000,
        })
    );
}

#[tokio::test]
async fn sleep_cycle_worker_distills_events_strictly_inheriting_classification_and_scrubbing_secrets(
) {
    let secret = "dummy-sleep-worker-secret-8888";
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register_secret(secret).expect("register secret");
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    let store: Arc<dyn MemoryBackend> = Arc::new(
        SqliteMemoryStore::open_in_memory(Arc::clone(&redactor), embedder).expect("open sqlite"),
    );

    let worker = SleepCycleWorker::spawn(Arc::clone(&store), Arc::clone(&redactor));
    enqueue_sample_sleep_events(&worker, secret);
    worker.flush().await.expect("flush sleep worker");
    assert_eq!(worker.distilled_count(), 3);
    assert_eq!(worker.dropped_events(), 0);

    let l1_hits = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::PublicL1,
                RouteTrustLevel::UntrustedRelay,
            ),
            query: "   ".to_string(),
            project_id: Some("proj_sleep".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 10,
        })
        .await
        .expect("l1 search");
    assert_eq!(l1_hits.len(), 1);
    assert_eq!(l1_hits[0].record.kind, MemoryKind::TutorProfile);
    assert_eq!(l1_hits[0].record.scene, Some(WorkflowScene::Tutor));

    let l2_hits = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::Verified3rd,
            ),
            query: "   ".to_string(),
            project_id: Some("proj_sleep".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 10,
        })
        .await
        .expect("l2 search");
    assert_eq!(l2_hits.len(), 2);

    let l3_hits = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::SecretL3,
                RouteTrustLevel::IntranetPrivate,
            ),
            query: "   ".to_string(),
            project_id: Some("proj_sleep".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 10,
        })
        .await
        .expect("l3 search");
    assert_eq!(l3_hits.len(), 3);
    assert!(l3_hits
        .iter()
        .all(|h| h.record.kind != MemoryKind::DiclExemplar));
    let secret_mem = l3_hits
        .iter()
        .find(|h| h.record.classification == ProjectClassification::SecretL3)
        .expect("find L3 memory");
    assert!(!secret_mem.record.recommended_fix.contains(secret));
    assert!(secret_mem.record.recommended_fix.contains(REDACTION_MARKER));

    worker.shutdown().await.expect("shutdown cleanly");
}

struct GateBlockedBackend {
    gate: Arc<tokio::sync::Notify>,
    started: Arc<tokio::sync::Notify>,
    recorded: std::sync::atomic::AtomicU64,
}

impl MemoryBackend for GateBlockedBackend {
    fn record_memory(&self, input: RecordMemoryInput) -> MemoryFuture<'_, MemoryRecord> {
        let gate = Arc::clone(&self.gate);
        let started = Arc::clone(&self.started);
        Box::pin(async move {
            started.notify_waiters();
            gate.notified().await;
            self.recorded
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(MemoryRecord {
                id: input.id.unwrap_or_else(|| "m".to_string()),
                project_id: input.project_id,
                classification: input.classification,
                kind: input.kind,
                scene: input.scene,
                title: input.title,
                trigger_condition: input.trigger_condition,
                error_pattern: input.error_pattern,
                recommended_fix: input.recommended_fix,
                negative_snippet: input.negative_snippet,
                positive_snippet: input.positive_snippet,
                anchor_paths: input.anchor_paths,
                stale: false,
                embedding_dim: 64,
                created_at_ms: input.now_ms,
                updated_at_ms: input.now_ms,
            })
        })
    }

    fn search_memories(&self, _query: MemorySearchQuery) -> MemoryFuture<'_, Vec<ScoredMemory>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn mark_stale_memories<'a>(
        &'a self,
        _memory_ids: &'a [String],
        _now_ms: i64,
    ) -> MemoryFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn list_anchor_candidates(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn post_blackboard(&self, _input: PostBlackboardInput) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async {
            Err(gw_memory::MemoryError::Validation(
                "unused in queue test".to_string(),
            ))
        })
    }

    fn list_blackboard(&self, _query: BlackboardQuery) -> MemoryFuture<'_, Vec<BlackboardEntry>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn prune_blackboard<'a>(
        &'a self,
        _now_ms: i64,
        _completed_branches: &'a [String],
        _completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn stats(&self, _now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async { Ok(MemoryStats::default()) })
    }
}

#[tokio::test]
async fn sleep_cycle_worker_never_blocks_when_bounded_queue_saturates() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let backend = Arc::new(GateBlockedBackend {
        gate: Arc::clone(&gate),
        started: Arc::clone(&started),
        recorded: std::sync::atomic::AtomicU64::new(0),
    });
    let redactor = Arc::new(SecretRedactor::new());
    let worker = SleepCycleWorker::spawn_with_capacity(
        Arc::clone(&backend) as Arc<dyn MemoryBackend>,
        redactor,
        2,
    );

    let mk_event = |idx: i64| DistillationEvent::ReviewRejected {
        project_id: "proj_sat".to_string(),
        classification: ProjectClassification::InternalL2,
        scene: Some(WorkflowScene::Review),
        card_title: format!("card {idx}"),
        rejection_reason: "reason".to_string(),
        recommended_fix: "fix".to_string(),
        anchor_paths: vec![],
        rejected_at_ms: idx,
    };

    let started_wait = started.notified();
    assert!(worker.enqueue_non_blocking(mk_event(0)));
    started_wait.await;

    let mut accepted = 1_u64;
    let mut rejected = 0_u64;
    for idx in 1..=10 {
        if worker.enqueue_non_blocking(mk_event(idx)) {
            accepted += 1;
        } else {
            rejected += 1;
        }
    }

    assert_eq!(accepted, 3);
    assert_eq!(rejected, 8);
    assert_eq!(worker.dropped_events(), 8);

    let release_task = {
        let gate_bg = Arc::clone(&gate);
        tokio::spawn(async move {
            loop {
                gate_bg.notify_waiters();
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
    };
    worker.flush().await.expect("flush accepted events");
    release_task.abort();
    assert_eq!(worker.distilled_count(), 3);
}

struct NanEmbeddingProvider;

impl EmbeddingProvider for NanEmbeddingProvider {
    fn dim(&self) -> usize {
        4
    }

    fn embed<'a>(&'a self, _text: &'a str) -> MemoryFuture<'a, Vec<f32>> {
        Box::pin(async { Ok(vec![0.5, f32::NAN, -0.25, 0.0]) })
    }
}

#[tokio::test]
async fn memory_backend_rejects_nan_embeddings_via_public_trait() {
    let redactor = Arc::new(SecretRedactor::new());
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(NanEmbeddingProvider);
    let store: Arc<dyn MemoryBackend> =
        Arc::new(SqliteMemoryStore::open_in_memory(redactor, embedder).expect("open sqlite"));

    let record_err = store
        .record_memory(sample_memory_input(
            "mem_nan",
            ProjectClassification::InternalL2,
            MemoryKind::Pitfall,
            None,
            "NaN vector test",
            "non-finite float",
            "reject NaN embeddings before storage",
            1_000,
        ))
        .await
        .expect_err("record_memory must reject NaN embedding vector");
    assert!(matches!(record_err, gw_memory::MemoryError::Validation(_)));

    let search_err = store
        .search_memories(MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::InternalL2,
                RouteTrustLevel::Verified3rd,
            ),
            query: "non-blank query triggering embedder".to_string(),
            project_id: Some("proj_alpha".to_string()),
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 5,
        })
        .await
        .expect_err("search_memories must reject NaN embedding vector");
    assert!(matches!(search_err, gw_memory::MemoryError::Validation(_)));
}
