use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use gw_compiler::AdaptiveCompiler;
use gw_core::{GatewayConfig, ModelPricingCatalog, TelemetrySink, TrackHealthRegistry};
use gw_guards::{FoldingPolicy, LogArchiveStore, ThrashingTracker};
use gw_mcp::ControlPlane;
use gw_proxy::{ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, SecretRedactor};
use gw_workflow::KanbanStore;
use tokio::net::TcpListener;

use crate::cli::ServeArgs;
use crate::error::CliError;
use crate::report::{format_terminal_report_with_lang, redact_report, resolve_cli_lang};

const DEFAULT_EXAMPLE_CONFIG: &str = "configs/gateway.example.yaml";

/// Loads `GatewayConfig`:
/// - Explicit `--config <path>` fails closed if missing or invalid.
/// - Omitted `--config` loads `configs/gateway.example.yaml` if present, else `GatewayConfig::default()`.
pub(crate) fn load_gateway_config(config_path: Option<&Path>) -> Result<GatewayConfig, CliError> {
    if let Some(path) = config_path {
        if !path.exists() {
            return Err(CliError::InvalidArgument(format!(
                "config file not found: {}",
                path.display()
            )));
        }
        return Ok(GatewayConfig::from_yaml_file(path)?);
    }

    let example = Path::new(DEFAULT_EXAMPLE_CONFIG);
    if example.exists() {
        return Ok(GatewayConfig::from_yaml_file(example)?);
    }

    tracing::info!(
        "no config path provided and configs/gateway.example.yaml absent; using default config"
    );
    Ok(GatewayConfig::default())
}

/// Builds `CredentialBrokerOptions` from `GatewayConfig` (`vault.allow_env_fallback`,
/// `vault.env_mappings`, and local `.env` fallback).
pub(crate) fn broker_options_from_config(config: &GatewayConfig) -> CredentialBrokerOptions {
    CredentialBrokerOptions {
        allow_env_fallback: config.vault.allow_env_fallback,
        env_mappings: config.vault.env_mappings.clone(),
        dotenv_path: Some(PathBuf::from(".env")),
    }
}

/// Composes the unified Compute Plane (`gw_proxy`) and Control Plane (`gw_mcp`) Axum router.
pub(crate) fn build_unified_router(
    proxy_state: ProxyState,
    control_plane: &ControlPlane,
) -> Router {
    gw_proxy::router(proxy_state).merge(gw_mcp::mcp_router(control_plane))
}

/// Runs `gw serve` until `Ctrl+C`, draining `TelemetrySink` and printing the shutdown report.
pub(crate) async fn run_serve(args: &ServeArgs) -> Result<(), CliError> {
    run_serve_with_shutdown(args, async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutdown signal received");
    })
    .await
}

pub(crate) async fn run_serve_with_shutdown<F>(
    args: &ServeArgs,
    shutdown: F,
) -> Result<(), CliError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let env_lang = std::env::var("GW_LANG").ok();
    let lang = resolve_cli_lang(args.lang.as_deref(), env_lang.as_deref())?;
    let config = Arc::new(load_gateway_config(args.config.as_deref())?);
    let requested_bind = args
        .bind
        .map_or_else(|| config.server.bind_addr.clone(), |addr| addr.to_string());

    let redactor = Arc::new(SecretRedactor::new());
    let broker_opts = broker_options_from_config(&config);
    let broker = Arc::new(CredentialBroker::with_keyring(
        Arc::clone(&redactor),
        broker_opts,
    ));

    let health_registry = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    let track_refs: Vec<(&str, &str)> = config
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.api_key_ref.as_str()))
        .collect();
    for (track_id, outcome) in broker.register_tracks(track_refs) {
        health_registry.set_configured(&track_id, outcome.is_ok());
    }

    let pricing_catalog = Arc::new(ModelPricingCatalog::load_or_embedded(
        config.pricing_catalog_path.as_deref(),
    )?);
    let telemetry = TelemetrySink::open(&config.storage.sqlite_path, Arc::clone(&health_registry))?;
    let kanban = Arc::new(KanbanStore::open(&config.storage.sqlite_path)?);
    let log_archive = Arc::new(LogArchiveStore::open_with_policy(
        &config.storage.sqlite_path,
        FoldingPolicy {
            fold_max_lines: config.guards.fold_max_lines,
            fold_max_bytes: config.guards.fold_max_bytes,
            max_archived_blobs: config.guards.max_archived_blobs,
            max_archived_bytes: config.guards.max_archived_bytes,
        },
    )?);
    let thrashing_tracker = Arc::new(ThrashingTracker::with_capacity(
        config.guards.thrashing_lru_capacity,
    ));

    let listener =
        TcpListener::bind(&requested_bind)
            .await
            .map_err(|source| gw_proxy::ProxyError::Bind {
                addr: requested_bind.clone(),
                source,
            })?;
    let actual_bind = listener
        .local_addr()
        .map_or(requested_bind, |addr| addr.to_string());

    let proxy_runtime = ProxyRuntime::new(
        Arc::clone(&config),
        broker,
        Arc::clone(&redactor),
        Arc::clone(&health_registry),
        pricing_catalog,
        Some(telemetry.clone()),
        reqwest::Client::new(),
    )
    .with_bind_addr(actual_bind.clone())
    .with_kanban(Arc::clone(&kanban))
    .with_guards(Arc::clone(&log_archive), thrashing_tracker)
    .with_compiler(AdaptiveCompiler::new());
    let proxy_state = ProxyState::from_runtime(proxy_runtime);

    let control_plane = ControlPlane::from_runtime(
        actual_bind.clone(),
        config.skills_dirs.clone(),
        Arc::clone(&health_registry),
        Some(telemetry.clone()),
        Arc::clone(&redactor),
    )
    .with_kanban(kanban)
    .with_log_archive(log_archive);

    if let Ok(health) = control_plane.gateway_health() {
        tracing::info!(
            bind = %actual_bind,
            mcp_health = %health,
            "unified gateway Compute Plane + Control Plane initialized"
        );
    }

    let app = build_unified_router(proxy_state, &control_plane);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(gw_proxy::ProxyError::Serve)?;

    if let Err(err) = telemetry.flush().await {
        tracing::warn!(error = %err, "failed to flush telemetry on shutdown");
    }
    let snapshot = telemetry.snapshot();
    let report = redact_report(
        &format_terminal_report_with_lang(&snapshot, lang),
        &redactor,
    );
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axum::body::Body;
    use gw_core::{ActiveTier, RouteTrustLevel, StreamOptionsMode, TrackConfig};
    use gw_vault::InMemorySecretProvider;
    use http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tempfile::TempDir;
    use tower::ServiceExt;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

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
            .with_compiler(AdaptiveCompiler::new()),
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
}
