use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use gw_core::{
    ActiveTier, GatewayConfig, GuardConfig, ModelAliasConfig, ProjectClassification,
    RouteTrustLevel, StreamOptionsMode, TelemetrySink, TrackConfig, TrackHealthRegistry,
    WorkflowScene,
};
use gw_guards::{FoldingPolicy, LogArchiveStore, ThrashingTracker};
use gw_proxy::{router, ProxyRuntime, ProxyState};
use gw_vault::{
    CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretProvider,
    SecretRedactor, REDACTION_MARKER,
};
use gw_workflow::{ClaimCardInput, CreateCardInput, KanbanColumn, KanbanStore};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn parse_sse_frames(raw: &str) -> Vec<String> {
    raw.split("\n\n")
        .filter_map(|blk| {
            let trimmed = blk.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.strip_prefix("data: ").map(str::to_string)
            }
        })
        .collect()
}

fn nim_track(id: &str, base_url: String, priority: u32, tier: ActiveTier) -> TrackConfig {
    TrackConfig {
        id: id.to_string(),
        provider: "nvidia_nim".to_string(),
        base_url,
        api_key_ref: format!("vault://{id}"),
        trust_level: RouteTrustLevel::Verified3rd,
        tier,
        stream_options_mode: StreamOptionsMode::Never,
        priority,
        baseline_track: None,
    }
}

fn build_m2_state(
    tracks: Vec<TrackConfig>,
    aliases: BTreeMap<String, ModelAliasConfig>,
    guards: GuardConfig,
    db_path: &std::path::Path,
    secrets: Vec<(&str, &str)>,
) -> (
    ProxyState,
    Arc<SecretRedactor>,
    Arc<KanbanStore>,
    Arc<LogArchiveStore>,
) {
    let redactor = Arc::new(SecretRedactor::new());
    let provider = Arc::new(InMemorySecretProvider::new());
    for (k, v) in secrets {
        provider.set_secret(k, v).expect("set test secret");
        redactor.register_secret(v).expect("register test secret");
    }
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings: BTreeMap::new(),
            dotenv_path: None,
        },
    ));

    let health_registry = Arc::new(TrackHealthRegistry::from_tracks(&tracks));
    for t in &tracks {
        if broker.resolve(&t.api_key_ref).is_err() {
            health_registry.set_configured(&t.id, false);
        }
    }

    let telemetry = TelemetrySink::open(db_path, Arc::clone(&health_registry)).expect("telemetry");
    let pricing_catalog =
        Arc::new(gw_core::ModelPricingCatalog::from_embedded().expect("pricing catalog"));
    let kanban = Arc::new(KanbanStore::open(db_path).expect("open kanban"));
    let log_archive = Arc::new(
        LogArchiveStore::open_with_policy(
            db_path,
            FoldingPolicy {
                fold_max_lines: guards.fold_max_lines,
                fold_max_bytes: guards.fold_max_bytes,
                max_archived_blobs: guards.max_archived_blobs,
                max_archived_bytes: guards.max_archived_bytes,
            },
        )
        .expect("open log archive"),
    );
    let thrashing_tracker = Arc::new(ThrashingTracker::with_capacity(
        guards.thrashing_lru_capacity,
    ));

    let config = GatewayConfig {
        tracks,
        model_aliases: aliases,
        guards,
        ..GatewayConfig::default()
    };

    let runtime = ProxyRuntime::new(
        Arc::new(config),
        broker,
        Arc::clone(&redactor),
        health_registry,
        pricing_catalog,
        Some(telemetry),
        reqwest::Client::new(),
    )
    .with_kanban(Arc::clone(&kanban))
    .with_guards(Arc::clone(&log_archive), thrashing_tracker);

    (
        ProxyState::from_runtime(runtime),
        redactor,
        kanban,
        log_archive,
    )
}

async fn spawn_proxy(state: ProxyState) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let app = router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve proxy");
    });
    addr
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn card_lease_enforcement_validates_503_401_403_and_header_binding() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-lease",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "ok" },
                "finish_reason": "stop"
            }]
        })))
        .mount(&upstream)
        .await;

    // 1. ProxyState without KanbanStore fails closed with 503 when X-Card-Lease is supplied
    let unattached_addr = spawn_proxy(ProxyState::new(
        "127.0.0.1:8787",
        Arc::new(SecretRedactor::new()),
    ))
    .await;
    let client = reqwest::Client::new();
    let resp_503 = client
        .post(format!("http://{unattached_addr}/v1/chat/completions"))
        .header("X-Card-Lease", "gw_lease_anything")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send 503");
    assert_eq!(resp_503.status(), 503);
    let err_503: Value = resp_503.json().await.expect("json 503");
    assert_eq!(err_503["error"]["code"], "card_lease_store_unavailable");

    // 2. Attached KanbanStore enforces 401/403/header binding/revocation
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "qwen/qwen4-35b-a3b".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    let (state, _, kanban, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        aliases,
        GuardConfig::default(),
        &db_path,
        vec![("nvidia_nim", "dummy-lease-secret-1")],
    );
    let addr = spawn_proxy(state).await;

    // Invalid token -> 401
    let resp_401 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", "gw_lease_does_not_exist")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send 401");
    assert_eq!(resp_401.status(), 401);

    // Create & claim an ask card with internal_L2
    let card = kanban
        .create_card(
            CreateCardInput {
                id: Some("card_ask_1".to_string()),
                title: "Ask card".to_string(),
                scene: WorkflowScene::Ask,
                classification: ProjectClassification::InternalL2,
                ..Default::default()
            },
            KanbanStore::current_time_ms(),
        )
        .expect("create card");
    let (_, raw_lease) = kanban
        .claim_card(
            ClaimCardInput {
                card_id: card.id.clone(),
                worktree_id: "wt_lease_1".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("claim card");

    // Explicit scene mismatch -> 403
    let resp_scene_mismatch = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .header("X-Workflow-Scene", "refactor")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("scene mismatch");
    assert_eq!(resp_scene_mismatch.status(), 403);
    let err_scene: Value = resp_scene_mismatch.json().await.expect("json");
    assert_eq!(err_scene["error"]["code"], "card_lease_scene_mismatch");

    // Explicit lower classification mismatch -> 403
    let resp_cls_mismatch = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .header("X-Project-Classification", "public_L1")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("cls mismatch");
    assert_eq!(resp_cls_mismatch.status(), 403);
    let err_cls: Value = resp_cls_mismatch.json().await.expect("json");
    assert_eq!(
        err_cls["error"]["code"],
        "card_lease_classification_mismatch"
    );

    // Omitted scene/classification binds automatically to leased card (`ask` -> `lock_file_edit`)
    let resp_bound = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("bound request");
    assert_eq!(resp_bound.status(), 200);
    assert_eq!(
        resp_bound
            .headers()
            .get("X-Workflow-Scene")
            .and_then(|v| v.to_str().ok()),
        Some("ask")
    );
    assert_eq!(
        resp_bound
            .headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("lock_file_edit")
    );

    // Complete card via loopback REST -> revokes lease immediately -> subsequent request returns 403
    let done_resp = client
        .post(format!(
            "http://{addr}/api/kanban/cards/{}/transition",
            card.id
        ))
        .json(&json!({ "target_column": "ai_review" }))
        .send()
        .await
        .expect("to ai_review");
    assert_eq!(done_resp.status(), 200);
    let finish_resp = client
        .post(format!(
            "http://{addr}/api/kanban/cards/{}/transition",
            card.id
        ))
        .json(&json!({ "target_column": "done" }))
        .send()
        .await
        .expect("to done");
    assert_eq!(finish_resp.status(), 200);

    let resp_revoked = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("revoked request");
    assert_eq!(resp_revoked.status(), 403);
    let err_revoked: Value = resp_revoked.json().await.expect("json");
    assert_eq!(err_revoked["error"]["code"], "card_lease_revoked");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn heterogeneous_review_routing_and_fail_closed() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl-rev",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": format!("reviewed-by:{}", body["model"].as_str().unwrap_or(""))
                    },
                    "finish_reason": "stop"
                }]
            }))
        })
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "qwen/qwen4-35b-a3b".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    aliases.insert(
        "review-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "mistralai/mistral-large-4-1t-a52b".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    let (state, _, _, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        aliases.clone(),
        GuardConfig::default(),
        &db_path,
        vec![("nvidia_nim", "dummy-rev-secret-1")],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Origin qwen + requested flagship-default -> reroutes to mistral review-default
    let resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "review")
        .header("X-Origin-Model", "qwen/qwen4-35b-a3b")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "Review diff" }]
        }))
        .send()
        .await
        .expect("review request");
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("lock_file_edit")
    );
    let body: Value = resp.json().await.expect("json");
    assert_eq!(
        body["choices"][0]["message"]["content"],
        "reviewed-by:mistralai/mistral-large-4-1t-a52b"
    );

    // 2. When only same-family model is available -> fail closed 409 heterogeneous_review_unavailable
    let mut same_only_aliases = BTreeMap::new();
    same_only_aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "qwen/qwen4-35b-a3b".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    let tmp2 = TempDir::new().expect("tempdir2");
    let (state2, _, _, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        same_only_aliases,
        GuardConfig::default(),
        &tmp2.path().join("gateway.db"),
        vec![("nvidia_nim", "dummy-rev-secret-2")],
    );
    let addr2 = spawn_proxy(state2).await;

    let fail_resp = client
        .post(format!("http://{addr2}/v1/chat/completions"))
        .header("X-Workflow-Scene", "review")
        .header("X-Origin-Model", "qwen/qwen4-35b-a3b")
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "Review diff" }]
        }))
        .send()
        .await
        .expect("same-family review fail closed");
    assert_eq!(fail_resp.status(), 409);
    let fail_json: Value = fail_resp.json().await.expect("fail json");
    assert_eq!(
        fail_json["error"]["code"],
        "heterogeneous_review_unavailable"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn flash_guided_sse_and_json_tool_lowering_bash_pwsh_and_injection_fail_closed() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            let stream = body["stream"].as_bool().unwrap_or(false);
            let msg_text = body["messages"].to_string();

            // Verify compiler compiled virtual tools and hid raw bash/pwsh
            let tools = body["tools"].as_array().expect("compiled virtual tools");
            let names: Vec<&str> = tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str())
                .collect();
            assert!(!names.contains(&"bash"));
            assert!(!names.contains(&"pwsh"));
            assert!(names.contains(&"safe_code_search"));
            assert!(names.contains(&"run_scoped_test"));
            assert!(names.contains(&"git_status_or_diff"));

            // Verify single leading system message merge
            assert_eq!(body["messages"][0]["role"], "system");
            assert_ne!(body["messages"][1]["role"], "system");

            if msg_text.contains("INJECTION") {
                if stream {
                    let sse = concat!(
                        "data: {\"id\":\"inj-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_bad\",\"type\":\"function\",\"function\":{\"name\":\"safe_code_search\",\"arguments\":\"{\\\"pattern\\\":\\\"ok\\\",\\\"path\\\":\\\"-flag\\\"}\"}}]},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    return ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string(sse);
                }
                return ResponseTemplate::new(200).set_body_json(json!({
                    "id": "inj-json",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "id": "call_bad_json",
                                "type": "function",
                                "function": {
                                    "name": "safe_code_search",
                                    "arguments": "{\"pattern\":\"a\u{2018}b\"}"
                                }
                            }]
                        },
                        "finish_reason": "stop"
                    }]
                }));
            }

            if stream {
                let sse = concat!(
                    "data: {\"id\":\"tl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Searching...\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"id\":\"tl-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_v1\",\"type\":\"function\",\"function\":{\"name\":\"safe_code_search\",\"arguments\":\"{\\\"pattern\\\":\\\"foo'bar\\\"\"}}]},\"finish_reason\":null}]}\n\n",
                    "data: {\"id\":\"tl-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\",\\\"path\\\":\\\"crates/gw-proxy\\\"}\"}}]},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            } else {
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "tl-json",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "id": "call_v2",
                                "type": "function",
                                "function": {
                                    "name": "git_status_or_diff",
                                    "arguments": "{\"mode\":\"diff\",\"max_lines\":40}"
                                }
                            }]
                        },
                        "finish_reason": "stop"
                    }]
                }))
            }
        })
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "deepseek-ai/deepseek-v4.1-flash".to_string(),
            tier: Some(ActiveTier::FlashGuided),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    let (state, _, _, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        aliases,
        GuardConfig::default(),
        &tmp.path().join("gateway.db"),
        vec![("nvidia_nim", "dummy-flash-secret-1")],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Streaming SSE lowering to POSIX `bash`
    let sse_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .json(&json!({
            "model": "flash-default",
            "stream": true,
            "tools": [
                { "type": "function", "function": { "name": "bash", "parameters": {} } },
                { "type": "function", "function": { "name": "edit", "parameters": {} } }
            ],
            "messages": [
                { "role": "system", "content": "Client system" },
                { "role": "user", "content": "Search for foo'bar" }
            ]
        }))
        .send()
        .await
        .expect("sse bash");
    assert_eq!(sse_resp.status(), 200);
    assert_eq!(
        sse_resp
            .headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flash_guided")
    );
    let sse_raw = sse_resp.text().await.expect("sse text");
    assert!(!sse_raw.contains("\"name\":\"safe_code_search\""));
    let frames = parse_sse_frames(&sse_raw);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));

    let mut lowered_name = None;
    let mut lowered_args = None;
    let mut finish_reason = None;
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(f).expect("json frame");
        if let Some(tcs) = v["choices"][0]["delta"]["tool_calls"].as_array() {
            lowered_name = tcs[0]["function"]["name"].as_str().map(str::to_string);
            lowered_args = tcs[0]["function"]["arguments"].as_str().map(str::to_string);
        }
        if let Some(fr) = v["choices"][0]["finish_reason"].as_str() {
            finish_reason = Some(fr.to_string());
        }
    }
    assert_eq!(lowered_name.as_deref(), Some("bash"));
    assert_eq!(finish_reason.as_deref(), Some("tool_calls"));
    let parsed_args: Value = serde_json::from_str(lowered_args.as_deref().unwrap()).expect("args");
    assert!(parsed_args["command"]
        .as_str()
        .unwrap()
        .contains("'foo'\\''bar'"));

    // 2. Non-streaming JSON lowering to Windows `pwsh`
    let json_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "tutor")
        .json(&json!({
            "model": "flash-default",
            "stream": false,
            "tools": [
                { "type": "function", "function": { "name": "pwsh", "parameters": {} } }
            ],
            "messages": [{ "role": "user", "content": "Show diff" }]
        }))
        .send()
        .await
        .expect("json pwsh");
    assert_eq!(json_resp.status(), 200);
    let body: Value = json_resp.json().await.expect("json");
    assert_eq!(
        body["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "pwsh"
    );
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    let pwsh_args: Value = serde_json::from_str(
        body["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap(),
    )
    .expect("pwsh args");
    assert_eq!(pwsh_args["command"], "git diff | Select-Object -First 40");

    // 3. Injection fail-closed in SSE
    let inj_sse_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .json(&json!({
            "model": "flash-default",
            "stream": true,
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [{ "role": "user", "content": "INJECTION" }]
        }))
        .send()
        .await
        .expect("inj sse");
    assert_eq!(inj_sse_resp.status(), 200);
    let inj_sse_raw = inj_sse_resp.text().await.expect("inj sse text");
    assert!(!inj_sse_raw.contains("-flag"));
    assert!(inj_sse_raw.contains("tool_lowering_validation_failed"));
    assert!(inj_sse_raw.trim_end().ends_with("data: [DONE]"));

    // 4. Smart-quote injection fail-closed in non-streaming JSON
    let inj_json_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .json(&json!({
            "model": "flash-default",
            "stream": false,
            "tools": [{ "type": "function", "function": { "name": "pwsh", "parameters": {} } }],
            "messages": [{ "role": "user", "content": "INJECTION" }]
        }))
        .send()
        .await
        .expect("inj json");
    assert_eq!(inj_json_resp.status(), 502);
    let inj_json_err: Value = inj_json_resp.json().await.expect("inj json err");
    assert_eq!(
        inj_json_err["error"]["code"],
        "tool_lowering_validation_failed"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn tool_output_folding_blobs_api_and_three_stage_spot_escalation_with_card_autoblock() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            let model = body["model"].as_str().unwrap_or("").to_string();
            let serialized = body.to_string();

            // Verify secret in folded tool output never reached upstream
            assert!(!serialized.contains("dummy-folded-secret-token-999"));

            // On Stage 2 escalation (flagship model), verify historical virtual tool call was normalized to `bash`!
            if model == "qwen/qwen4-35b-a3b" {
                let messages = body["messages"].as_array().expect("messages");
                let hist_tc_name = messages
                    .iter()
                    .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
                    .and_then(|m| m["tool_calls"][0]["function"]["name"].as_str());
                assert_eq!(hist_tc_name, Some("bash"));
            }

            ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl-guard",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": format!("handled-by:{model}|folded={}|s1={}|s2={}",
                            serialized.contains("[GATEWAY_FOLDED_LOG"),
                            serialized.contains("[Spot Escalation Stage 1]"),
                            serialized.contains("[Spot Escalation Stage 2]"))
                    },
                    "finish_reason": "stop"
                }]
            }))
        })
        .expect(5)
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "deepseek-ai/deepseek-v4.1-flash".to_string(),
            tier: Some(ActiveTier::FlashGuided),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "qwen/qwen4-35b-a3b".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );

    let guards = GuardConfig {
        fold_max_lines: 5,
        fold_max_bytes: 128,
        max_archived_blobs: 20,
        max_archived_bytes: 1024 * 1024,
        thrashing_lru_capacity: 64,
    };
    let (state, _, kanban, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        aliases,
        guards,
        &tmp.path().join("gateway.db"),
        vec![
            ("nvidia_nim", "dummy-guard-secret-1"),
            ("leaked_log", "dummy-folded-secret-token-999"),
        ],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // Create & claim a Kanban card so Stage 3 auto-blocks it
    let card = kanban
        .create_card(
            CreateCardInput {
                id: Some("card_thrash_1".to_string()),
                title: "Refactor target".to_string(),
                scene: WorkflowScene::Refactor,
                classification: ProjectClassification::InternalL2,
                ..Default::default()
            },
            KanbanStore::current_time_ms(),
        )
        .expect("create card");
    let (_, raw_lease) = kanban
        .claim_card(
            ClaimCardInput {
                card_id: card.id.clone(),
                worktree_id: "wt_thrash".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("claim card");

    // Turn 0: oversized clean tool output containing secret -> folded, archived, and zero thrashing
    let clean_oversized = format!(
        "build starting\nsecret={}\nline 3 ok\nline 4 ok\nline 5 ok\ntests ok: 0 failed",
        "dummy-folded-secret-token-999"
    );
    let r0 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flash-default",
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Check build" },
                { "role": "tool", "tool_call_id": "t0", "content": clean_oversized }
            ]
        }))
        .send()
        .await
        .expect("turn 0");
    assert_eq!(r0.status(), 200);
    let b0: Value = r0.json().await.expect("b0");
    assert_eq!(
        b0["choices"][0]["message"]["content"],
        "handled-by:deepseek-ai/deepseek-v4.1-flash|folded=true|s1=false|s2=false"
    );

    let make_oversized_err = |line_no: usize| {
        format!(
            "line 1 ok\nline 2 dummy-folded-secret-token-999\nerror: compile failed at src/main.rs:{line_no}\nline 4 a\nline 5 b\nline 6 c\nline 7 d"
        )
    };

    // Turn 1: oversized tool failure -> folded + count=1 (no escalation yet)
    let r1 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flash-default",
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Fix compile" },
                { "role": "tool", "tool_call_id": "t1", "content": make_oversized_err(42) }
            ]
        }))
        .send()
        .await
        .expect("turn 1");
    assert_eq!(r1.status(), 200);
    assert_eq!(
        r1.headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flash_guided")
    );
    let b1: Value = r1.json().await.expect("b1");
    assert_eq!(
        b1["choices"][0]["message"]["content"],
        "handled-by:deepseek-ai/deepseek-v4.1-flash|folded=true|s1=false|s2=false"
    );

    // Inspect missing blob returns 404
    let cards_snap: Value = client
        .get(format!("http://{addr}/api/kanban/cards"))
        .send()
        .await
        .expect("cards")
        .json()
        .await
        .expect("cards json");
    assert_eq!(cards_snap["counts"]["in_progress"], 1);

    let missing_blob = client
        .get(format!("http://{addr}/api/blobs/blob_missing_999999"))
        .send()
        .await
        .expect("missing blob");
    assert_eq!(missing_blob.status(), 404);

    // Turn 2: same normalized folded error -> Stage 1 reflection
    let r2 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flash-default",
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Fix compile" },
                { "role": "tool", "tool_call_id": "t2", "content": make_oversized_err(99) }
            ]
        }))
        .send()
        .await
        .expect("turn 2");
    assert_eq!(r2.status(), 200);
    let b2: Value = r2.json().await.expect("b2");
    assert_eq!(
        b2["choices"][0]["message"]["content"],
        "handled-by:deepseek-ai/deepseek-v4.1-flash|folded=true|s1=true|s2=false"
    );

    // Turn 3: same normalized folded error (with historical virtual tool call!) -> Stage 2 single-turn Spot Escalation to flagship + historical normalization!
    let r3 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flash-default",
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Fix compile" },
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_hist",
                        "type": "function",
                        "function": {
                            "name": "safe_code_search",
                            "arguments": "{\"pattern\":\"main\"}"
                        }
                    }]
                },
                { "role": "tool", "tool_call_id": "t3", "content": make_oversized_err(105) }
            ]
        }))
        .send()
        .await
        .expect("turn 3");
    assert_eq!(r3.status(), 200);
    assert_eq!(
        r3.headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flagship_minimal")
    );
    let b3: Value = r3.json().await.expect("b3");
    assert_eq!(
        b3["choices"][0]["message"]["content"],
        "handled-by:qwen/qwen4-35b-a3b|folded=true|s1=false|s2=true"
    );

    // Turn 4: 4th consecutive similar failure -> Stage 3 deterministic suspend_thrashing (upstream mock expect(4) not called!)
    let r4 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease)
        .json(&json!({
            "model": "flash-default",
            "stream": false,
            "messages": [
                { "role": "user", "content": "Fix compile" },
                { "role": "tool", "tool_call_id": "t4", "content": make_oversized_err(120) }
            ]
        }))
        .send()
        .await
        .expect("turn 4");
    assert_eq!(r4.status(), 200);
    assert_eq!(
        r4.headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("suspend_thrashing")
    );
    let b4: Value = r4.json().await.expect("b4");
    assert!(b4["choices"][0]["message"]["content"]
        .as_str()
        .unwrap()
        .contains("suspend_thrashing"));

    // Verify leased card was auto-blocked to backlog_ask and lease revoked!
    let updated_card = kanban
        .get_card("card_thrash_1", KanbanStore::current_time_ms())
        .expect("get card");
    assert_eq!(updated_card.column_state, KanbanColumn::BacklogAsk);
    assert!(updated_card.ask_blocker.is_some());
    assert!(kanban
        .validate_lease(&raw_lease, KanbanStore::current_time_ms())
        .is_err());

    // Resolve blocker via loopback REST /api/kanban/cards/{id}/resolve-block
    let resolve_resp = client
        .post(format!(
            "http://{addr}/api/kanban/cards/card_thrash_1/resolve-block"
        ))
        .json(&json!({ "selected_choice_id": "reset_and_retry", "target_column": "ready" }))
        .send()
        .await
        .expect("resolve block");
    assert_eq!(resolve_resp.status(), 200);
    let resolved_card: Value = resolve_resp.json().await.expect("resolved json");
    assert_eq!(resolved_card["column_state"], "ready");
    assert!(resolved_card["ask_blocker"].is_null());

    // Re-claim card after reset_and_retry resolution -> ThrashingTracker streak must be reset!
    let (_, raw_lease_2) = kanban
        .claim_card(
            ClaimCardInput {
                card_id: card.id.clone(),
                worktree_id: "wt_thrash_2".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("re-claim card after resolve");

    let r5 = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Card-Lease", &raw_lease_2)
        .json(&json!({
            "model": "flash-default",
            "stream": false,
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Fix compile" },
                { "role": "tool", "tool_call_id": "t5", "content": make_oversized_err(130) }
            ]
        }))
        .send()
        .await
        .expect("turn 5 after reset");
    assert_eq!(r5.status(), 200);
    assert_ne!(
        r5.headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("suspend_thrashing")
    );
    let b5: Value = r5.json().await.expect("b5");
    assert_eq!(
        b5["choices"][0]["message"]["content"],
        "handled-by:deepseek-ai/deepseek-v4.1-flash|folded=true|s1=false|s2=false"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn flash_guided_sse_interleaved_two_slot_and_arg_overflow_fail_closed() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            let msg_text = body["messages"].to_string();

            if msg_text.contains("OVERFLOW") {
                let part1 = format!("{{\"pattern\":\"{}\"", "a".repeat(40_000));
                let part2 = format!("{}\"}}", "a".repeat(30_000));
                let f1 = json!({
                    "id": "ovf-1",
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "id": "call_ovf_0",
                                "type": "function",
                                "function": {
                                    "name": "safe_code_search",
                                    "arguments": part1,
                                }
                            }]
                        },
                        "finish_reason": Value::Null,
                    }]
                });
                let f2 = json!({
                    "id": "ovf-1",
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "function": {
                                    "arguments": part2,
                                }
                            }]
                        },
                        "finish_reason": "stop",
                    }]
                });
                let sse = format!("data: {f1}\n\ndata: {f2}\n\ndata: [DONE]\n\n");
                return ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse);
            }

            // Interleaved 2-slot SSE tool calls: slot 0 = native/MCP tool, slot 1 = virtual tool
            let sse = concat!(
                "data: {\"id\":\"mix-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_mcp_0\",\"type\":\"function\",\"function\":{\"name\":\"mcp__docs__search\",\"arguments\":\"{\\\"query\\\":\"}}]},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"mix-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_virt_1\",\"type\":\"function\",\"function\":{\"name\":\"safe_code_search\",\"arguments\":\"{\\\"pattern\\\":\\\"foo\\\"\"}}]},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"mix-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"gateway\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"mix-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\",\\\"path\\\":\\\"crates/gw-proxy\\\"}\"}}]},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse)
        })
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "deepseek-ai/deepseek-v4.1-flash".to_string(),
            tier: Some(ActiveTier::FlashGuided),
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    let (state, _, _, _) = build_m2_state(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", upstream.uri()),
            1,
            ActiveTier::FlagshipMinimal,
        )],
        aliases,
        GuardConfig::default(),
        &tmp.path().join("gateway.db"),
        vec![("nvidia_nim", "dummy-sse-secret-1")],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Interleaved 2-slot SSE stream: native/MCP slot 0 passes through while virtual slot 1 lowers cleanly to bash
    let mix_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .json(&json!({
            "model": "flash-default",
            "stream": true,
            "tools": [
                { "type": "function", "function": { "name": "bash", "parameters": {} } },
                { "type": "function", "function": { "name": "mcp__docs__search", "parameters": {} } }
            ],
            "messages": [{ "role": "user", "content": "Search docs and code" }]
        }))
        .send()
        .await
        .expect("interleaved sse");
    assert_eq!(mix_resp.status(), 200);
    let mix_raw = mix_resp.text().await.expect("mix text");
    assert!(!mix_raw.contains("\"name\":\"safe_code_search\""));
    let frames = parse_sse_frames(&mix_raw);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));

    let mut slot0_name: Option<String> = None;
    let mut slot0_args = String::new();
    let mut slot1_name: Option<String> = None;
    let mut slot1_args = String::new();
    let mut finish_reason: Option<String> = None;

    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(f).expect("json frame");
        if let Some(tcs) = v["choices"][0]["delta"]["tool_calls"].as_array() {
            for tc in tcs {
                let idx = tc["index"].as_u64().expect("tool index");
                let name = tc["function"]["name"].as_str();
                let args = tc["function"]["arguments"].as_str().unwrap_or("");
                if idx == 0 {
                    if let Some(n) = name {
                        slot0_name = Some(n.to_string());
                    }
                    slot0_args.push_str(args);
                } else if idx == 1 {
                    if let Some(n) = name {
                        slot1_name = Some(n.to_string());
                    }
                    slot1_args.push_str(args);
                }
            }
        }
        if let Some(fr) = v["choices"][0]["finish_reason"].as_str() {
            finish_reason = Some(fr.to_string());
        }
    }

    assert_eq!(slot0_name.as_deref(), Some("mcp__docs__search"));
    let parsed_slot0: Value = serde_json::from_str(&slot0_args).expect("slot0 args json");
    assert_eq!(parsed_slot0["query"], "gateway");

    assert_eq!(slot1_name.as_deref(), Some("bash"));
    let parsed_slot1: Value = serde_json::from_str(&slot1_args).expect("slot1 args json");
    let cmd1 = parsed_slot1["command"].as_str().expect("slot1 cmd");
    assert!(cmd1.contains("foo"));
    assert!(cmd1.contains("crates/gw-proxy"));
    assert_eq!(finish_reason.as_deref(), Some("tool_calls"));

    // 2. Virtual tool argument delta overflow (> 65_536 bytes) fails closed with tool_lowering_validation_failed
    let ovf_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .json(&json!({
            "model": "flash-default",
            "stream": true,
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [{ "role": "user", "content": "OVERFLOW" }]
        }))
        .send()
        .await
        .expect("overflow sse");
    assert_eq!(ovf_resp.status(), 200);
    let ovf_raw = ovf_resp.text().await.expect("ovf text");
    assert!(ovf_raw.contains("tool_lowering_validation_failed"));
    assert!(!ovf_raw.contains("\"name\":\"safe_code_search\""));
    assert!(!ovf_raw.contains("\"name\":\"bash\""));
    assert!(ovf_raw.trim_end().ends_with("data: [DONE]"));
}

#[tokio::test]
async fn loopback_blobs_and_kanban_api_scrub_secrets_and_validate_inputs() {
    let tmp = TempDir::new().expect("tempdir");
    let guards = GuardConfig {
        fold_max_lines: 2,
        fold_max_bytes: 32,
        max_archived_blobs: 10,
        max_archived_bytes: 1024 * 1024,
        thrashing_lru_capacity: 16,
    };
    let secret = "dummy-loopback-api-secret-554433";
    let (state, redactor, _, log_archive) = build_m2_state(
        vec![],
        BTreeMap::new(),
        guards,
        &tmp.path().join("gateway.db"),
        vec![("s", secret)],
    );
    let mut msgs = vec![gw_core::ChatMessageIr {
        role: "tool".to_string(),
        content: Value::String(format!("a\nb\nsecret={secret}\nd")),
        name: None,
        tool_calls: None,
        tool_call_id: Some("tc".to_string()),
        reasoning_content: None,
    }];
    let folding_stats =
        gw_guards::fold_oversized_tool_messages(&mut msgs, Some("wf1"), &log_archive, &redactor)
            .expect("fold");
    let blob_id = &folding_stats.blob_ids[0];

    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // GET /api/blobs/{blob_id}
    let blob_resp = client
        .get(format!(
            "http://{addr}/api/blobs/{blob_id}?start_line=1&end_line=4"
        ))
        .send()
        .await
        .expect("get blob");
    assert_eq!(blob_resp.status(), 200);
    let blob_text = blob_resp.text().await.expect("blob text");
    assert!(!blob_text.contains(secret));
    assert!(blob_text.contains(REDACTION_MARKER));

    // Invalid range -> 400
    let bad_range = client
        .get(format!(
            "http://{addr}/api/blobs/{blob_id}?start_line=0&end_line=2"
        ))
        .send()
        .await
        .expect("bad range");
    assert_eq!(bad_range.status(), 400);

    // POST /api/kanban/cards -> 201 + scrubbed + cycle rejection 400
    let created = client
        .post(format!("http://{addr}/api/kanban/cards"))
        .json(&json!({
            "id": "c_api_1",
            "title": format!("Card with {secret}"),
            "scene": "ask",
            "classification": "public_L1"
        }))
        .send()
        .await
        .expect("create card");
    assert_eq!(created.status(), 201);
    let created_text = created.text().await.expect("created text");
    assert!(!created_text.contains(secret));
    assert!(created_text.contains(REDACTION_MARKER));

    let self_dep = client
        .post(format!("http://{addr}/api/kanban/cards"))
        .json(&json!({
            "id": "c_self",
            "title": "Self dep",
            "depends_on": ["c_self"]
        }))
        .send()
        .await
        .expect("self dep");
    assert_eq!(self_dep.status(), 400);
}
