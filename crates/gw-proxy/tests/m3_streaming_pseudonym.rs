use std::convert::Infallible;
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::routing::post;
use axum::Router;
use bytes::Bytes;
use gw_core::{
    ActiveTier, GatewayConfig, ModelAliasConfig, ModelPricingCatalog, RouteTrustLevel,
    StreamOptionsMode, TrackConfig, TrackHealthRegistry,
};
use gw_enterprise::ReversiblePseudonymizer;
use gw_proxy::{EnterpriseProxyHandle, ProxyRuntime, ProxyState};
use gw_vault::{
    CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor,
    REDACTION_MARKER,
};
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sse_and_non_streaming_pseudonym_restoration_before_virtual_tool_lowering_with_2byte_chunks(
) {
    let leaked_secret = "dummy-upstream-echo-secret-4242";
    // Sensitive business literal containing BOTH double-quote `"` and backslash `\`!
    let tricky_identifier = r#"cfg"win\key"#;

    let secret_for_srv = leaked_secret.to_string();
    let sse_upstream = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(req_body): axum::Json<Value>| {
            let sec = secret_for_srv.clone();
            async move {
                let is_stream = req_body["stream"].as_bool().unwrap_or(false);
                let req_str = req_body.to_string();
                assert!(!req_str.contains(r#"cfg\"win\\key"#));
                assert!(req_str.contains("gw_ident_0001"));

                if !is_stream {
                    let non_stream_json = json!({
                        "id": "chatcmpl-ns-pseudo",
                        "object": "chat.completion",
                        "model": "flash-default",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": format!("Found gw_ident_0001 (echo={sec})"),
                                "tool_calls": [{
                                    "id": "call_ns_1",
                                    "type": "function",
                                    "function": {
                                        "name": "safe_code_search",
                                        "arguments": "{\"pattern\":\"gw_ident_0001\",\"path\":\"src\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 20, "completion_tokens": 15, "total_tokens": 35 }
                    });
                    return axum::response::IntoResponse::into_response(axum::Json(
                        non_stream_json,
                    ));
                }

                let f1 = json!({
                    "id": "chatcmpl-sse-pseudo",
                    "object": "chat.completion.chunk",
                    "model": "flash-default",
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "role": "assistant",
                            "reasoning_content": format!("checking gw_ident_0001 {sec}"),
                            "content": "Searching gw_ident_0001",
                            "tool_calls": [{
                                "index": 0,
                                "id": "call_sse_1",
                                "type": "function",
                                "function": {
                                    "name": "safe_code_search",
                                    "arguments": "{\"pattern\":\"gw_id"
                                }
                            }]
                        },
                        "finish_reason": Value::Null
                    }]
                });
                let f2 = json!({
                    "id": "chatcmpl-sse-pseudo",
                    "object": "chat.completion.chunk",
                    "model": "flash-default",
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "function": {
                                    "arguments": "ent_0001\",\"path\":\"src\"}"
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }]
                });
                let full_sse = format!("data: {f1}\n\ndata: {f2}\n\ndata: [DONE]\n\n");
                let two_byte_chunks: Vec<Result<Bytes, Infallible>> = full_sse
                    .as_bytes()
                    .chunks(2)
                    .map(|c| Ok(Bytes::copy_from_slice(c)))
                    .collect();

                axum::response::Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(tokio_stream::iter(two_byte_chunks)))
                    .expect("sse response")
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let upstream_addr = listener.local_addr().expect("addr");
    let upstream_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, sse_upstream).await;
    });

    let redactor = Arc::new(SecretRedactor::new());
    redactor.register_secret(leaked_secret).expect("register");
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions::default(),
    ));
    broker
        .set_secret("nim_key", "dummy-nim-key-secret-7777")
        .expect("nim key");

    let mut cfg = GatewayConfig::default();
    cfg.tracks.push(TrackConfig {
        id: "nim".to_string(),
        provider: "nvidia_nim".to_string(),
        base_url: format!("http://{upstream_addr}/v1"),
        api_key_ref: "vault://nim_key".to_string(),
        trust_level: RouteTrustLevel::Verified3rd,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 1,
        baseline_track: None,
    });
    cfg.model_aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "nim".to_string(),
            upstream_model: "thinkingmachines/inkling-2-mini".to_string(),
            tier: Some(ActiveTier::FlashGuided),
            model_family: Some("inkling".to_string()),
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );
    cfg.enterprise.enabled = true;
    cfg.enterprise.pseudonymization.enabled = true;

    let pseudonymizer = Arc::new(
        ReversiblePseudonymizer::new([tricky_identifier], Vec::<String>::new()).expect("p"),
    );
    let registry = Arc::new(TrackHealthRegistry::from_tracks(&cfg.tracks));
    let catalog = Arc::new(ModelPricingCatalog::from_embedded().expect("catalog"));
    let app = gw_proxy::router(ProxyState::from_runtime(
        ProxyRuntime::new(
            Arc::new(cfg),
            broker,
            Arc::clone(&redactor),
            registry,
            catalog,
            None,
            reqwest::Client::new(),
        )
        .with_enterprise(EnterpriseProxyHandle::default().with_pseudonymizer(pseudonymizer)),
    ));

    let bash_tools = json!([{
        "type": "function",
        "function": { "name": "bash", "parameters": { "type": "object" } }
    }]);

    // A. Non-streaming round-trip
    let ns_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "flash-default",
                        "messages": [{"role": "user", "content": format!("Find {tricky_identifier} in src")}],
                        "tools": bash_tools,
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ns_resp.status(), StatusCode::OK);
    let ns_raw = String::from_utf8(
        to_bytes(ns_resp.into_body(), 64 * 1024)
            .await
            .expect("bytes")
            .to_vec(),
    )
    .expect("utf8");
    assert!(!ns_raw.contains(leaked_secret));
    assert!(ns_raw.contains(REDACTION_MARKER));
    let ns_json: Value = serde_json::from_str(&ns_raw).expect("ns json");
    assert!(ns_json["choices"][0]["message"]["content"]
        .as_str()
        .expect("content")
        .contains(tricky_identifier));
    let ns_tc = &ns_json["choices"][0]["message"]["tool_calls"][0]["function"];
    assert_eq!(ns_tc["name"], "bash");
    let ns_cmd_json: Value = serde_json::from_str(ns_tc["arguments"].as_str().expect("args"))
        .expect("valid lowered json");
    assert_eq!(
        ns_cmd_json["command"],
        format!("rg -n --fixed-strings --max-count 50 -- '{tricky_identifier}' 'src'")
    );

    // B. Streaming SSE round-trip across 2-byte TCP splits!
    let sse_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "flash-default",
                        "messages": [{"role": "user", "content": format!("Find {tricky_identifier} in src")}],
                        "tools": bash_tools,
                        "stream": true
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let sse_raw = String::from_utf8(
        to_bytes(sse_resp.into_body(), 128 * 1024)
            .await
            .expect("bytes")
            .to_vec(),
    )
    .expect("utf8");
    assert!(!sse_raw.contains(leaked_secret));
    assert!(!sse_raw.contains("gw_ident_0001"));
    assert!(sse_raw.contains(REDACTION_MARKER));

    let mut combined_content = String::new();
    let mut combined_reasoning = String::new();
    let mut lowered_cmd: Option<String> = None;
    for block in sse_raw.split("\n\n") {
        let Some(data) = block.trim().strip_prefix("data: ") else {
            continue;
        };
        if data == "[DONE]" {
            continue;
        }
        let frame: Value = serde_json::from_str(data).expect("frame json");
        let delta = &frame["choices"][0]["delta"];
        if let Some(c) = delta["content"].as_str() {
            combined_content.push_str(c);
        }
        if let Some(r) = delta["reasoning_content"].as_str() {
            combined_reasoning.push_str(r);
        }
        if let Some(tcs) = delta["tool_calls"].as_array() {
            for tc in tcs {
                if tc["function"]["name"] == "bash" {
                    let parsed_args: Value =
                        serde_json::from_str(tc["function"]["arguments"].as_str().expect("args"))
                            .expect("lowered args json");
                    lowered_cmd = parsed_args["command"].as_str().map(str::to_string);
                }
            }
        }
    }
    assert_eq!(combined_content, format!("Searching {tricky_identifier}"));
    assert_eq!(
        combined_reasoning,
        format!("checking {tricky_identifier} {REDACTION_MARKER}")
    );
    assert_eq!(
        lowered_cmd.as_deref(),
        Some(
            format!("rg -n --fixed-strings --max-count 50 -- '{tricky_identifier}' 'src'").as_str()
        )
    );
    upstream_handle.abort();
}
