use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::{Json, Router};
use gw_core::{
    ActiveTier, GatewayConfig, ModelPricingCatalog, RouteTrustLevel, StreamOptionsMode,
    TrackConfig, TrackHealthRegistry,
};
use gw_proxy::{ProxyRuntime, ProxyState};
use serde_json::{json, Value};

use crate::bench_helpers::isolated_bench_broker;
use crate::error::BenchError;

#[derive(Default)]
pub(crate) struct UpstreamPrefixCacheState {
    warm_prefixes: Mutex<HashSet<String>>,
}

pub(crate) async fn replay_upstream_completions(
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

pub(crate) fn build_triage_gateway_router(upstream_base_url: &str) -> Result<Router, BenchError> {
    let (bench_redactor, broker) =
        isolated_bench_broker(&[("bench_track_key", "dummy-triage-track-token-0001")], &[])?;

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
        bench_redactor,
        health,
        pricing,
        None,
        reqwest::Client::new(),
    );
    Ok(gw_proxy::router(ProxyState::from_runtime(runtime)))
}
