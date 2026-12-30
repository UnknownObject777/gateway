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
