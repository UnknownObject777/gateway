use std::sync::Arc;

use axum::routing::post;
use axum::Router;
use gw_core::{ActiveTier, RouteTrustLevel};
use gw_vault::SecretRedactor;
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tower::ServiceExt;

use crate::bench_helpers::{round4, round_ratio};
use crate::error::BenchError;
use crate::triage_classifier::{TriageClassifier, TriageInference};
use crate::triage_dataset::{load_l2_baseline_ratio, load_triage_dataset};
use crate::triage_replay_upstream::{
    build_triage_gateway_router, replay_upstream_completions, UpstreamPrefixCacheState,
};
use crate::types::{
    BenchConfig, GroundTruthTriageLabels, GuardSignal, ObservableTriageInput, RecommendedTier,
    TriageRecordOutput, TriageReplayReport,
};

const MAX_CONSOLE_SAMPLES: usize = 12;
const REPLAY_BATCH_CONCURRENCY: usize = 16;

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

fn build_triage_probe_request(
    observable: &ObservableTriageInput,
    inference: &TriageInference,
) -> Result<Request<axum::body::Body>, BenchError> {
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

    Request::builder()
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
        .map_err(|err| BenchError::Transport(err.to_string()))
}

async fn evaluate_triage_sample(
    idx: usize,
    sample: (ObservableTriageInput, GroundTruthTriageLabels),
    clf: TriageClassifier,
    app: Router,
    (timeout_ms, sim_delay_ms): (u64, u64),
    red: Arc<SecretRedactor>,
) -> Result<EvaluatedItem, BenchError> {
    let (observable, gt) = sample;
    let mut inference = clf.classify_with_timeout(&observable, timeout_ms, sim_delay_ms);
    let req = build_triage_probe_request(&observable, &inference)?;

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
    if let (true, Some(active_tier), Some(route_trust)) = (status_ok, parsed_tier, parsed_trust) {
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
    let flash_offload = inference.record.recommended_tier == RecommendedTier::FlashGuided;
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
}

/// Executes the L3 `triage_replay` suite through [`TriageClassifier`] and the real in-process `gw-proxy` router.
pub(crate) async fn run_triage_replay(
    config: &BenchConfig,
    redactor: &Arc<SecretRedactor>,
) -> Result<TriageReplayReport, BenchError> {
    let dataset_path = config.dataset_path.clone();
    let l2_path = config.l2_baseline_path.clone();
    let ((dataset_source, dataset), (l2_baseline_present, l2_ratio)) =
        tokio::task::spawn_blocking(move || {
            let ds = load_triage_dataset(dataset_path.as_deref())?;
            let l2 = load_l2_baseline_ratio(l2_path.as_deref());
            Ok::<_, BenchError>((ds, l2))
        })
        .await
        .map_err(|err| BenchError::Transport(format!("dataset loader join error: {err}")))??;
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

    let gateway_app = build_triage_gateway_router(&format!("http://{addr}"))?;
    let total_samples = dataset.len();
    let mut evaluated: Vec<EvaluatedItem> = Vec::with_capacity(total_samples);

    let mut iter = dataset.into_iter().enumerate();
    loop {
        let mut join_set: JoinSet<Result<EvaluatedItem, BenchError>> = JoinSet::new();
        for _ in 0..REPLAY_BATCH_CONCURRENCY {
            let Some((idx, sample)) = iter.next() else {
                break;
            };
            let clf = classifier.clone();
            let app = gateway_app.clone();
            let timing = (config.triage_timeout_ms, config.simulated_triage_delay_ms);
            let red = Arc::clone(redactor);
            join_set.spawn(evaluate_triage_sample(idx, sample, clf, app, timing, red));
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

    let count_ratio = |n: usize| round_ratio(n, total_samples.max(1));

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
