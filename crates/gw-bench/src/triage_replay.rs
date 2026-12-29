use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use gw_core::{
    ActiveTier, GatewayConfig, ModelPricingCatalog, RouteTrustLevel, StreamOptionsMode,
    TrackConfig, TrackHealthRegistry,
};
use gw_proxy::{ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tower::ServiceExt;

use crate::error::BenchError;
use crate::triage_classifier::TriageClassifier;
use crate::triage_dataset::{load_l2_baseline_ratio, load_triage_dataset};
use crate::types::{
    BenchConfig, GuardSignal, RecommendedTier, TriageRecordOutput, TriageReplayReport,
};

const MAX_CONSOLE_SAMPLES: usize = 12;
const REPLAY_BATCH_CONCURRENCY: usize = 16;

#[derive(Default)]
struct UpstreamPrefixCacheState {
    warm_prefixes: Mutex<HashSet<String>>,
}

async fn replay_upstream_completions(
    State(cache_state): State<Arc<UpstreamPrefixCacheState>>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("bench-model");
    let sys_prefix = payload
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|msgs| msgs.first())
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        .and_then(|m| m.get("content").and_then(Value::as_str))
        .unwrap_or("");
    let tools_sig = payload
        .get("tools")
        .map_or_else(String::new, Value::to_string);
    let prefix_key = format!("{model}::{sys_prefix}::{tools_sig}");

    let cache_hit = if sys_prefix.is_empty() {
        false
    } else if let Ok(mut guard) = cache_state.warm_prefixes.lock() {
        !guard.insert(prefix_key)
    } else {
        false
    };

    let cached_tokens = if cache_hit { 192_u64 } else { 0_u64 };
    Json(json!({
        "id": "chatcmpl-triage-replay",
        "object": "chat.completion",
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": "ack" },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 256,
            "completion_tokens": 12,
            "total_tokens": 268,
            "prompt_tokens_details": { "cached_tokens": cached_tokens }
        }
    }))
}

fn build_triage_gateway_router(
    upstream_base_url: &str,
    redactor: &Arc<SecretRedactor>,
) -> Result<Router, BenchError> {
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings: BTreeMap::new(),
            dotenv_path: None,
        },
    ));
    broker
        .set_secret("bench_track_key", "dummy-triage-track-token-0001")
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;

    let v1_url = format!("{upstream_base_url}/v1");
    let mk_track = |id: &str, trust: RouteTrustLevel, tier: ActiveTier, prio: u32| TrackConfig {
        id: id.to_string(),
        provider: "openai".to_string(),
        base_url: v1_url.clone(),
        api_key_ref: "vault://bench_track_key".to_string(),
        trust_level: trust,
        tier,
        stream_options_mode: StreamOptionsMode::Never,
        priority: prio,
        baseline_track: None,
    };

    let config = Arc::new(GatewayConfig {
        skills_dirs: Vec::new(),
        tracks: vec![
            mk_track(
                "untrusted_flash",
                RouteTrustLevel::UntrustedRelay,
                ActiveTier::FlashGuided,
                5,
            ),
            mk_track(
                "verified_flash",
                RouteTrustLevel::Verified3rd,
                ActiveTier::FlashGuided,
                10,
            ),
            mk_track(
                "intranet_flash",
                RouteTrustLevel::IntranetPrivate,
                ActiveTier::FlashGuided,
                15,
            ),
            mk_track(
                "verified_flagship",
                RouteTrustLevel::Verified3rd,
                ActiveTier::FlagshipMinimal,
                20,
            ),
            mk_track(
                "intranet_flagship",
                RouteTrustLevel::IntranetPrivate,
                ActiveTier::FlagshipMinimal,
                25,
            ),
        ],
        ..GatewayConfig::default()
    });

    let health = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    for track in &config.tracks {
        health.set_configured(&track.id, true);
    }
    let pricing = Arc::new(ModelPricingCatalog::from_embedded().unwrap_or_default());
    let runtime = ProxyRuntime::new(
        config,
        broker,
        Arc::clone(redactor),
        health,
        pricing,
        None,
        reqwest::Client::new(),
    );
    Ok(gw_proxy::router(ProxyState::from_runtime(runtime)))
}

const FLAG_STRUCTURED_OK: u8 = 1 << 0;
const FLAG_TIMED_OUT: u8 = 1 << 1;
const FLAG_SCENE_AGREED: u8 = 1 << 2;
const FLAG_TIER_AGREED: u8 = 1 << 3;
const FLAG_FOLDABLE: u8 = 1 << 4;
const FLAG_FLASH_OFFLOAD: u8 = 1 << 5;
const FLAG_PREFIX_CACHED: u8 = 1 << 6;

struct EvaluatedItem {
    idx: usize,
    flags: u8,
    output: TriageRecordOutput,
}

impl EvaluatedItem {
    const fn has(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }
}

/// Executes the L3 `triage_replay` suite through [`TriageClassifier`] and the real in-process `gw-proxy` router.
#[allow(clippy::too_many_lines)]
pub async fn run_triage_replay(
    config: &BenchConfig,
    redactor: &Arc<SecretRedactor>,
) -> Result<TriageReplayReport, BenchError> {
    let (dataset_source, dataset) = load_triage_dataset(config.dataset_path.as_deref())?;
    let (l2_baseline_present, l2_ratio) =
        load_l2_baseline_ratio(config.l2_baseline_path.as_deref());
    let classifier = TriageClassifier::new()?;

    let cache_state = Arc::new(UpstreamPrefixCacheState::default());
    let upstream_app = Router::new()
        .route("/v1/chat/completions", post(replay_upstream_completions))
        .with_state(Arc::clone(&cache_state));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let addr = listener
        .local_addr()
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_app).await;
    });

    let gateway_app = build_triage_gateway_router(&format!("http://{addr}"), redactor)?;
    let total_samples = dataset.len();
    let mut evaluated: Vec<EvaluatedItem> = Vec::with_capacity(total_samples);

    let mut iter = dataset.into_iter().enumerate();
    loop {
        let mut join_set: JoinSet<Result<EvaluatedItem, BenchError>> = JoinSet::new();
        for _ in 0..REPLAY_BATCH_CONCURRENCY {
            let Some((idx, (observable, gt))) = iter.next() else {
                break;
            };
            let clf = classifier.clone();
            let app = gateway_app.clone();
            let timeout_ms = config.triage_timeout_ms;
            let sim_delay_ms = config.simulated_triage_delay_ms;
            let red = Arc::clone(redactor);

            join_set.spawn(async move {
                let mut inference =
                    clf.classify_with_timeout(&observable, timeout_ms, sim_delay_ms);
                let inbound_model = match inference.requested_active_tier {
                    ActiveTier::FlashGuided => "untrusted_flash/deepseek-v3-flash",
                    ActiveTier::FlagshipMinimal => "verified_flagship/claude-sonnet-4-5",
                };
                let body = json!({
                    "model": inbound_model,
                    "stream": false,
                    "messages": [{
                        "role": "user",
                        "content": format!("triage probe {}", observable.id)
                    }],
                    "tools": [{
                        "type": "function",
                        "function": {
                            "name": "bash",
                            "description": "Execute shell command",
                            "parameters": { "type": "object", "properties": { "command": { "type": "string" } } }
                        }
                    }]
                });

                let req = Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("content-type", "application/json")
                    .header(
                        "X-Workflow-Scene",
                        inference.record.workflow_scene.as_header_value(),
                    )
                    .header(
                        "X-Project-Classification",
                        inference.record.classification.as_header_value(),
                    )
                    .body(axum::body::Body::from(body.to_string()))
                    .map_err(|err| BenchError::Transport(err.to_string()))?;

                let resp = match app.oneshot(req).await {
                    Ok(r) => r,
                    Err(never) => match never {},
                };

                let status_ok = resp.status() == StatusCode::OK;
                let policy_valid = resp
                    .headers()
                    .get("x-harness-policy")
                    .and_then(|v| v.to_str().ok())
                    == Some(inference.record.harness_lock.as_header_value());
                let parsed_tier = match resp
                    .headers()
                    .get("x-active-tier")
                    .and_then(|v| v.to_str().ok())
                {
                    Some("flagship_minimal") => Some(ActiveTier::FlagshipMinimal),
                    Some("flash_guided") => Some(ActiveTier::FlashGuided),
                    _ => None,
                };
                let parsed_trust = match resp
                    .headers()
                    .get("x-route-trust-level")
                    .and_then(|v| v.to_str().ok())
                {
                    Some("untrusted_relay") => Some(RouteTrustLevel::UntrustedRelay),
                    Some("verified_3rd") => Some(RouteTrustLevel::Verified3rd),
                    Some("intranet_private") => Some(RouteTrustLevel::IntranetPrivate),
                    _ => None,
                };

                let resp_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                    .await
                    .map_err(|err| BenchError::Transport(err.to_string()))?;
                let resp_json: Value = serde_json::from_slice(&resp_bytes).unwrap_or(Value::Null);
                let cached_tokens = resp_json
                    .get("usage")
                    .and_then(|u| u.get("prompt_tokens_details"))
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);

                let mut structured_ok = false;
                if let (true, Some(active_tier), Some(route_trust)) =
                    (status_ok, parsed_tier, parsed_trust)
                {
                    if route_trust.allows(inference.record.classification) && policy_valid {
                        inference.record.recommended_tier = RecommendedTier::project_from_route(
                            inference.record.classification,
                            active_tier,
                            route_trust,
                        );
                        structured_ok = true;
                    }
                }

                let scene_agreed = inference.record.workflow_scene == gt.effective_scene();
                let tier_agreed = inference.record.recommended_tier == gt.effective_tier();
                let foldable = inference
                    .record
                    .guard_signals
                    .contains(&GuardSignal::FoldableLog);
                let flash_offload =
                    inference.record.recommended_tier == RecommendedTier::FlashGuided;
                inference.record.scrub(&red);

                let mut flags = 0_u8;
                if structured_ok {
                    flags |= FLAG_STRUCTURED_OK;
                }
                if inference.timed_out_fail_open {
                    flags |= FLAG_TIMED_OUT;
                }
                if scene_agreed {
                    flags |= FLAG_SCENE_AGREED;
                }
                if tier_agreed {
                    flags |= FLAG_TIER_AGREED;
                }
                if foldable {
                    flags |= FLAG_FOLDABLE;
                }
                if flash_offload {
                    flags |= FLAG_FLASH_OFFLOAD;
                }
                if cached_tokens > 0 {
                    flags |= FLAG_PREFIX_CACHED;
                }

                Ok(EvaluatedItem {
                    idx,
                    flags,
                    output: inference.record,
                })
            });
        }

        if join_set.is_empty() {
            break;
        }
        while let Some(res) = join_set.join_next().await {
            evaluated.push(res.map_err(|err| BenchError::Transport(err.to_string()))??);
        }
    }

    server_task.abort();
    evaluated.sort_by_key(|item| item.idx);

    let denom = f64::from(u32::try_from(total_samples).unwrap_or(u32::MAX)).max(1.0);
    let count_ratio = |n: usize| round4(f64::from(u32::try_from(n).unwrap_or(u32::MAX)) / denom);

    let structured_ok_count = evaluated
        .iter()
        .filter(|e| e.has(FLAG_STRUCTURED_OK))
        .count();
    let fail_open_count =
        u64::try_from(evaluated.iter().filter(|e| e.has(FLAG_TIMED_OUT)).count()).unwrap_or(0);
    let scene_ok_count = evaluated
        .iter()
        .filter(|e| e.has(FLAG_SCENE_AGREED))
        .count();
    let tier_ok_count = evaluated.iter().filter(|e| e.has(FLAG_TIER_AGREED)).count();
    let foldable_count = evaluated.iter().filter(|e| e.has(FLAG_FOLDABLE)).count();
    let flash_count = evaluated
        .iter()
        .filter(|e| e.has(FLAG_FLASH_OFFLOAD))
        .count();
    let cached_count = evaluated
        .iter()
        .filter(|e| e.has(FLAG_PREFIX_CACHED))
        .count();

    let prefix_cache_hit_rate = count_ratio(cached_count);
    let prefix_cache_hit_rate_delta_vs_l2 = round4(prefix_cache_hit_rate - l2_ratio);

    let samples: Vec<TriageRecordOutput> = evaluated
        .into_iter()
        .take(MAX_CONSOLE_SAMPLES)
        .map(|e| e.output)
        .collect();

    Ok(TriageReplayReport {
        dataset_source: redactor.redact(&dataset_source),
        total_samples,
        structured_success_rate: count_ratio(structured_ok_count),
        fail_open_count,
        scene_agreement_rate: count_ratio(scene_ok_count),
        tier_agreement_rate: count_ratio(tier_ok_count),
        foldable_log_ratio: count_ratio(foldable_count),
        flash_offload_ratio: count_ratio(flash_count),
        prefix_cache_hit_rate,
        l2_baseline_present,
        prefix_cache_hit_rate_delta_vs_l2,
        samples,
    })
}

pub(crate) fn round4(val: f64) -> f64 {
    (val * 10_000.0).round() / 10_000.0
}
