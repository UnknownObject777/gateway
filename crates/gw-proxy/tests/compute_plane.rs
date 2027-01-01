use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use gw_core::{
    ActiveTier, GatewayConfig, ModelAliasConfig, RouteTrustLevel, StreamOptionsMode, TelemetrySink,
    TrackCircuitState, TrackConfig, TrackHealthRegistry,
};
use gw_proxy::{router, ProxyRuntime, ProxyState};
use gw_vault::{
    CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretProvider,
    SecretRedactor, REDACTION_MARKER,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn make_test_runtime(
    tracks: Vec<TrackConfig>,
    aliases: BTreeMap<String, ModelAliasConfig>,
    secrets: Vec<(&str, &str)>,
) -> (
    ProxyState,
    Arc<SecretRedactor>,
    Arc<TrackHealthRegistry>,
    TelemetrySink,
) {
    make_test_runtime_with_catalog(
        tracks,
        aliases,
        secrets,
        gw_core::ModelPricingCatalog::from_embedded().expect("embedded pricing"),
    )
}

fn make_test_runtime_with_catalog(
    tracks: Vec<TrackConfig>,
    aliases: BTreeMap<String, ModelAliasConfig>,
    secrets: Vec<(&str, &str)>,
    catalog: gw_core::ModelPricingCatalog,
) -> (
    ProxyState,
    Arc<SecretRedactor>,
    Arc<TrackHealthRegistry>,
    TelemetrySink,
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

    let telemetry = TelemetrySink::open_in_memory(Arc::clone(&health_registry))
        .expect("in-memory telemetry sink");

    let config = GatewayConfig {
        tracks,
        model_aliases: aliases,
        ..GatewayConfig::default()
    };

    let runtime = ProxyRuntime::new(
        Arc::new(config),
        broker,
        Arc::clone(&redactor),
        Arc::clone(&health_registry),
        Arc::new(catalog),
        Some(telemetry.clone()),
        reqwest::Client::new(),
    );

    let state = ProxyState::from_runtime(runtime);
    (state, redactor, health_registry, telemetry)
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

fn nim_track(id: &str, base_url: String, priority: u32, mode: StreamOptionsMode) -> TrackConfig {
    TrackConfig {
        id: id.to_string(),
        provider: "nvidia_nim".to_string(),
        base_url,
        api_key_ref: format!("vault://{id}"),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlagshipMinimal,
        stream_options_mode: mode,
        priority,
        baseline_track: None,
    }
}

fn openrouter_track(id: &str, base_url: String, priority: u32) -> TrackConfig {
    TrackConfig {
        id: id.to_string(),
        provider: "openrouter".to_string(),
        base_url,
        api_key_ref: format!("vault://{id}"),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority,
        baseline_track: None,
    }
}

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

#[tokio::test]
async fn dropped_params_reflect_only_the_serving_track() {
    let primary = MockServer::start().await;
    let fallback = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429))
        .expect(3)
        .mount(&primary)
        .await;
    Mock::given(method("POST"))
        .respond_with(|req: &wiremock::Request| {
            let payload: Value = serde_json::from_slice(&req.body).expect("request");
            if payload["stream"] == true {
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string("data: [DONE]\n\n")
            } else {
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "compat", "object": "chat.completion",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"},
                        "finish_reason": "stop"}]
                }))
            }
        })
        .expect(3)
        .mount(&fallback)
        .await;
    let catalog = gw_core::ModelPricingCatalog::from_json_str(
        r#"{
        "nvidia_nim/example": {"supports_reasoning": false},
        "openrouter/example": {"supports_logprobs": false}
    }"#,
    )
    .expect("catalog");
    let (state, _, _, _) = make_test_runtime_with_catalog(
        vec![
            nim_track("nvidia_nim", primary.uri(), 1, StreamOptionsMode::Never),
            openrouter_track("openrouter", fallback.uri(), 2),
        ],
        BTreeMap::new(),
        vec![
            ("nvidia_nim", "fixture-primary"),
            ("openrouter", "fixture-fallback"),
        ],
        catalog,
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();
    for (stream, with_logprobs) in [(false, true), (true, true), (false, false)] {
        let mut body = json!({
            "model": "example", "stream": stream, "reasoning_effort": "low",
            "messages": [{"role": "user", "content": "hello"}]
        });
        if with_logprobs {
            body["logprobs"] = json!(true);
            body["top_logprobs"] = json!(2);
        }
        let response = client
            .post(format!("http://{addr}/v1/chat/completions"))
            .json(&body)
            .send()
            .await
            .expect("proxy response");
        assert_eq!(response.status(), 200);
        assert_eq!(
            response
                .headers()
                .get("X-Gateway-Dropped-Params")
                .map(|h| h.to_str().expect("ASCII")),
            with_logprobs.then_some("logprobs,top_logprobs")
        );
        response.bytes().await.expect("read response");
    }
    for req in primary.received_requests().await.expect("primary requests") {
        let payload: Value = serde_json::from_slice(&req.body).expect("primary payload");
        assert!(payload.get("reasoning_effort").is_none());
    }
    for req in fallback
        .received_requests()
        .await
        .expect("fallback requests")
    {
        let payload: Value = serde_json::from_slice(&req.body).expect("fallback payload");
        assert_eq!(payload["reasoning_effort"], "low");
        assert!(payload.get("logprobs").is_none());
        assert!(payload.get("top_logprobs").is_none());
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn non_streaming_nim_normalization_bearer_auth_and_telemetry() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-1001";

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {secret}").as_str()))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json body");
            assert_eq!(body["model"], "deepseek-ai/deepseek-v3.2");
            assert_eq!(body["max_tokens"], 256);
            assert!(body.get("max_completion_tokens").is_none());
            assert!(body.get("max_retries").is_none());
            assert!(body.get("tool_choice").is_none());
            assert_eq!(body["messages"][0]["role"], "system");
            assert_eq!(body["messages"][0]["name"], "dev_sys");
            assert_eq!(body["messages"][1]["content"], "");

            ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl-nim-1",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "reasoning": "checked invariants",
                        "content": "all clear"
                    },
                    "finish_reason": "end_turn"
                }],
                "usage": {
                    "prompt_tokens": 100,
                    "completion_tokens": 25,
                    "prompt_tokens_details": { "cached_tokens": 40 }
                }
            }))
        })
        .expect(1)
        .mount(&nim)
        .await;

    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "deepseek-ai/deepseek-v3.2".to_string(),
            tier: None,
            model_family: None,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: Some(0.000_002),
            output_cost_per_token: Some(0.000_004),
            cache_read_input_token_cost: Some(0.000_000_5),
            output_cost_per_reasoning_token: None,
        },
    );

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Auto,
        )],
        aliases,
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .header("X-Project-Classification", "internal_L2")
        .header("X-Workflow-Run-Id", "wf_test_1")
        .json(&json!({
            "model": "flagship-default",
            "max_completion_tokens": 256,
            "max_retries": 3,
            "tool_choice": "auto",
            "messages": [
                { "role": "developer", "name": "dev_sys", "content": "Be strict." },
                { "role": "assistant", "reasoning_content": "prior thought" },
                { "role": "user", "content": "Status?" }
            ]
        }))
        .send()
        .await
        .expect("send request");

    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("lock_file_edit")
    );
    assert_eq!(
        resp.headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flagship_minimal")
    );
    assert_eq!(
        resp.headers()
            .get("X-Route-Trust-Level")
            .and_then(|v| v.to_str().ok()),
        Some("verified_3rd")
    );

    let body: Value = resp.json().await.expect("response json");
    assert_eq!(
        body["choices"][0]["message"]["reasoning_content"],
        "checked invariants"
    );
    assert_eq!(body["choices"][0]["message"]["content"], "all clear");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");

    telemetry.flush().await.expect("flush telemetry");
    let snap = telemetry.snapshot();
    assert_eq!(snap.total_requests, 1);
    assert_eq!(snap.prompt_tokens, 100);
    assert_eq!(snap.completion_tokens, 25);
    assert_eq!(snap.cached_tokens, 40);
    assert!(snap.estimated_cost_usd > 0.0);
    assert!(snap.estimated_savings_usd > 0.0);
}

#[tokio::test]
async fn streaming_stream_options_400_strip_retry_and_fallback_usage_estimation() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-1002";

    // First request includes stream_options -> upstream rejects with 400
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            if body.get("stream_options").is_some() {
                ResponseTemplate::new(400).set_body_json(json!({
                    "error": { "message": "Extra inputs are not permitted: stream_options" }
                }))
            } else {
                let sse = concat!(
                    "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello \"},\"finish_reason\":null}]}\n\n",
                    "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"world!\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            }
        })
        .expect(2)
        .mount(&nim)
        .await;

    let (state, _, health, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Auto,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "Say hello world!" }]
        }))
        .send()
        .await
        .expect("send stream");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("sse text");
    let frames = parse_sse_frames(&raw);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));
    assert_eq!(frames.iter().filter(|f| f.as_str() == "[DONE]").count(), 1);

    telemetry.flush().await.expect("flush");
    let snap = telemetry.snapshot();
    assert_eq!(snap.total_requests, 1);
    // Fallback usage estimation populated non-zero prompt & completion tokens
    assert!(snap.prompt_tokens >= 1);
    assert_eq!(snap.completion_tokens, 3); // "Hello world!" = 12 chars -> ceil(12/4) = 3
    let track = health.get("nvidia_nim").expect("track health");
    assert_eq!(track.state, TrackCircuitState::Healthy);
    assert_eq!(track.consecutive_failures, 0);
}

#[tokio::test]
async fn streaming_reasoning_unification_think_tags_and_tool_call_repair() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-1003";

    let sse = concat!(
        "\u{FEFF}",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<thi\"},\"finish_reason\":null}]}\r\n\r\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"nk>deep thought</thi\"},\"finish_reason\":null}]}\r",
        "\r",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"nk>Answer.\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\\\"lib.rs\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, _) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "Inspect" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("sse");
    let frames = parse_sse_frames(&raw);

    let mut reasoning_acc = String::new();
    let mut content_acc = String::new();
    let mut tool_names: BTreeMap<u64, String> = BTreeMap::new();
    let mut tool_args: BTreeMap<u64, String> = BTreeMap::new();
    let mut final_finish = None;

    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("valid json frame");
        let choice = &val["choices"][0];
        if let Some(r) = choice["delta"]["reasoning_content"].as_str() {
            reasoning_acc.push_str(r);
        }
        if let Some(c) = choice["delta"]["content"].as_str() {
            content_acc.push_str(c);
        }
        if let Some(tcs) = choice["delta"]["tool_calls"].as_array() {
            for tc in tcs {
                let idx = tc["index"].as_u64().expect("repaired tool index");
                if let Some(name) = tc["function"]["name"].as_str() {
                    tool_names.entry(idx).or_default().push_str(name);
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    tool_args.entry(idx).or_default().push_str(args);
                }
            }
        }
        if let Some(fr) = choice["finish_reason"].as_str() {
            final_finish = Some(fr.to_string());
        }
    }

    assert_eq!(reasoning_acc, "deep thought");
    assert_eq!(content_acc, "Answer.");
    assert_eq!(tool_names.get(&0).map(String::as_str), Some("read_file"));
    assert_eq!(
        tool_args.get(&0).map(String::as_str),
        Some("{\"path\":\"lib.rs\"}")
    );
    assert_eq!(tool_names.get(&1).map(String::as_str), Some("list_dir"));
    assert_eq!(tool_args.get(&1).map(String::as_str), Some("{}"));
    assert_eq!(final_finish.as_deref(), Some("tool_calls"));
}

#[tokio::test]
async fn streaming_cross_chunk_redaction_and_mid_stream_error_scrubbing() {
    let nim = MockServer::start().await;
    let secret = "dummy-split-secret-token-987654";

    let sse = format!(
        "data: {{\"id\":\"s1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"tok=dummy-split-\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"id\":\"s1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"secret-token-987654 ok\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"error\":{{\"message\":\"upstream failed with {secret}\",\"code\":500}}}}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, health, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(secret), "secret leaked in SSE stream: {raw}");
    assert!(raw.contains(REDACTION_MARKER));
    assert!(raw.contains("\"upstream_stream_error\""));
    assert_eq!(
        parse_sse_frames(&raw)
            .iter()
            .filter(|f| f.as_str() == "[DONE]")
            .count(),
        1
    );

    telemetry.flush().await.expect("flush");
    let snap = telemetry.snapshot();
    assert!(snap.redactions_count >= 2);
    assert_eq!(
        health.get("nvidia_nim").expect("track").state,
        TrackCircuitState::Degraded
    );
}

#[tokio::test]
async fn streaming_1mib_frame_cap_aborts_cleanly_without_panicking() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-1004";
    let huge_line = format!("data: {}", "a".repeat(1_048_600));

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(huge_line),
        )
        .mount(&nim)
        .await;

    let (state, _, health, _) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(raw.contains("frame_size_limit_exceeded"));
    assert_eq!(
        parse_sse_frames(&raw).last().map(String::as_str),
        Some("[DONE]")
    );
    assert_eq!(
        health.get("nvidia_nim").expect("track").state,
        TrackCircuitState::Degraded
    );
}

#[tokio::test]
async fn fail_closed_headers_logprobs_and_classification_sluice() {
    let relay = MockServer::start().await;
    let relay_secret = "dummy-relay-secret-token-1005";

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "relay-1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "public ok" },
                "finish_reason": "stop"
            }]
        })))
        .expect(1)
        .mount(&relay)
        .await;

    let untrusted_track = TrackConfig {
        id: "relay".to_string(),
        provider: "openrouter".to_string(),
        base_url: format!("{}/v1", relay.uri()),
        api_key_ref: "vault://relay".to_string(),
        trust_level: RouteTrustLevel::UntrustedRelay,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 1,
        baseline_track: None,
    };

    let (state, _, _, _) = make_test_runtime(
        vec![untrusted_track],
        BTreeMap::new(),
        vec![("relay", relay_secret)],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Invalid X-Workflow-Scene -> 400 Bad Request
    let bad_scene = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ASK")
        .json(&json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] }))
        .send()
        .await
        .expect("bad scene");
    assert_eq!(bad_scene.status(), 400);

    // 2. Invalid X-Project-Classification -> 400 Bad Request
    let bad_cls = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Project-Classification", "top_secret")
        .json(&json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] }))
        .send()
        .await
        .expect("bad cls");
    assert_eq!(bad_cls.status(), 400);

    // 3. Invalid logprobs / top_logprobs -> 400 Bad Request
    let bad_lp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Project-Classification", "public_L1")
        .json(&json!({
            "model": "m",
            "logprobs": 5,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("bad logprobs");
    assert_eq!(bad_lp.status(), 400);

    // 4. Classification Sluice blocks untrusted_relay for internal_L2 and secret_L3 -> 403 Forbidden
    for cls in ["internal_L2", "secret_L3"] {
        let forbidden = client
            .post(format!("http://{addr}/v1/chat/completions"))
            .header("X-Project-Classification", cls)
            .json(&json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] }))
            .send()
            .await
            .expect("sluice check");
        assert_eq!(forbidden.status(), 403, "expected 403 for {cls}");
    }

    // 5. public_L1 succeeds on untrusted_relay
    let ok = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .header("X-Project-Classification", "public_L1")
        .json(&json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] }))
        .send()
        .await
        .expect("public ok");
    assert_eq!(ok.status(), 200);
    assert_eq!(
        ok.headers()
            .get("X-Route-Trust-Level")
            .and_then(|v| v.to_str().ok()),
        Some("untrusted_relay")
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn circuit_breaker_failover_429_5xx_and_untrusted_exclusion() {
    let primary = MockServer::start().await;
    let secondary_trusted = MockServer::start().await;
    let secondary_untrusted = MockServer::start().await;

    let p_secret = "dummy-primary-secret-token-2001";
    let s_secret = "dummy-secondary-secret-token-2002";
    let u_secret = "dummy-untrusted-secret-token-2003";

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429).set_body_string(format!("rate limited for key {p_secret}")),
        )
        .expect(3)
        .mount(&primary)
        .await;

    // Untrusted relay must NEVER be called for internal_L2 failover!
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&secondary_untrusted)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "or-failover",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "reasoning": "failover thought",
                    "content": "served by openrouter"
                },
                "finish_reason": "stop"
            }]
        })))
        .expect(4)
        .mount(&secondary_trusted)
        .await;

    let untrusted_track = TrackConfig {
        id: "untrusted_backup".to_string(),
        provider: "openrouter".to_string(),
        base_url: format!("{}/v1", secondary_untrusted.uri()),
        api_key_ref: "vault://untrusted_backup".to_string(),
        trust_level: RouteTrustLevel::UntrustedRelay,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 2,
        baseline_track: None,
    };

    let trusted_track =
        openrouter_track("openrouter", format!("{}/v1", secondary_trusted.uri()), 3);

    let (state, _, health, _) = make_test_runtime(
        vec![
            nim_track(
                "nvidia_nim",
                format!("{}/v1", primary.uri()),
                1,
                StreamOptionsMode::Never,
            ),
            untrusted_track,
            trusted_track,
        ],
        BTreeMap::new(),
        vec![
            ("nvidia_nim", p_secret),
            ("untrusted_backup", u_secret),
            ("openrouter", s_secret),
        ],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // Run 4 requests: first 3 hit primary (429) -> trip primary circuit to Open, fail over to openrouter.
    // 4th request skips open primary completely (primary mock expects exact 3 calls!).
    for _ in 0..4 {
        let resp = client
            .post(format!("http://{addr}/v1/chat/completions"))
            .header("X-Project-Classification", "internal_L2")
            .json(&json!({
                "model": "deepseek/deepseek-v4-flash",
                "messages": [{ "role": "user", "content": "hello" }]
            }))
            .send()
            .await
            .expect("failover req");
        assert_eq!(resp.status(), 200);
        assert_eq!(
            resp.headers()
                .get("X-Active-Tier")
                .and_then(|v| v.to_str().ok()),
            Some("flash_guided")
        );
        let body: Value = resp.json().await.expect("json");
        assert_eq!(
            body["choices"][0]["message"]["content"],
            "served by openrouter"
        );
        assert_eq!(
            body["choices"][0]["message"]["reasoning_content"],
            "failover thought"
        );
    }

    let primary_health = health.get("nvidia_nim").expect("primary");
    assert_eq!(primary_health.state, TrackCircuitState::Open);
    assert_eq!(primary_health.consecutive_failures, 3);
    assert_eq!(primary_health.last_error_code, Some(429));
}

#[tokio::test]
async fn models_enrichment_healthz_telemetry_and_console_probes() {
    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "openrouter".to_string(),
            upstream_model: "deepseek/deepseek-v4-flash".to_string(),
            tier: None,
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

    let (state, _, _, _) = make_test_runtime(
        vec![openrouter_track(
            "openrouter",
            "http://127.0.0.1:1/v1".to_string(),
            1,
        )],
        aliases,
        vec![("openrouter", "dummy-or-secret-token-3001")],
    );
    let addr = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    let models_resp = client
        .get(format!("http://{addr}/v1/models"))
        .send()
        .await
        .expect("GET /v1/models");
    assert_eq!(models_resp.status(), 200);
    let models_json: Value = models_resp.json().await.expect("models json");
    assert_eq!(models_json["object"], "list");
    let item = &models_json["data"][0];
    assert_eq!(item["id"], "flash-default");
    assert_eq!(item["context_window"], 1_048_576);
    assert_eq!(item["max_output_tokens"], 393_216);
    assert_eq!(item["supports_reasoning"], true);
    assert_eq!(item["supports_function_calling"], true);
    assert_eq!(item["pricing"]["unpriced"], false);

    let health_resp = client
        .get(format!("http://{addr}/healthz"))
        .send()
        .await
        .expect("GET /healthz");
    assert_eq!(health_resp.status(), 200);
    let health_json: Value = health_resp.json().await.expect("healthz json");
    assert_eq!(health_json["tracks"][0]["track_id"], "openrouter");
    assert_eq!(health_json["tracks"][0]["state"], "healthy");
    assert!(health_json["telemetry"].is_object());

    let console_html = client
        .get(format!("http://{addr}/console"))
        .send()
        .await
        .expect("GET /console")
        .text()
        .await
        .expect("console html");
    if gw_proxy::has_embedded_spa() {
        assert!(console_html.contains("<div id=\"app\"></div>"));
        assert!(console_html.contains("classList.toggle('light', !isDark)"));
        assert!(console_html.contains("Agentic AI Gateway"));
    } else {
        assert!(console_html.contains("Probe /v1/models"));
        assert!(console_html.contains("Probe /mcp"));
        assert!(console_html.contains("--color-base-850"));
    }
}

#[tokio::test]
async fn streaming_openrouter_reasoning_unification_and_abort_handling() {
    let or = MockServer::start().await;
    let secret = "dummy-or-secret-token-4001";

    let sse = concat!(
        "data: {\"id\":\"or-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"step A \"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"or-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"step B\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"or-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"abort\"}]}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&or)
        .await;

    let (state, _, health, _) = make_test_runtime(
        vec![openrouter_track(
            "openrouter",
            format!("{}/v1", or.uri()),
            1,
        )],
        BTreeMap::new(),
        vec![("openrouter", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek/deepseek-v4-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "think" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    let frames = parse_sse_frames(&raw);

    let mut reasoning = String::new();
    let mut saw_abort_err = false;
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(f).expect("json");
        if let Some(r) = v["choices"][0]["delta"]["reasoning_content"].as_str() {
            reasoning.push_str(r);
        }
        if v.get("error").is_some() {
            saw_abort_err = true;
        }
    }
    assert_eq!(reasoning, "step A step B");
    assert!(saw_abort_err);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));
    assert_eq!(
        health.get("openrouter").expect("health").state,
        TrackCircuitState::Degraded
    );
}

#[tokio::test]
async fn upstream_4xx_5xx_error_body_scrubs_secrets_and_422_stream_options_retries() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-5001";

    // Case 1: 401 returns error containing secret -> must be scrubbed in returned JSON
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({ "error": { "message": format!("bad key {secret}") } })),
        )
        .expect(1)
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let err_resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send 401");
    assert_eq!(err_resp.status(), 401);
    let err_text = err_resp.text().await.expect("text");
    assert!(!err_text.contains(secret));
    assert!(err_text.contains(REDACTION_MARKER));
    telemetry.flush().await.expect("flush");
    assert!(telemetry.snapshot().redactions_count >= 1);

    // Case 2: 422 rejecting include_usage triggers single strip-and-retry
    let nim2 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            if body.get("stream_options").is_some() {
                ResponseTemplate::new(422).set_body_string("{\"detail\":\"unknown field include_usage\"}")
            } else {
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string("data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
            }
        })
        .expect(2)
        .mount(&nim2)
        .await;

    let (state2, _, health2, _) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim2.uri()),
            1,
            StreamOptionsMode::Auto,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr2 = spawn_proxy(state2).await;
    let ok_resp = reqwest::Client::new()
        .post(format!("http://{addr2}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send 422 retry");
    assert_eq!(ok_resp.status(), 200);
    let body2 = ok_resp.text().await.expect("sse");
    assert!(body2.contains("\"content\":\"ok\""));
    assert_eq!(
        health2.get("nvidia_nim").expect("health").state,
        TrackCircuitState::Healthy
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn streaming_same_index_tool_call_id_rotation_flushes_tail_and_scrubs_secrets() {
    let nim = MockServer::start().await;
    // >= 20-char active secret so StreamingRedactor maintains a >= 19-byte holdback tail.
    let secret = "dummy-rotation-secret-token-20chars";

    let sse = [
        format!(
            "data: {}\n\n",
            json!({
                "id": "r1",
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_1",
                            "type": "function",
                            "function": { "name": "first_tool", "arguments": "{\"a\":1}" }
                        }]
                    },
                    "finish_reason": null
                }]
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "id": "r1",
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_2",
                            "type": "function",
                            "function": { "name": "second_tool", "arguments": "{\"tok\":\"" }
                        }]
                    },
                    "finish_reason": null
                }]
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "id": "r1",
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "function": { "arguments": format!("{secret}\"}}") }
                        }]
                    },
                    "finish_reason": null
                }]
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "id": "r1",
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_3",
                            "type": "function",
                            "function": { "name": "third_tool", "arguments": "{\"b\":2}" }
                        }]
                    },
                    "finish_reason": "stop"
                }]
            })
        ),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "Run tools" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(secret), "secret leaked in SSE stream: {raw}");

    let frames = parse_sse_frames(&raw);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));

    let mut active_id: Option<String> = None;
    let mut names_by_id: BTreeMap<String, String> = BTreeMap::new();
    let mut args_by_id: BTreeMap<String, String> = BTreeMap::new();
    let mut first_seen_frame: BTreeMap<String, usize> = BTreeMap::new();
    let mut call_1_args_frame: Option<usize> = None;

    for (frame_idx, f) in frames.iter().enumerate() {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("valid json frame");
        if let Some(tcs) = val["choices"][0]["delta"]["tool_calls"].as_array() {
            for tc in tcs {
                assert_eq!(tc["index"].as_u64(), Some(0));
                if let Some(new_id) = tc["id"].as_str() {
                    active_id = Some(new_id.to_string());
                    first_seen_frame
                        .entry(new_id.to_string())
                        .or_insert(frame_idx);
                }
                let id = active_id.clone().expect("active tool call id");
                if let Some(name) = tc["function"]["name"].as_str() {
                    names_by_id.entry(id.clone()).or_default().push_str(name);
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    if id == "call_1" {
                        call_1_args_frame = Some(frame_idx);
                    }
                    args_by_id.entry(id).or_default().push_str(args);
                }
            }
        }
    }

    assert_eq!(
        names_by_id.get("call_1").map(String::as_str),
        Some("first_tool")
    );
    assert_eq!(
        args_by_id.get("call_1").map(String::as_str),
        Some("{\"a\":1}"),
        "short tail arguments of rotated-out call_1 must be preserved 100%"
    );
    assert!(
        call_1_args_frame.expect("call_1 args frame") < first_seen_frame["call_2"],
        "pre-rotation flush for call_1 must arrive before rotated call_2 frame"
    );
    assert_eq!(
        names_by_id.get("call_2").map(String::as_str),
        Some("second_tool")
    );
    assert_eq!(
        args_by_id.get("call_2").map(String::as_str),
        Some(format!("{{\"tok\":\"{REDACTION_MARKER}\"}}").as_str())
    );
    assert_eq!(
        names_by_id.get("call_3").map(String::as_str),
        Some("third_tool")
    );
    assert_eq!(
        args_by_id.get("call_3").map(String::as_str),
        Some("{\"b\":2}")
    );

    telemetry.flush().await.expect("flush");
    let snap = telemetry.snapshot();
    assert!(snap.redactions_count >= 1);
    assert!(snap.completion_tokens >= 1);
}

#[tokio::test]
async fn streaming_ignores_null_error_field_on_normal_sse_chunks() {
    let nim = MockServer::start().await;
    let secret = "dummy-nim-secret-token-6001";

    let sse = concat!(
        "data: {\"id\":\"n1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello \"},\"finish_reason\":null}],\"error\":null}\n\n",
        "data: {\"id\":\"n1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"world!\"},\"finish_reason\":\"stop\"}],\"error\":null}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, health, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains("upstream_stream_error"));

    let frames = parse_sse_frames(&raw);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));

    let mut content = String::new();
    let mut final_finish = None;
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("valid json frame");
        assert!(
            val.get("error").is_none_or(Value::is_null),
            "unexpected non-null error in frame: {val}"
        );
        if let Some(c) = val["choices"][0]["delta"]["content"].as_str() {
            content.push_str(c);
        }
        if let Some(fr) = val["choices"][0]["finish_reason"].as_str() {
            final_finish = Some(fr.to_string());
        }
    }

    assert_eq!(content, "Hello world!");
    assert_eq!(final_finish.as_deref(), Some("stop"));
    let track_health = health.get("nvidia_nim").expect("health");
    assert_eq!(track_health.state, TrackCircuitState::Healthy);
    assert_eq!(track_health.consecutive_failures, 0);

    telemetry.flush().await.expect("flush");
    let snap = telemetry.snapshot();
    assert_eq!(snap.total_requests, 1);
    assert!(snap.completion_tokens >= 1);
}

#[tokio::test]
async fn streaming_overlapping_prefix_secrets_do_not_leak_suffix_across_sse_deltas() {
    let nim = MockServer::start().await;
    let short_secret = "dummy_prefix_aa";
    let long_secret = "dummy_prefix_aa_longer_tok";

    let sse = concat!(
        "data: {\"id\":\"ov-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"key=dummy_prefix_aa\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"ov-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"_longer_tok done\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", short_secret), ("nim_long", long_secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(short_secret), "short secret leaked: {raw}");
    assert!(!raw.contains(long_secret), "long secret leaked: {raw}");
    assert!(
        !raw.contains("_longer_tok"),
        "overlapping suffix leaked in SSE stream: {raw}"
    );

    let frames = parse_sse_frames(&raw);
    let mut content = String::new();
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("json frame");
        if let Some(c) = val["choices"][0]["delta"]["content"].as_str() {
            content.push_str(c);
        }
    }
    assert_eq!(content, format!("key={REDACTION_MARKER} done"));

    telemetry.flush().await.expect("flush");
    assert_eq!(telemetry.snapshot().redactions_count, 1);
}

#[tokio::test]
async fn streaming_shifted_prefix_secrets_do_not_leak_across_sse_deltas() {
    let nim = MockServer::start().await;
    let short_secret = "dummy_shorter_a";
    let long_secret = "xdummy_shorter_a_longer";

    let sse = concat!(
        "data: {\"id\":\"sp-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"pre:xdummy_shorter_a\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"sp-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"_longer:post\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", short_secret), ("nim_long", long_secret)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(short_secret), "short secret leaked: {raw}");
    assert!(!raw.contains(long_secret), "long secret leaked: {raw}");
    assert!(
        !raw.contains("_longer"),
        "shifted prefix suffix leaked in SSE stream: {raw}"
    );

    let frames = parse_sse_frames(&raw);
    let mut content = String::new();
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("json frame");
        if let Some(c) = val["choices"][0]["delta"]["content"].as_str() {
            content.push_str(c);
        }
    }
    assert_eq!(content, format!("pre:{REDACTION_MARKER}:post"));

    telemetry.flush().await.expect("flush");
    assert_eq!(telemetry.snapshot().redactions_count, 1);
}

#[tokio::test]
async fn marker_overlapping_secret_does_not_corrupt_sse_or_non_json_error_responses() {
    let nim = MockServer::start().await;
    let marker_overlap = "ED_SECRET]";
    let token = "tok_12345678";

    let sse = concat!(
        "data: {\"id\":\"mo-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"key=tok_12345678 ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", token), ("marker_overlap", marker_overlap)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send sse");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(token));
    assert!(!raw.contains("GATEWAY_REDACT["));
    assert!(raw.contains(REDACTION_MARKER));

    let frames = parse_sse_frames(&raw);
    let mut content = String::new();
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("json frame");
        if let Some(c) = val["choices"][0]["delta"]["content"].as_str() {
            content.push_str(c);
        }
    }
    assert_eq!(content, format!("key={REDACTION_MARKER} ok"));

    telemetry.flush().await.expect("flush");
    assert_eq!(telemetry.snapshot().redactions_count, 1);

    // Non-JSON 401 upstream error body must also preserve exact REDACTION_MARKER with count == 1
    let nim_err = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(format!("Unauthorized for key {token}")),
        )
        .mount(&nim_err)
        .await;

    let (state_err, _, _, telemetry_err) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim_err.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", token), ("marker_overlap", marker_overlap)],
    );
    let addr_err = spawn_proxy(state_err).await;

    let err_resp = reqwest::Client::new()
        .post(format!("http://{addr_err}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send 401");

    assert_eq!(err_resp.status(), 401);
    let err_json: Value = err_resp.json().await.expect("err json");
    assert_eq!(
        err_json["error"]["message"],
        format!("Unauthorized for key {REDACTION_MARKER}")
    );

    telemetry_err.flush().await.expect("flush err");
    assert_eq!(telemetry_err.snapshot().redactions_count, 1);
}

#[tokio::test]
async fn streaming_echoed_marker_is_preserved_idempotently_across_sse_deltas() {
    let nim = MockServer::start().await;
    let marker_overlap = "ED_SECRET]";
    let token = "tok_12345678";

    let sse = format!(
        "data: {{\"id\":\"em-1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"already={REDACTION_MARKER} new=tok_\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"id\":\"em-1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"12345678 done\"}},\"finish_reason\":\"stop\"}}]}}\n\n\
         data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&nim)
        .await;

    let (state, _, _, telemetry) = make_test_runtime(
        vec![nim_track(
            "nvidia_nim",
            format!("{}/v1", nim.uri()),
            1,
            StreamOptionsMode::Never,
        )],
        BTreeMap::new(),
        vec![("nvidia_nim", token), ("marker_overlap", marker_overlap)],
    );
    let addr = spawn_proxy(state).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .json(&json!({
            "model": "deepseek-ai/deepseek-v3.2",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("send");

    assert_eq!(resp.status(), 200);
    let raw = resp.text().await.expect("raw sse");
    assert!(!raw.contains(token));
    assert!(!raw.contains("GATEWAY_REDACT["));

    let frames = parse_sse_frames(&raw);
    let mut content = String::new();
    for f in &frames {
        if f == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(f).expect("json frame");
        if let Some(c) = val["choices"][0]["delta"]["content"].as_str() {
            content.push_str(c);
        }
    }
    assert_eq!(
        content,
        format!("already={REDACTION_MARKER} new={REDACTION_MARKER} done")
    );

    telemetry.flush().await.expect("flush");
    assert_eq!(telemetry.snapshot().redactions_count, 1);
}
