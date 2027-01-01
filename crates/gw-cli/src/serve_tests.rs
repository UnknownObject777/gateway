use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::Router;
use gw_bench::InProcessBenchRunner;
use gw_compiler::AdaptiveCompiler;
use gw_core::{
    ActiveTier, GatewayConfig, ModelPricingCatalog, RouteTrustLevel, StreamOptionsMode,
    TelemetrySink, TrackConfig, TrackHealthRegistry,
};
use gw_guards::{LogArchiveStore, ThrashingTracker};
use gw_mcp::ControlPlane;
use gw_proxy::{ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use gw_workflow::KanbanStore;
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{build_unified_router, load_gateway_config, run_serve_with_shutdown};
use crate::cli::ServeArgs;
use crate::error::CliError;

#[test]
fn load_gateway_config_fails_closed_on_missing_explicit_path() {
    let missing = PathBuf::from("nonexistent-gateway-config-test.yaml");
    assert!(load_gateway_config(Some(&missing)).is_err());
}

#[tokio::test]
async fn run_serve_with_shutdown_fails_closed_on_invalid_lang_before_binding() {
    let args = ServeArgs {
        config: Some(PathBuf::from("nonexistent-should-not-even-be-read.yaml")),
        bind: Some("127.0.0.1:0".parse().expect("socket addr")),
        lang: Some("invalid-locale".to_string()),
        trace_printer: crate::cli::TraceMode::Disabled,
    };
    let err = run_serve_with_shutdown(&args, std::future::ready(()))
        .await
        .expect_err("invalid --lang must fail closed upfront");
    assert!(matches!(err, CliError::InvalidArgument(_)));
}

fn build_test_unified_router(upstream_uri: &str, tmp: &TempDir) -> Router {
    let db_path = tmp.path().join("db").join("gateway.db");
    let skills_dir = tmp.path().join("skills");
    std::fs::create_dir_all(skills_dir.join("sample")).expect("mkdir skill");
    std::fs::write(
        skills_dir.join("sample").join("SKILL.md"),
        "---\nname: sample\ndescription: sample skill\n---\nbody\n",
    )
    .expect("write skill");

    let mut env_mappings = BTreeMap::new();
    env_mappings.insert("mock".to_string(), "UNUSED_ENV".to_string());
    let mut config = GatewayConfig::default();
    config.storage.sqlite_path = db_path;
    config.skills_dirs = vec![skills_dir.clone()];
    config.tracks.push(TrackConfig {
        id: "mock".to_string(),
        provider: "nvidia_nim".to_string(),
        base_url: format!("{upstream_uri}/v1"),
        api_key_ref: "vault://mock".to_string(),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlagshipMinimal,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 1,
        baseline_track: None,
    });
    let config = Arc::new(config);

    let provider = Arc::new(InMemorySecretProvider::new());
    let redactor = Arc::new(SecretRedactor::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings,
            dotenv_path: None,
        },
    ));
    broker
        .set_secret("mock", "dummy-unified-secret-0001")
        .expect("set secret");

    let registry = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    let catalog = Arc::new(ModelPricingCatalog::from_embedded().expect("catalog"));
    let telemetry =
        TelemetrySink::open(&config.storage.sqlite_path, Arc::clone(&registry)).expect("sink");
    let kanban = Arc::new(KanbanStore::open(&config.storage.sqlite_path).expect("kanban"));
    let log_archive =
        Arc::new(LogArchiveStore::open(&config.storage.sqlite_path).expect("archive"));
    let thrashing = Arc::new(ThrashingTracker::new());

    let proxy_state = ProxyState::from_runtime(
        ProxyRuntime::new(
            Arc::clone(&config),
            broker,
            Arc::clone(&redactor),
            Arc::clone(&registry),
            catalog,
            Some(telemetry.clone()),
            reqwest::Client::new(),
        )
        .with_kanban(Arc::clone(&kanban))
        .with_guards(Arc::clone(&log_archive), thrashing)
        .with_compiler(AdaptiveCompiler::new())
        .with_bench_runner(Arc::new(
            InProcessBenchRunner::new(Arc::clone(&redactor)).with_concurrency(8),
        )),
    );
    let control_plane = ControlPlane::from_runtime(
        "127.0.0.1:8787",
        vec![skills_dir],
        registry,
        Some(telemetry),
        redactor,
    )
    .with_kanban(kanban)
    .with_log_archive(log_archive);

    build_unified_router(proxy_state, &control_plane)
}

#[tokio::test]
async fn unified_router_serves_v1_models_completions_mcp_healthz_and_console() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-unified-1",
            "object": "chat.completion",
            "model": "deepseek-ai/deepseek-v3.2",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "unified-ok" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13 }
        })))
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let app = build_test_unified_router(&upstream.uri(), &tmp);

    for uri in ["/healthz", "/console", "/v1/models"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK, "GET {uri}");
    }

    let chat_req = json!({
        "model": "deepseek-ai/deepseek-v3.2",
        "messages": [{"role": "user", "content": "hi"}],
        "stream": false
    });
    let chat_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(chat_req.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(chat_resp.status(), StatusCode::OK);

    // Verify /api/bench/latest & POST /api/bench/run work live via attached InProcessBenchRunner
    let bench_latest = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/bench/latest")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bench_latest.status(), StatusCode::OK);
    let latest_bytes = axum::body::to_bytes(bench_latest.into_body(), 64 * 1024)
        .await
        .expect("bytes");
    let latest_json: Value = serde_json::from_slice(&latest_bytes).expect("json");
    assert_eq!(latest_json["available"], json!(true));

    let bench_run = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bench/run")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"suite":"exp-c"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bench_run.status(), StatusCode::OK);
    let run_bytes = axum::body::to_bytes(bench_run.into_body(), 128 * 1024)
        .await
        .expect("bytes");
    let run_json: Value = serde_json::from_slice(&run_bytes).expect("json");
    assert_eq!(run_json["report"]["passed"], json!(true));

    let invalid_suite_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bench/run")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"suite":"nonexistent_suite"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(invalid_suite_resp.status(), StatusCode::BAD_REQUEST);

    assert_mcp_gateway_health(&app).await;
}

async fn assert_mcp_gateway_health(app: &Router) {
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "0.1.0" }
        }
    });
    let mcp_init = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(Body::from(init_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mcp_init.status(), StatusCode::OK);
    let session_id = mcp_init
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("Mcp-Session-Id")
        .to_string();

    let notif_body = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let mcp_notif = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-session-id", &session_id)
                .body(Body::from(notif_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mcp_notif.status(), StatusCode::ACCEPTED);

    let call_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "gateway_health", "arguments": {} }
    });
    let mcp_call = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-session-id", session_id)
                .body(Body::from(call_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mcp_call.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(mcp_call.into_body(), 1024 * 64)
        .await
        .expect("bytes");
    let text = String::from_utf8(bytes.to_vec()).expect("utf8");
    assert!(
        text.contains("agentic-ai-gateway"),
        "unexpected mcp body: {text}"
    );
    let _: Value = Value::Null;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cross_process_bot_approvals_reconcile_live_into_running_serve_state_without_restart() {
    use gw_bots::{
        BotEventBus, BotKind, CreateProposalInput, ForegroundActivityTracker, ProposalCategory,
        ProposalStore, PseudonymRuleKind, PseudonymRulePayload, RoutePolicyPayload,
    };
    use gw_core::ProjectClassification;
    use gw_memory::{DeterministicHashEmbedder, SqliteMemoryStore};
    use gw_proxy::BotsProxyHandle;
    use gw_vault::SecretProvider;
    use std::sync::Mutex;

    let observed_upstreams: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let obs_a = Arc::clone(&observed_upstreams);
    let app_a = Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let obs = Arc::clone(&obs_a);
            async move {
                obs.lock().expect("lock").push(("track_a".to_string(), body));
                axum::Json(json!({
                    "id": "cmpl-a",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": "echo gw_ident_0001 from track_a" },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14 }
                }))
            }
        }),
    );
    let obs_b = Arc::clone(&observed_upstreams);
    let app_b = Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let obs = Arc::clone(&obs_b);
            async move {
                obs.lock().expect("lock").push(("track_b".to_string(), body));
                axum::Json(json!({
                    "id": "cmpl-b",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": "echo gw_ident_0001 from track_b" },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14 }
                }))
            }
        }),
    );

    let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a");
    let addr_a = listener_a.local_addr().expect("addr a");
    tokio::spawn(async move {
        let _ = axum::serve(listener_a, app_a).await;
    });

    let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind b");
    let addr_b = listener_b.local_addr().expect("addr b");
    tokio::spawn(async move {
        let _ = axum::serve(listener_b, app_b).await;
    });

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("live_sync.db");
    let mut cfg = GatewayConfig::default();
    cfg.storage.sqlite_path = db_path.clone();
    cfg.enterprise.enabled = true;
    cfg.enterprise.pseudonymization.enabled = true;
    cfg.tracks = vec![
        TrackConfig {
            id: "track_a".to_string(),
            provider: "nvidia_nim".to_string(),
            base_url: format!("http://{addr_a}/v1"),
            api_key_ref: "vault://ka".to_string(),
            trust_level: RouteTrustLevel::Verified3rd,
            tier: ActiveTier::FlagshipMinimal,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 1,
            baseline_track: None,
        },
        TrackConfig {
            id: "track_b".to_string(),
            provider: "nvidia_nim".to_string(),
            base_url: format!("http://{addr_b}/v1"),
            api_key_ref: "vault://kb".to_string(),
            trust_level: RouteTrustLevel::Verified3rd,
            tier: ActiveTier::FlagshipMinimal,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 10,
            baseline_track: None,
        },
    ];
    let cfg = Arc::new(cfg);

    let provider = Arc::new(InMemorySecretProvider::new());
    provider.set_secret("ka", "dummy-ka-secret-01").expect("ka");
    provider.set_secret("kb", "dummy-kb-secret-02").expect("kb");
    let health_registry = Arc::new(TrackHealthRegistry::from_tracks(&cfg.tracks));
    let (redactor, broker) = crate::vault_bootstrap::bootstrap_cli_vault_with_provider(
        &cfg,
        provider,
        None,
        Some(&health_registry),
    );

    let embedder = Arc::new(DeterministicHashEmbedder::default());
    let memory: Arc<dyn gw_memory::MemoryBackend> = Arc::new(
        SqliteMemoryStore::open(&db_path, Arc::clone(&redactor), embedder).expect("sqlite memory"),
    );
    let (pseudonymizer, serve_proposal_store) =
        crate::m3_wiring::build_pseudonymizer_and_proposal_store(
            &cfg,
            &db_path,
            &redactor,
            Arc::clone(&memory),
            Arc::clone(&health_registry),
        )
        .expect("build pseudonymizer & proposal store");
    let http_client = reqwest::Client::new();
    let enterprise_handle = crate::m3_wiring::build_enterprise_handle(
        &cfg,
        &db_path,
        &broker,
        &redactor,
        &http_client,
        Arc::clone(&pseudonymizer),
    )
    .await
    .expect("enterprise handle");

    let event_bus = Arc::new(BotEventBus::new());
    let activity_tracker = ForegroundActivityTracker::new();
    let scavenger_rt =
        crate::m3_wiring::build_scavenger_runtime(crate::m3_wiring::ScavengerWiringDeps {
            config: &cfg,
            event_bus: Arc::clone(&event_bus),
            activity_tracker: activity_tracker.clone(),
            proposal_store: serve_proposal_store.clone(),
            redactor: Arc::clone(&redactor),
            health_registry: Arc::clone(&health_registry),
            broker: &broker,
            memory: Arc::clone(&memory),
        });
    let bots_handle = BotsProxyHandle::new(
        event_bus,
        activity_tracker,
        serve_proposal_store.clone(),
        scavenger_rt,
    );
    let catalog = Arc::new(ModelPricingCatalog::from_embedded().expect("catalog"));
    let proxy_state = ProxyState::from_runtime(
        ProxyRuntime::new(
            Arc::clone(&cfg),
            broker,
            Arc::clone(&redactor),
            Arc::clone(&health_registry),
            catalog,
            None,
            http_client,
        )
        .with_enterprise(enterprise_handle)
        .with_bots(bots_handle),
    );
    let control_plane = ControlPlane::from_runtime(
        "127.0.0.1:8787",
        Vec::new(),
        Arc::clone(&health_registry),
        None,
        Arc::clone(&redactor),
    );
    let app = build_unified_router(proxy_state, &control_plane);

    // Before cross-process approval: requests route to priority-1 track_a and PROJECT_PHOENIX_X is sent verbatim
    let req_body = json!({
        "model": "deepseek-ai/deepseek-v3.2",
        "messages": [{"role": "user", "content": "Inspect PROJECT_PHOENIX_X status"}],
        "stream": false
    });
    let initial_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(req_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(initial_resp.status(), StatusCode::OK);
    {
        let hits = observed_upstreams.lock().expect("lock");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "track_a");
        let last_msg = hits[0].1["messages"]
            .as_array()
            .and_then(|arr| arr.last())
            .expect("last message");
        assert_eq!(
            last_msg["content"],
            json!("Inspect PROJECT_PHOENIX_X status")
        );
    }

    // Separate CLI process handle (`ProposalStore::open` WITHOUT serve's in-memory sinks attached!)
    let separate_cli_store =
        ProposalStore::open(&db_path, Arc::new(SecretRedactor::new())).expect("separate cli store");
    let route_payload = RoutePolicyPayload {
        track_id: "track_a".to_string(),
        priority_override: Some(99),
        demoted: true,
        reason: "Demote track_a via separate CLI process".to_string(),
    };
    let route_prop = separate_cli_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_live_route".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Demote track_a".to_string(),
                summary: "Canary latency spike".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&route_payload).expect("json")),
                diff: "+demoted = true".to_string(),
            },
            2_000,
        )
        .expect("create route proposal");
    separate_cli_store
        .approve_proposal(&route_prop.id, 2_100)
        .expect("approve route proposal in separate store");

    let pseud_payload = PseudonymRulePayload {
        rule_kind: PseudonymRuleKind::Literal,
        pattern: "PROJECT_PHOENIX_X".to_string(),
    };
    let pseud_prop = separate_cli_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_live_pseud".to_string()),
                bot_kind: BotKind::SecOpsAuditor,
                category: ProposalCategory::PseudonymRule,
                title: "Mask PROJECT_PHOENIX_X".to_string(),
                summary: "Internal codename".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&pseud_payload).expect("json")),
                diff: "+PROJECT_PHOENIX_X".to_string(),
            },
            2_200,
        )
        .expect("create pseudonym proposal");
    separate_cli_store
        .approve_proposal(&pseud_prop.id, 2_300)
        .expect("approve pseudonym proposal in separate store");

    // Execute one background refresh tick on `gw serve`'s runtime state
    crate::m3_wiring::refresh_approved_proposals_once(
        &serve_proposal_store,
        &health_registry,
        &pseudonymizer,
    )
    .await
    .expect("refresh tick");

    // Now without restarting `app`, the next request MUST route to track_b AND pseudonymize PROJECT_PHOENIX_X!
    let after_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(req_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(after_resp.status(), StatusCode::OK);
    let after_bytes = axum::body::to_bytes(after_resp.into_body(), 64 * 1024)
        .await
        .expect("bytes");
    let after_json: Value = serde_json::from_slice(&after_bytes).expect("json");
    assert_eq!(
        after_json["choices"][0]["message"]["content"],
        json!("echo PROJECT_PHOENIX_X from track_b")
    );
    {
        let hits = observed_upstreams.lock().expect("lock");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].0, "track_b");
        let last_msg = hits[1].1["messages"]
            .as_array()
            .and_then(|arr| arr.last())
            .expect("last message");
        let sent_text = last_msg["content"].as_str().expect("str content");
        assert!(
            !sent_text.contains("PROJECT_PHOENIX_X"),
            "upstream must receive pseudonymized placeholder, got: {sent_text}"
        );
        assert!(sent_text.contains("gw_ident_0001"));
    }

    // Also verify the background sync loop reconciles updates & cancels cleanly on shutdown
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let sync_handle = crate::m3_wiring::spawn_approved_proposals_sync_loop(
        serve_proposal_store.clone(),
        Arc::clone(&health_registry),
        Arc::clone(&pseudonymizer),
        std::time::Duration::from_millis(20),
        shutdown_rx,
    );
    let restore_route = RoutePolicyPayload {
        track_id: "track_a".to_string(),
        priority_override: Some(1),
        demoted: false,
        reason: "Restore track_a via separate CLI process".to_string(),
    };
    let restore_prop = separate_cli_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_live_route_restore".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Restore track_a".to_string(),
                summary: "Canary recovered".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&restore_route).expect("json")),
                diff: "+demoted = false".to_string(),
            },
            3_000,
        )
        .expect("create restore route proposal");
    separate_cli_store
        .approve_proposal(&restore_prop.id, 3_100)
        .expect("approve restore route proposal");

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if health_registry
                .get("track_a")
                .is_some_and(|h| !h.demoted && h.priority_override == Some(1))
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("background sync loop must reconcile route override within timeout");

    let _ = shutdown_tx.send(true);
    tokio::time::timeout(std::time::Duration::from_secs(1), sync_handle)
        .await
        .expect("sync loop must stop promptly on shutdown")
        .expect("sync task join");
}
