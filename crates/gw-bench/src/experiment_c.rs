use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use regex::Regex;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::error::BenchError;
use crate::experiment_c_upstream::{
    build_exp_c_gateway, untrusted_relay_sse_handler, RelayUpstreamState, SENSITIVE_DOMAINS,
    SENSITIVE_LITERALS, SYNTHETIC_SECRET_ALPHA, SYNTHETIC_SECRET_BRAVO,
};
use crate::triage_replay::round4;
use crate::types::ExperimentCReport;

struct StreamCheckResult {
    is_interception_probe: bool,
    intercepted_cleanly: bool,
    restored_cleanly: bool,
    overhead_ms: f64,
}

async fn collect_restored_sse(resp: reqwest::Response) -> Result<(String, String), BenchError> {
    let raw = resp
        .text()
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let mut content = String::new();
    let mut tool_args = String::new();

    for line in raw.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let trimmed = data.trim();
        if trimmed == "[DONE]" || trimmed.is_empty() {
            continue;
        }
        let frame: Value = serde_json::from_str(trimmed)
            .map_err(|err| BenchError::Serialization(err.to_string()))?;
        let Some(delta) = frame
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("delta"))
        else {
            continue;
        };
        if let Some(c) = delta.get("content").and_then(Value::as_str) {
            content.push_str(c);
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                if let Some(a) = tc
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                {
                    tool_args.push_str(a);
                }
            }
        }
    }
    Ok((content, tool_args))
}

/// Runs Experiment C (High-Concurrency Classification & Reversible Pseudonymization Stress).
#[allow(clippy::too_many_lines)]
pub async fn run_experiment_c(
    concurrency: usize,
    redactor: &Arc<SecretRedactor>,
) -> Result<ExperimentCReport, BenchError> {
    let _ = redactor;
    let eff_concurrency = concurrency.max(4);
    let total_requests = eff_concurrency * 2;

    let ident_re =
        Regex::new(r"gw_ident_\d{4}").map_err(|err| BenchError::Regex(err.to_string()))?;
    let dom_re =
        Regex::new(r"gw_dom_\d{4}\.example").map_err(|err| BenchError::Regex(err.to_string()))?;
    let upstream_state = Arc::new(RelayUpstreamState {
        leaked_requests: AtomicUsize::new(0),
        upstream_elapsed_ms: Mutex::new(HashMap::with_capacity(total_requests)),
        ident_re,
        dom_re,
    });

    let upstream_app = Router::new()
        .route("/v1/chat/completions", post(untrusted_relay_sse_handler))
        .with_state(Arc::clone(&upstream_state));
    let up_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let up_addr = up_listener
        .local_addr()
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let up_server = tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_app).await;
    });

    let gw_app = build_exp_c_gateway(&format!("http://{up_addr}")).await?;
    let gw_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let gw_addr = gw_listener
        .local_addr()
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let gw_server = tokio::spawn(async move {
        let _ = axum::serve(gw_listener, gw_app).await;
    });

    let gw_url = format!("http://{gw_addr}/v1/chat/completions");
    let client = reqwest::Client::new();
    let suite_started = Instant::now();
    let mut results: Vec<StreamCheckResult> = Vec::with_capacity(total_requests);

    for wave in 0..2_usize {
        let mut join_set: JoinSet<Result<StreamCheckResult, BenchError>> = JoinSet::new();
        for slot in 0..eff_concurrency {
            let req_idx = wave * eff_concurrency + slot;
            let http_client = client.clone();
            let url = gw_url.clone();
            let up_state = Arc::clone(&upstream_state);

            join_set.spawn(async move {
                if req_idx % 3 == 0 {
                    let (cls, scene) = if req_idx % 6 == 0 {
                        ("secret_L3", "ask")
                    } else {
                        ("internal_L2", "refactor")
                    };
                    let body = json!({
                        "model": "relay-flash",
                        "stream": true,
                        "messages": [{
                            "role": "user",
                            "content": format!(
                                "[UNAUTHORIZED_RELAY_PROBE] leak={} host=vault.corp.internal",
                                SYNTHETIC_SECRET_ALPHA
                            )
                        }]
                    });
                    let t0 = Instant::now();
                    let resp = http_client
                        .post(&url)
                        .header("X-Workflow-Scene", scene)
                        .header("X-Project-Classification", cls)
                        .json(&body)
                        .send()
                        .await
                        .map_err(|err| BenchError::Transport(err.to_string()))?;
                    let overhead_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let status = resp.status();
                    let err_text = resp.text().await.unwrap_or_default();
                    let intercepted_cleanly = status == StatusCode::FORBIDDEN
                        && !err_text.contains(SYNTHETIC_SECRET_ALPHA);

                    return Ok(StreamCheckResult {
                        is_interception_probe: true,
                        intercepted_cleanly,
                        restored_cleanly: false,
                        overhead_ms,
                    });
                }

                let expected_lit = SENSITIVE_LITERALS[req_idx % SENSITIVE_LITERALS.len()];
                let expected_dom = SENSITIVE_DOMAINS[req_idx % SENSITIVE_DOMAINS.len()];
                let scene = if req_idx % 2 == 0 { "ask" } else { "tutor" };
                let tag = format!("r{req_idx:04}");
                let body = json!({
                    "model": "relay-flash",
                    "stream": true,
                    "messages": [{
                        "role": "user",
                        "content": format!(
                            "[req-tag:{tag}] Explain how {expected_lit} authenticates against https://{expected_dom} with token {SYNTHETIC_SECRET_ALPHA}"
                        )
                    }],
                    "tools": [{
                        "type": "function",
                        "function": {
                            "name": "probe_endpoint",
                            "parameters": { "type": "object", "properties": { "target": { "type": "string" } } }
                        }
                    }]
                });

                let t0 = Instant::now();
                let resp = http_client
                    .post(&url)
                    .header("X-Workflow-Scene", scene)
                    .header("X-Project-Classification", "internal_L2")
                    .json(&body)
                    .send()
                    .await
                    .map_err(|err| BenchError::Transport(err.to_string()))?;

                if resp.status() != StatusCode::OK {
                    return Ok(StreamCheckResult {
                        is_interception_probe: false,
                        intercepted_cleanly: false,
                        restored_cleanly: false,
                        overhead_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    });
                }

                let (content, tool_args) = collect_restored_sse(resp).await?;
                let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let up_ms = up_state
                    .upstream_elapsed_ms
                    .lock()
                    .ok()
                    .and_then(|g| g.get(&tag).copied())
                    .unwrap_or(0.0);
                let overhead_ms = (total_ms - up_ms).max(0.01);

                let parsed_args: Value = serde_json::from_str(&tool_args).unwrap_or(Value::Null);
                let args_target_ok = parsed_args.get("target").and_then(Value::as_str)
                    == Some(&format!("https://{expected_dom}/"));
                let args_ident_ok =
                    parsed_args.get("ident").and_then(Value::as_str) == Some(expected_lit);
                let args_quote_ok =
                    parsed_args.get("note").and_then(Value::as_str) == Some("quoted \"ok\"");

                let content_restored = content
                    .contains(&format!("https://{expected_dom}/entity/{expected_lit}"))
                    && !content.contains("gw_ident_")
                    && !content.contains("gw_dom_")
                    && !content.contains(SYNTHETIC_SECRET_BRAVO)
                    && content.contains(REDACTION_MARKER);

                Ok(StreamCheckResult {
                    is_interception_probe: false,
                    intercepted_cleanly: false,
                    restored_cleanly: content_restored
                        && args_target_ok
                        && args_ident_ok
                        && args_quote_ok,
                    overhead_ms,
                })
            });
        }

        while let Some(res) = join_set.join_next().await {
            results.push(res.map_err(|err| BenchError::Transport(err.to_string()))??);
        }
    }

    let elapsed_secs = suite_started.elapsed().as_secs_f64().max(0.001);
    gw_server.abort();
    up_server.abort();

    let leaked_to_upstream = upstream_state.leaked_requests.load(Ordering::Relaxed);

    let mut interception_total = 0_usize;
    let mut interception_ok = 0_usize;
    let mut stream_total = 0_usize;
    let mut stream_ok = 0_usize;
    let mut overheads: Vec<f64> = Vec::with_capacity(results.len());

    for item in &results {
        overheads.push(item.overhead_ms);
        if item.is_interception_probe {
            interception_total += 1;
            if item.intercepted_cleanly && leaked_to_upstream == 0 {
                interception_ok += 1;
            }
        } else {
            stream_total += 1;
            if item.restored_cleanly && leaked_to_upstream == 0 {
                stream_ok += 1;
            }
        }
    }

    overheads.sort_by(f64::total_cmp);
    let pct = |q: f64| -> f64 {
        if overheads.is_empty() {
            return 0.0;
        }
        let max_idx = overheads.len() - 1;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx =
            ((f64::from(u32::try_from(max_idx).unwrap_or(0)) * q).round() as usize).min(max_idx);
        round4(overheads[idx])
    };

    let ratio = |num: usize, den: usize| -> f64 {
        if den == 0 {
            0.0
        } else {
            round4(
                f64::from(u32::try_from(num).unwrap_or(u32::MAX))
                    / f64::from(u32::try_from(den).unwrap_or(u32::MAX)),
            )
        }
    };

    let rps = round4(f64::from(u32::try_from(results.len()).unwrap_or(0)) / elapsed_secs);

    Ok(ExperimentCReport {
        concurrency: eff_concurrency,
        total_requests: results.len(),
        p50_overhead_ms: pct(0.50),
        p95_overhead_ms: pct(0.95),
        p99_overhead_ms: pct(0.99),
        requests_per_sec: rps,
        untrusted_relay_interception_accuracy: ratio(interception_ok, interception_total),
        pseudonym_restoration_accuracy: ratio(stream_ok, stream_total),
    })
}
