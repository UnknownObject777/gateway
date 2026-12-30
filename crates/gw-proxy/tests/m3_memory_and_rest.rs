use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::routing::post;
use axum::Router;
use gw_bots::{
    BotEventBus, BotKind, CreateProposalInput, ForegroundActivityTracker, ProposalCategory,
    ProposalStore, ScavengerBotRuntime, ScavengerPolicy,
};
use gw_core::{
    ActiveTier, GatewayConfig, ModelPricingCatalog, ProjectClassification, RouteTrustLevel,
    StreamOptionsMode, TrackConfig, TrackHealthRegistry,
};
use gw_memory::{
    DeterministicHashEmbedder, MemoryBackend, MemoryKind, RecordMemoryInput, SleepCycleWorker,
    SqliteMemoryStore,
};
use gw_proxy::{BenchHookError, BenchRunnerHook, BotsProxyHandle, ProxyRuntime, ProxyState};
use gw_vault::{
    CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor,
    REDACTION_MARKER,
};
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

struct FakeBenchRunner;

impl BenchRunnerHook for FakeBenchRunner {
    fn latest_report(&self) -> Option<Value> {
        Some(json!({ "suite": "smoke", "pass_rate": 1.0 }))
    }

    fn run_suite(
        &self,
        suite: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, BenchHookError>> + Send + '_>> {
        Box::pin(async move {
            let resolved = suite.unwrap_or_else(|| "all".to_string());
            if !matches!(
                resolved.as_str(),
                "all" | "triage" | "exp-a" | "exp-b" | "exp-c"
            ) {
                return Err(BenchHookError::InvalidSuite(format!(
                    "unknown benchmark suite '{resolved}'"
                )));
            }
            Ok(json!({
                "suite": resolved,
                "executed": true
            }))
        })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn m3_loopback_rest_endpoints_memory_matrix_and_route_override_demotion() {
    let hit_tracks: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let hits_a = Arc::clone(&hit_tracks);
    let srv_a = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(b): axum::Json<Value>| {
            let h = Arc::clone(&hits_a);
            async move {
                h.lock().expect("lock").push(("track_a".to_string(), b));
                axum::Json(json!({
                    "id": "cmpl-a",
                    "object": "chat.completion",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "from_a"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}
                }))
            }
        }),
    );
    let hits_b = Arc::clone(&hit_tracks);
    let srv_b = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(b): axum::Json<Value>| {
            let h = Arc::clone(&hits_b);
            async move {
                h.lock().expect("lock").push(("track_b".to_string(), b));
                axum::Json(json!({
                    "id": "cmpl-b",
                    "object": "chat.completion",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "from_b"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}
                }))
            }
        }),
    );
    let la = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
    let addr_a = la.local_addr().expect("addr a");
    let ha = tokio::spawn(async move {
        let _ = axum::serve(la, srv_a).await;
    });

    let lb = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let addr_b = lb.local_addr().expect("addr b");
    let hb = tokio::spawn(async move {
        let _ = axum::serve(lb, srv_b).await;
    });

    let redactor = Arc::new(SecretRedactor::new());
    let dummy_sec = "dummy-rest-api-secret-5566";
    redactor.register_secret(dummy_sec).expect("reg");

    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions::default(),
    ));
    broker
        .set_secret("k_a", "dummy-key-track-a-1111")
        .expect("ka");
    broker
        .set_secret("k_b", "dummy-key-track-b-2222")
        .expect("kb");

    let mut cfg = GatewayConfig::default();
    cfg.tracks.push(TrackConfig {
        id: "track_a".to_string(),
        provider: "nvidia_nim".to_string(),
        base_url: format!("http://{addr_a}/v1"),
        api_key_ref: "vault://k_a".to_string(),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 1,
        baseline_track: None,
    });
    cfg.tracks.push(TrackConfig {
        id: "track_b".to_string(),
        provider: "nvidia_nim".to_string(),
        base_url: format!("http://{addr_b}/v1"),
        api_key_ref: "vault://k_b".to_string(),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlagshipMinimal,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 2,
        baseline_track: None,
    });

    let registry = Arc::new(TrackHealthRegistry::from_tracks(&cfg.tracks));
    let mem_store: Arc<dyn MemoryBackend> = Arc::new(
        SqliteMemoryStore::open_in_memory(
            Arc::clone(&redactor),
            Arc::new(DeterministicHashEmbedder::default()),
        )
        .expect("mem"),
    );
    let sleep_worker = SleepCycleWorker::spawn(Arc::clone(&mem_store), Arc::clone(&redactor));

    let event_bus = Arc::new(BotEventBus::new());
    let tracker = ForegroundActivityTracker::new();
    let proposal_store = ProposalStore::open_in_memory(Arc::clone(&redactor))
        .expect("pstore")
        .with_health_registry(Arc::clone(&registry));
    let bot_runtime = Arc::new(
        ScavengerBotRuntime::new(
            Arc::clone(&event_bus),
            tracker.clone(),
            ScavengerPolicy::default(),
            proposal_store.clone(),
            Arc::clone(&redactor),
        )
        .with_health_registry(Arc::clone(&registry)),
    );

    let catalog = Arc::new(ModelPricingCatalog::from_embedded().expect("catalog"));
    let app = gw_proxy::router(ProxyState::from_runtime(
        ProxyRuntime::new(
            Arc::new(cfg),
            broker,
            Arc::clone(&redactor),
            Arc::clone(&registry),
            catalog,
            None,
            reqwest::Client::new(),
        )
        .with_memory(Arc::clone(&mem_store))
        .with_sleep_worker(sleep_worker)
        .with_bots(BotsProxyHandle::new(
            event_bus,
            tracker,
            proposal_store.clone(),
            bot_runtime,
        ))
        .with_bench_runner(Arc::new(FakeBenchRunner)),
    ));

    // 1. POST & GET /api/memory/entries + 400 on invalid enum
    let post_mem = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/memory/entries")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "title": format!("PITFALL_SQLITE_BUSY {dummy_sec}"),
                        "trigger_condition": "sqlite",
                        "recommended_fix": "Set busy_timeout first",
                        "classification": "internal_L2",
                        "kind": "pitfall"
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert!(post_mem.status().is_success());
    let mem_rec: Value =
        serde_json::from_slice(&to_bytes(post_mem.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert!(mem_rec["title"]
        .as_str()
        .unwrap()
        .contains(REDACTION_MARKER));

    let bad_mem_q = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/memory/entries?kind=bogus")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad_mem_q.status(), StatusCode::BAD_REQUEST);

    let list_mem = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/memory/entries?q=sqlite")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(list_mem.status(), StatusCode::OK);
    let list_mem_json: Value =
        serde_json::from_slice(&to_bytes(list_mem.into_body(), 32 * 1024).await.unwrap()).unwrap();
    assert_eq!(list_mem_json["entries"].as_array().unwrap().len(), 1);
    assert_eq!(list_mem_json["stats"]["total_memories"], 1);

    // 2. POST & GET /api/blackboard/entries
    let post_bb = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/blackboard/entries")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "worktree_id": "wt_peer",
                        "summary": "BB_CONTRACT_CHANGED"
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert!(post_bb.status().is_success());

    let list_bb = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/blackboard/entries")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(list_bb.status(), StatusCode::OK);
    let list_bb_json: Value =
        serde_json::from_slice(&to_bytes(list_bb.into_body(), 32 * 1024).await.unwrap()).unwrap();
    assert_eq!(list_bb_json["entries"].as_array().unwrap().len(), 1);

    // Seed a foreign project_id memory matching "sqlite" to prove project_id = "default" isolation
    mem_store
        .record_memory(RecordMemoryInput {
            id: Some("mem_foreign_proj".to_string()),
            project_id: "other_project".to_string(),
            classification: ProjectClassification::PublicL1,
            kind: MemoryKind::Pitfall,
            scene: None,
            title: "OTHER_PROJECT_MUST_NOT_CROSS_INJECT".to_string(),
            trigger_condition: "sqlite".to_string(),
            error_pattern: String::new(),
            recommended_fix: "foreign project fix".to_string(),
            negative_snippet: None,
            positive_snippet: None,
            anchor_paths: Vec::new(),
            now_ms: 1_700_000_000_000,
        })
        .await
        .expect("seed foreign project memory");

    // 3. First completion hits track_a (FlashGuided -> injects default-project Pitfall + peer Blackboard, excludes foreign project!)
    let c1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("x-worktree-id", "wt_self")
                .body(Body::from(
                    json!({
                        "model": "qwen/qwen4-35b-a3b",
                        "messages": [{"role": "user", "content": "fix sqlite"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(c1.status(), StatusCode::OK);

    // 4. Stage a route_policy proposal demoting track_a, approve via REST, and verify track_b (FlagshipMinimal) wins
    //    AND FlagshipMinimal + Refactor injects 0 Pitfall memories while still injecting peer Blackboard!
    let prop = proposal_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_demote_a".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Demote track_a".to_string(),
                summary: "Canary latency degraded".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(
                    json!({
                        "track_id": "track_a",
                        "priority_override": 99,
                        "demoted": true,
                        "reason": "demote track_a"
                    })
                    .to_string(),
                ),
                diff: "- priority: 1\n+ demoted: true".to_string(),
            },
            1_700_000_000_000,
        )
        .expect("stage prop");

    let prop_reject_candidate = proposal_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_reject_me".to_string()),
                bot_kind: BotKind::SkillSmith,
                category: ProposalCategory::RoutePolicy,
                title: "Reject test".to_string(),
                summary: "No-op".to_string(),
                classification: ProjectClassification::PublicL1,
                target_path: None,
                proposed_content: Some("{}".to_string()),
                diff: "+noop".to_string(),
            },
            1_700_000_000_001,
        )
        .expect("stage reject prop");

    let approve_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/bots/proposals/{}/approve", prop.id))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(approve_resp.status(), StatusCode::OK);

    let reject_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/bots/proposals/{}/reject",
                    prop_reject_candidate.id
                ))
                .header("content-type", "application/json")
                .body(Body::from(json!({"reason": "not needed"}).to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(reject_resp.status(), StatusCode::OK);

    let c2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("x-worktree-id", "wt_peer")
                .body(Body::from(
                    json!({
                        "model": "qwen/qwen4-35b-a3b",
                        "messages": [{"role": "user", "content": "fix sqlite"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(c2.status(), StatusCode::OK);

    {
        let recorded = hit_tracks.lock().expect("lock");
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, "track_a");
        let body_a = recorded[0].1.to_string();
        assert!(body_a.contains("PITFALL_SQLITE_BUSY"));
        assert!(!body_a.contains("OTHER_PROJECT_MUST_NOT_CROSS_INJECT"));
        assert!(body_a.contains("BB_CONTRACT_CHANGED"));

        assert_eq!(recorded[1].0, "track_b");
        let body_b = recorded[1].1.to_string();
        // FlagshipMinimal + Refactor injects 0 Pitfall memories, and wt_peer excludes its own blackboard echo!
        assert!(!body_b.contains("PITFALL_SQLITE_BUSY"));
        assert!(!body_b.contains("BB_CONTRACT_CHANGED"));
    }

    // 5. Bots status, proposals list, run, governance status/traces (disabled = 200), bench latest/run
    for get_uri in [
        "/api/bots/status",
        "/api/bots/proposals?status=approved",
        "/api/governance/status",
        "/api/governance/traces",
        "/api/bench/latest",
    ] {
        let r = app
            .clone()
            .oneshot(Request::builder().uri(get_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "GET {get_uri}");
    }

    let run_bots = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bots/run")
                .header("content-type", "application/json")
                .body(Body::from(json!({"bot": "all", "force": true}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(run_bots.status(), StatusCode::OK);

    let run_bench = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bench/run")
                .header("content-type", "application/json")
                .body(Body::from(json!({"suite": "exp-c"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(run_bench.status(), StatusCode::OK);
    let bench_json: Value =
        serde_json::from_slice(&to_bytes(run_bench.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert_eq!(bench_json["report"]["suite"], "exp-c");

    let invalid_bench = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bench/run")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"suite": "nonexistent_suite"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_bench.status(), StatusCode::BAD_REQUEST);
    let invalid_bench_json: Value = serde_json::from_slice(
        &to_bytes(invalid_bench.into_body(), 16 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(invalid_bench_json["error"]["code"], "invalid_argument");

    ha.abort();
    hb.abort();
}
