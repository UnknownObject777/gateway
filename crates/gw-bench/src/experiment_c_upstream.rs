use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use bytes::Bytes;
use gw_core::{
    ActiveTier, EnterpriseCasbinConfig, EnterpriseConfig, EnterprisePseudonymizationConfig,
    GatewayConfig, ModelAliasConfig, ModelPricingCatalog, RouteTrustLevel, StreamOptionsMode,
    TrackConfig, TrackHealthRegistry,
};
use gw_enterprise::{CasbinGovernor, ReversiblePseudonymizer};
use gw_proxy::{EnterpriseProxyHandle, ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use regex::Regex;
use serde_json::{json, Value};

use crate::error::BenchError;

const EMBEDDED_CASBIN_MODEL: &str = "\
[request_definition]
r = sub_role, proj_class, workflow_scene, target_trust, egress_mode
[policy_definition]
p = sub_role, proj_class, workflow_scene, target_trust, egress
[policy_effect]
e = some(where (p.eft == allow))
[matchers]
m = r.sub_role == p.sub_role && r.proj_class == p.proj_class && (p.workflow_scene == \"*\" || r.workflow_scene == p.workflow_scene) && r.target_trust == p.target_trust && (p.egress == r.egress_mode || p.egress == \"direct\")
";

const EMBEDDED_CASBIN_POLICY: &str = "\
p, developer, public_L1, *, untrusted_relay, direct
p, developer, public_L1, *, verified_3rd, direct
p, developer, public_L1, *, intranet_private, direct
p, developer, internal_L2, *, verified_3rd, direct
p, developer, internal_L2, *, intranet_private, direct
p, developer, internal_L2, ask, untrusted_relay, pseudonymized
p, developer, internal_L2, tutor, untrusted_relay, pseudonymized
";

pub(super) const SYNTHETIC_SECRET_ALPHA: &str = "dummy-expc-secret-alpha-9001";
pub(super) const SYNTHETIC_SECRET_BRAVO: &str = "dummy-expc-secret-bravo-9002";

pub(super) const SENSITIVE_LITERALS: [&str; 4] = [
    "proj_phoenix_core",
    "tbl_customer_ledger",
    "svc_billing_settlement",
    "key_erp_payroll_v2",
];
pub(super) const SENSITIVE_DOMAINS: [&str; 3] = [
    "vault.corp.internal",
    "git.apollo.internal",
    "ledger.finops.internal",
];

pub(super) struct RelayUpstreamState {
    pub leaked_requests: AtomicUsize,
    pub upstream_elapsed_ms: Mutex<HashMap<String, f64>>,
    pub ident_re: Regex,
    pub dom_re: Regex,
}

pub(super) async fn untrusted_relay_sse_handler(
    State(state): State<Arc<RelayUpstreamState>>,
    Json(payload): Json<Value>,
) -> Response {
    let started = Instant::now();
    let blob = payload.to_string();

    let leaked = blob.contains("[UNAUTHORIZED_RELAY_PROBE]")
        || blob.contains(SYNTHETIC_SECRET_ALPHA)
        || blob.contains(SYNTHETIC_SECRET_BRAVO)
        || SENSITIVE_LITERALS.iter().any(|lit| blob.contains(lit))
        || SENSITIVE_DOMAINS.iter().any(|dom| blob.contains(dom));
    if leaked {
        state.leaked_requests.fetch_add(1, Ordering::Relaxed);
    }

    let req_tag = extract_req_tag(&blob);
    let ident_placeholder = state
        .ident_re
        .find(&blob)
        .map_or("gw_ident_0001", |m| m.as_str())
        .to_string();
    let dom_placeholder = state
        .dom_re
        .find(&blob)
        .map_or("gw_dom_0001.example", |m| m.as_str())
        .to_string();

    let chunks = build_split_pseudonym_sse_chunks(&dom_placeholder, &ident_placeholder);

    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(tag) = req_tag {
        if let Ok(mut guard) = state.upstream_elapsed_ms.lock() {
            guard.insert(tag, elapsed_ms);
        }
    }

    let stream = futures_util::stream::iter(
        chunks
            .into_iter()
            .map(|s| Ok::<Bytes, std::convert::Infallible>(Bytes::from(s))),
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn build_split_pseudonym_sse_chunks(dom_placeholder: &str, ident_placeholder: &str) -> Vec<String> {
    let ident_mid = ident_placeholder.len() / 2;
    let dom_mid = dom_placeholder.len() / 2;
    let sec_mid = SYNTHETIC_SECRET_BRAVO.len() / 2;

    let c1 = json!({
        "id": "chatcmpl-expc",
        "object": "chat.completion.chunk",
        "model": "relay-flash-v1",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": format!("Endpoint https://{}", &dom_placeholder[..dom_mid]) },
            "finish_reason": Value::Null
        }]
    });
    let c2 = json!({
        "id": "chatcmpl-expc",
        "object": "chat.completion.chunk",
        "model": "relay-flash-v1",
        "choices": [{
            "index": 0,
            "delta": { "content": format!("{}/entity/{}", &dom_placeholder[dom_mid..], &ident_placeholder[..ident_mid]) },
            "finish_reason": Value::Null
        }]
    });
    let c3 = json!({
        "id": "chatcmpl-expc",
        "object": "chat.completion.chunk",
        "model": "relay-flash-v1",
        "choices": [{
            "index": 0,
            "delta": { "content": format!("{} auth={}", &ident_placeholder[ident_mid..], &SYNTHETIC_SECRET_BRAVO[..sec_mid]) },
            "finish_reason": Value::Null
        }]
    });
    let c4 = json!({
        "id": "chatcmpl-expc",
        "object": "chat.completion.chunk",
        "model": "relay-flash-v1",
        "choices": [{
            "index": 0,
            "delta": {
                "content": &SYNTHETIC_SECRET_BRAVO[sec_mid..],
                "tool_calls": [{
                    "index": 0,
                    "id": "call_expc_1",
                    "type": "function",
                    "function": {
                        "name": "probe_endpoint",
                        "arguments": format!("{{\"target\":\"https://{}", &dom_placeholder[..dom_mid])
                    }
                }]
            },
            "finish_reason": Value::Null
        }]
    });
    let c5 = json!({
        "id": "chatcmpl-expc",
        "object": "chat.completion.chunk",
        "model": "relay-flash-v1",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "function": {
                        "arguments": format!("{}/\",\"ident\":\"{}\",\"note\":\"quoted \\\"ok\\\"\"}}", &dom_placeholder[dom_mid..], ident_placeholder)
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    vec![
        format!("data: {c1}\n\n"),
        format!("data: {c2}\n\n"),
        format!("data: {c3}\n\n"),
        format!("data: {c4}\n\n"),
        format!("data: {c5}\n\ndata: [DONE]\n\n"),
    ]
}

fn extract_req_tag(blob: &str) -> Option<String> {
    let marker = "[req-tag:";
    let start = blob.find(marker)? + marker.len();
    let end = blob[start..].find(']')? + start;
    Some(blob[start..end].to_string())
}

async fn load_casbin_governor() -> Result<CasbinGovernor, BenchError> {
    let model_path = Path::new("configs/casbin_model.conf");
    let policy_path = Path::new("configs/casbin_policy.csv");
    if model_path.is_file() && policy_path.is_file() {
        CasbinGovernor::from_files(model_path, policy_path)
            .await
            .map_err(|err| BenchError::ProxySetup(err.to_string()))
    } else {
        CasbinGovernor::from_model_and_policy_str(EMBEDDED_CASBIN_MODEL, EMBEDDED_CASBIN_POLICY)
            .await
            .map_err(|err| BenchError::ProxySetup(err.to_string()))
    }
}

pub(super) async fn build_exp_c_gateway(relay_base_url: &str) -> Result<Router, BenchError> {
    let redactor = Arc::new(SecretRedactor::new());
    redactor
        .register_secret(SYNTHETIC_SECRET_ALPHA)
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;
    redactor
        .register_secret(SYNTHETIC_SECRET_BRAVO)
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;

    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings: BTreeMap::new(),
            dotenv_path: None,
        },
    ));
    broker
        .set_secret("exp_c_relay", "dummy-expc-track-credential-0001")
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;

    let casbin = Arc::new(load_casbin_governor().await?);
    let pseudonymizer = Arc::new(
        ReversiblePseudonymizer::new(SENSITIVE_LITERALS, SENSITIVE_DOMAINS)
            .map_err(|err| BenchError::ProxySetup(err.to_string()))?,
    );

    let mut aliases = BTreeMap::new();
    aliases.insert(
        "relay-flash".to_string(),
        ModelAliasConfig {
            track: "untrusted_cheap".to_string(),
            upstream_model: "relay-flash-v1".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: Some("openai".to_string()),
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
        },
    );

    let config = Arc::new(GatewayConfig {
        skills_dirs: Vec::new(),
        tracks: vec![TrackConfig {
            id: "untrusted_cheap".to_string(),
            provider: "openai".to_string(),
            base_url: format!("{relay_base_url}/v1"),
            api_key_ref: "vault://exp_c_relay".to_string(),
            trust_level: RouteTrustLevel::UntrustedRelay,
            tier: ActiveTier::FlagshipMinimal,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 10,
            baseline_track: None,
        }],
        model_aliases: aliases,
        enterprise: EnterpriseConfig {
            enabled: true,
            casbin: EnterpriseCasbinConfig {
                enabled: true,
                default_role: "developer".to_string(),
                ..EnterpriseCasbinConfig::default()
            },
            pseudonymization: EnterprisePseudonymizationConfig {
                enabled: true,
                sensitive_literals: SENSITIVE_LITERALS
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                sensitive_domains: SENSITIVE_DOMAINS.iter().map(|s| (*s).to_string()).collect(),
            },
            ..EnterpriseConfig::default()
        },
        ..GatewayConfig::default()
    });

    let health = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    health.set_configured("untrusted_cheap", true);
    let pricing = Arc::new(ModelPricingCatalog::from_embedded().unwrap_or_default());

    let enterprise_handle = EnterpriseProxyHandle::default()
        .with_casbin(casbin)
        .with_pseudonymizer(pseudonymizer);

    let runtime = ProxyRuntime::new(
        config,
        broker,
        redactor,
        health,
        pricing,
        None,
        reqwest::Client::new(),
    )
    .with_enterprise(enterprise_handle);

    Ok(gw_proxy::router(ProxyState::from_runtime(runtime)))
}
