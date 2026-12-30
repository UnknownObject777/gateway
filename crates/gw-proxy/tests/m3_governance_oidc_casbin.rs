use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::routing::post;
use axum::Router;
use gw_core::{
    ActiveTier, GatewayConfig, ModelAliasConfig, ModelPricingCatalog, ProjectClassification,
    RouteTrustLevel, StreamOptionsMode, TrackConfig, TrackHealthRegistry, WorkflowScene,
};
use gw_enterprise::{
    CasbinGovernor, OidcAuthenticator, OidcConfig, OtelTracer, OtelTracerConfig, QuotaRule,
    ReversiblePseudonymizer, SqliteQuotaLedger,
};
use gw_memory::{
    DeterministicHashEmbedder, MemoryBackend, MemoryKind, RecordMemoryInput, SqliteMemoryStore,
};
use gw_proxy::{EnterpriseProxyHandle, ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

fn make_hs256_jwt(secret: &[u8], sub: &str, role: &str, exp: u64) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    use sha2::Sha256;

    fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
        use sha2::Digest;
        let mut k_block = [0u8; 64];
        if key.len() > 64 {
            let hashed = Sha256::digest(key);
            k_block[..32].copy_from_slice(&hashed);
        } else {
            k_block[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..64 {
            ipad[i] ^= k_block[i];
            opad[i] ^= k_block[i];
        }
        let mut inner = Sha256::new();
        inner.update(ipad);
        inner.update(msg);
        let inner_hash = inner.finalize();

        let mut outer = Sha256::new();
        outer.update(opad);
        outer.update(inner_hash);
        let out = outer.finalize();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&out);
        arr
    }

    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(
        json!({
            "sub": sub,
            "role": role,
            "exp": exp,
        })
        .to_string(),
    );
    let signing_input = format!("{header}.{claims}");
    let sig = URL_SAFE_NO_PAD.encode(hmac_sha256(secret, signing_input.as_bytes()));
    format!("{signing_input}.{sig}")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn oidc_route_exemption_casbin_403_quota_429_null_bounds_and_pseudonymized_sluice_isolation()
{
    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = Arc::clone(&captured_bodies);
    let mock_upstream = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(body): axum::Json<Value>| {
            let cap = Arc::clone(&cap_clone);
            async move {
                cap.lock().expect("lock").push(body);
                axum::Json(json!({
                    "id": "chatcmpl-ent-1",
                    "object": "chat.completion",
                    "model": "relay-flash",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "Contacted gw_dom_0001.example safely"
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 30, "completion_tokens": 10, "total_tokens": 40 }
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let upstream_addr = listener.local_addr().expect("addr");
    let upstream_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_upstream).await;
    });

    let redactor = Arc::new(SecretRedactor::new());
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions::default(),
    ));
    broker
        .set_secret("relay_key", "dummy-relay-track-secret-1111")
        .expect("relay key");
    let jwt_hmac_secret = "dummy-oidc-hs256-signing-secret-9999";
    broker
        .set_secret("oidc_hmac", jwt_hmac_secret)
        .expect("oidc secret");

    let mut cfg = GatewayConfig::default();
    cfg.server.bind_addr = "127.0.0.1:8787".to_string();
    cfg.tracks.push(TrackConfig {
        id: "untrusted_relay_track".to_string(),
        provider: "openrouter".to_string(),
        base_url: format!("http://{upstream_addr}/v1"),
        api_key_ref: "vault://relay_key".to_string(),
        trust_level: RouteTrustLevel::UntrustedRelay,
        tier: ActiveTier::FlashGuided,
        stream_options_mode: StreamOptionsMode::Never,
        priority: 1,
        baseline_track: None,
    });
    cfg.model_aliases.insert(
        "relay-flash".to_string(),
        serde_json::from_value::<ModelAliasConfig>(json!({
            "track": "untrusted_relay_track",
            "upstream_model": "deepseek/deepseek-v4-flash",
            "tier": "flash_guided",
            "model_family": "deepseek"
        }))
        .expect("alias"),
    );
    cfg.enterprise.enabled = true;
    cfg.enterprise.oidc.enabled = true;
    cfg.enterprise.oidc.hmac_secret_ref = Some("vault://oidc_hmac".to_string());
    cfg.enterprise.casbin.enabled = true;
    cfg.enterprise.pseudonymization.enabled = true;
    cfg.enterprise.otel.enabled = true;
    let cfg = Arc::new(cfg);

    let oidc = Arc::new(
        OidcAuthenticator::new(
            &OidcConfig {
                hmac_secret_ref: Some("vault://oidc_hmac".to_string()),
                ..OidcConfig::default()
            },
            Some(&broker),
        )
        .expect("oidc"),
    );

    let casbin_model = include_str!("../../../configs/casbin_model.conf");
    let casbin_policy = "\
p, developer, internal_L2, refactor, untrusted_relay, pseudonymized
p, developer, public_L1, *, untrusted_relay, direct
";
    let casbin = Arc::new(
        CasbinGovernor::from_model_and_policy_str(casbin_model, casbin_policy)
            .await
            .expect("casbin"),
    );

    // Token-only rule (max_cost_usd = None -> null) + cost-only rule (max_tokens = None -> null)
    let quota_ledger = Arc::new(
        SqliteQuotaLedger::open_in_memory(vec![
            QuotaRule {
                role: "developer".to_string(),
                classification: ProjectClassification::InternalL2,
                scene: Some(WorkflowScene::Refactor),
                window_seconds: 3600,
                max_tokens: Some(45),
                max_cost_usd: None,
            },
            QuotaRule {
                role: "auditor".to_string(),
                classification: ProjectClassification::PublicL1,
                scene: None,
                window_seconds: 86400,
                max_tokens: None,
                max_cost_usd: Some(25.0),
            },
        ])
        .expect("quota"),
    );

    let pseudonymizer = Arc::new(
        ReversiblePseudonymizer::new(["proj_odin_core"], ["vault.corp.internal"])
            .expect("pseudonymizer"),
    );
    let otel = Arc::new(OtelTracer::new(
        OtelTracerConfig {
            otlp_http_endpoint: None,
            ..OtelTracerConfig::default()
        },
        (*redactor).clone(),
    ));

    let mem_store: Arc<dyn MemoryBackend> = Arc::new(
        SqliteMemoryStore::open_in_memory(
            Arc::clone(&redactor),
            Arc::new(DeterministicHashEmbedder::default()),
        )
        .expect("mem"),
    );
    mem_store
        .record_memory(RecordMemoryInput {
            id: Some("mem_l1_public".to_string()),
            project_id: "default".to_string(),
            classification: ProjectClassification::PublicL1,
            kind: MemoryKind::Pitfall,
            scene: Some(WorkflowScene::Refactor),
            title: "PUBLIC_L1_SAFE_HINT".to_string(),
            trigger_condition: "deploy service".to_string(),
            error_pattern: String::new(),
            recommended_fix: "Always run health check".to_string(),
            negative_snippet: None,
            positive_snippet: None,
            anchor_paths: Vec::new(),
            now_ms: 1_700_000_000_000,
        })
        .await
        .expect("seed L1");
    mem_store
        .record_memory(RecordMemoryInput {
            id: Some("mem_l2_private".to_string()),
            project_id: "default".to_string(),
            classification: ProjectClassification::InternalL2,
            kind: MemoryKind::Pitfall,
            scene: Some(WorkflowScene::Refactor),
            title: "INTERNAL_L2_MUST_STAY_WITHHELD".to_string(),
            trigger_condition: "deploy service".to_string(),
            error_pattern: String::new(),
            recommended_fix: "Internal cluster topology".to_string(),
            negative_snippet: None,
            positive_snippet: None,
            anchor_paths: Vec::new(),
            now_ms: 1_700_000_000_100,
        })
        .await
        .expect("seed L2");

    let registry = Arc::new(TrackHealthRegistry::from_tracks(&cfg.tracks));
    let catalog = Arc::new(ModelPricingCatalog::from_embedded().expect("catalog"));
    let state = ProxyState::from_runtime(
        ProxyRuntime::new(
            Arc::clone(&cfg),
            Arc::clone(&broker),
            Arc::clone(&redactor),
            registry,
            catalog,
            None,
            reqwest::Client::new(),
        )
        .with_memory(mem_store)
        .with_enterprise(
            EnterpriseProxyHandle::default()
                .with_oidc(Arc::clone(&oidc))
                .with_casbin(casbin)
                .with_quota_ledger(quota_ledger)
                .with_pseudonymizer(pseudonymizer)
                .with_otel_tracer(otel),
        ),
    );
    let app = gw_proxy::router(state.clone());

    // 1. OIDC exemptions on loopback + verify optional quota bounds serialize as JSON null!
    for exempt_uri in ["/healthz", "/console"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(exempt_uri)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK, "exempt {exempt_uri}");
    }
    let gov_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/governance/status")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("gov status");
    assert_eq!(gov_resp.status(), StatusCode::OK);
    let gov_json: Value = serde_json::from_slice(
        &to_bytes(gov_resp.into_body(), 32 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(gov_json["quotas"][0]["workflow_scene"], "refactor");
    assert_eq!(gov_json["quotas"][0]["max_tokens"], 45);
    assert!(gov_json["quotas"][0]["max_cost_usd"].is_null());
    assert!(gov_json["quotas"][1]["workflow_scene"].is_null());
    assert!(gov_json["quotas"][1]["max_tokens"].is_null());
    assert_eq!(gov_json["quotas"][1]["max_cost_usd"], 25.0);

    // Non-loopback bind_addr requires Bearer JWT on /api/*
    let mut non_loopback_state = state.clone();
    non_loopback_state.bind_addr = "0.0.0.0:8787".to_string();
    let non_loopback_app = gw_proxy::router(non_loopback_state);
    let api_no_token = non_loopback_app
        .oneshot(
            Request::builder()
                .uri("/api/governance/status")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(api_no_token.status(), StatusCode::UNAUTHORIZED);

    // 2. /v1/chat/completions without Bearer returns 401
    let no_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "relay-flash",
                        "messages": [{"role": "user", "content": "hi"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    // 3. Contractor JWT denied by Casbin -> 403 Forbidden
    let contractor_jwt = make_hs256_jwt(
        jwt_hmac_secret.as_bytes(),
        "user_contractor",
        "contractor",
        4_102_444_800,
    );
    let casbin_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {contractor_jwt}"))
                .header("x-workflow-scene", "refactor")
                .header("x-project-classification", "internal_L2")
                .body(Body::from(
                    json!({
                        "model": "relay-flash",
                        "messages": [{"role": "user", "content": "deploy service to vault.corp.internal"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(casbin_denied.status(), StatusCode::FORBIDDEN);

    // 4. Developer JWT permitted via "pseudonymized" Casbin rule -> outbound pseudonymized,
    //    inbound restored, AND InternalL2 memory strictly withheld from untrusted_relay!
    let dev_jwt = make_hs256_jwt(
        jwt_hmac_secret.as_bytes(),
        "user_dev",
        "developer",
        4_102_444_800,
    );
    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {dev_jwt}"))
                .header("x-workflow-scene", "refactor")
                .header("x-project-classification", "internal_L2")
                .body(Body::from(
                    json!({
                        "model": "relay-flash",
                        "messages": [{"role": "user", "content": "deploy service to vault.corp.internal"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert!(ok_resp.headers().contains_key("traceparent"));
    let ok_json: Value = serde_json::from_slice(
        &to_bytes(ok_resp.into_body(), 64 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(
        ok_json["choices"][0]["message"]["content"],
        "Contacted vault.corp.internal safely"
    );

    let sent_upstream = {
        let guard = captured_bodies.lock().expect("lock");
        assert_eq!(guard.len(), 1);
        guard[0].clone()
    };
    let sent_str = sent_upstream.to_string();
    assert!(!sent_str.contains("vault.corp.internal"));
    assert!(sent_str.contains("gw_dom_0001.example"));
    assert!(sent_str.contains("PUBLIC_L1_SAFE_HINT"));
    assert!(!sent_str.contains("INTERNAL_L2_MUST_STAY_WITHHELD"));

    // 5. Second request from developer exceeds 45-token rolling quota -> 429 Too Many Requests!
    let quota_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {dev_jwt}"))
                .header("x-workflow-scene", "refactor")
                .header("x-project-classification", "internal_L2")
                .body(Body::from(
                    json!({
                        "model": "relay-flash",
                        "messages": [{"role": "user", "content": "second turn over budget"}],
                        "stream": false
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(quota_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let quota_err: Value = serde_json::from_slice(
        &to_bytes(quota_resp.into_body(), 16 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(quota_err["error"]["code"], "quota_exceeded");

    // 6. Verify /api/governance/traces recorded OTel span with governance DLP attributes
    let traces_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/governance/traces")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(traces_resp.status(), StatusCode::OK);
    let traces_json: Value = serde_json::from_slice(
        &to_bytes(traces_resp.into_body(), 64 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    let spans = traces_json["spans"].as_array().expect("spans");
    assert_ne!(spans.as_slice(), &[] as &[Value]);
    assert!(spans.iter().any(|s| {
        s["attributes"]["gw.egress_mode"] == "pseudonymized"
            && s["attributes"]["gw.pseudonym_replacements"] == "1"
    }));

    upstream_handle.abort();
}
