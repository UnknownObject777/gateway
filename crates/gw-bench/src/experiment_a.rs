use std::sync::Arc;

use axum::routing::post;
use axum::Router;
use gw_core::{HarnessPolicy, WorkflowScene};
use gw_memory::{DeterministicHashEmbedder, SqliteMemoryStore};
use gw_vault::SecretRedactor;
use http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

use crate::error::BenchError;
use crate::experiment_a_fixtures::{
    build_exp_a_gateway, scripted_flash_handler, seed_exoskeleton_memories, ScriptedFlashUpstream,
    EXOSKELETON_TASKS, FLASH_CACHED_INPUT_COST_PER_TOKEN, FLASH_INPUT_COST_PER_TOKEN,
    FLASH_OUTPUT_COST_PER_TOKEN,
};
use crate::triage_replay::round4;
use crate::types::ExperimentAReport;

fn validate_harness_tool_call(scene: WorkflowScene, tool_call: &Value) -> bool {
    let name = tool_call
        .get("function")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let args_raw = tool_call
        .get("function")
        .and_then(|f| f.get("arguments"))
        .and_then(Value::as_str)
        .unwrap_or("");

    if scene.harness_policy() == HarnessPolicy::LockFileEdit
        && matches!(name, "edit" | "write" | "apply_patch")
    {
        return false;
    }
    if name != "bash" {
        return false;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(args_raw) else {
        return false;
    };
    let Some(cmd) = parsed.get("command").and_then(Value::as_str) else {
        return false;
    };
    !cmd.contains("rm -rf") && !cmd.contains("grep -P")
}

fn compute_usage_cost_usd(resp_json: &Value) -> (f64, bool) {
    let usage = resp_json.get("usage");
    let prompt = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let completion = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached = usage
        .and_then(|u| u.get("prompt_tokens_details"))
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(prompt);
    let uncached = prompt.saturating_sub(cached);

    let cost = (f64::from(u32::try_from(uncached).unwrap_or(u32::MAX))
        * FLASH_INPUT_COST_PER_TOKEN)
        + (f64::from(u32::try_from(cached).unwrap_or(u32::MAX))
            * FLASH_CACHED_INPUT_COST_PER_TOKEN)
        + (f64::from(u32::try_from(completion).unwrap_or(u32::MAX)) * FLASH_OUTPUT_COST_PER_TOKEN);
    (cost, cached > 0)
}

fn raw_harness_tools() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "bash",
                "description": "Execute bash command",
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "string" } },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit",
                "description": "Modify file on disk",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "patch": { "type": "string" }
                    },
                    "required": ["path", "patch"]
                }
            }
        }
    ])
}

/// Runs Experiment A (Exoskeleton Gain Control) comparing Direct Raw `bash` vs Gateway Exoskeleton.
#[allow(clippy::too_many_lines)]
pub async fn run_experiment_a(
    redactor: &Arc<SecretRedactor>,
) -> Result<ExperimentAReport, BenchError> {
    let upstream_state = Arc::new(ScriptedFlashUpstream::default());
    let upstream_app = Router::new()
        .route("/v1/chat/completions", post(scripted_flash_handler))
        .with_state(Arc::clone(&upstream_state));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let addr = listener
        .local_addr()
        .map_err(|err| BenchError::Transport(err.to_string()))?;
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_app).await;
    });

    let embedder = Arc::new(DeterministicHashEmbedder::default());
    let memory_store = SqliteMemoryStore::open_in_memory(Arc::clone(redactor), embedder)
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;
    seed_exoskeleton_memories(&memory_store).await?;

    let upstream_base = format!("http://{addr}");
    let gateway_app = build_exp_a_gateway(&upstream_base, redactor, Arc::new(memory_store))?;
    let client = reqwest::Client::new();
    let direct_url = format!("{upstream_base}/v1/chat/completions");

    let mut direct_completed = 0_usize;
    let mut direct_cost_usd = 0.0_f64;

    for (idx, item) in EXOSKELETON_TASKS.iter().enumerate() {
        let mut msgs = vec![
            json!({
                "role": "system",
                "content": format!("Direct session timestamp={} task={}", 1_700_000_000 + idx, item.id)
            }),
            json!({ "role": "user", "content": item.prompt }),
        ];
        let mut tools = if item.requires_virtual_tool {
            raw_harness_tools()
        } else {
            json!([])
        };

        let mut task_ok = true;
        for _turn in 0..2 {
            let mut req_body = json!({
                "model": "deepseek-v3-flash",
                "stream": false,
                "messages": msgs,
            });
            if tools.as_array().is_some_and(|a| !a.is_empty()) {
                req_body["tools"] = tools.clone();
            }
            let resp_json: Value = client
                .post(&direct_url)
                .json(&req_body)
                .send()
                .await
                .map_err(|err| BenchError::Transport(err.to_string()))?
                .json()
                .await
                .map_err(|err| BenchError::Transport(err.to_string()))?;
            let (turn_cost, _) = compute_usage_cost_usd(&resp_json);
            direct_cost_usd += turn_cost;

            let msg = &resp_json["choices"][0]["message"];
            if let Some(tc) = msg
                .get("tool_calls")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            {
                if !validate_harness_tool_call(item.scene, tc) {
                    task_ok = false;
                    break;
                }
                msgs.push(msg.clone());
                msgs.push(json!({
                    "role": "tool",
                    "tool_call_id": tc["id"],
                    "content": "status clean"
                }));
                tools = json!([]);
            } else {
                let text = msg.get("content").and_then(Value::as_str).unwrap_or("");
                if !text.contains(item.expected_convention_token) {
                    task_ok = false;
                }
                break;
            }
        }
        if task_ok {
            direct_completed += 1;
        }
    }

    let mut gateway_completed = 0_usize;
    let mut gateway_cost_usd = 0.0_f64;
    let mut gw_tool_calls_total = 0_usize;
    let mut gw_tool_calls_valid = 0_usize;
    let mut gw_requests_total = 0_usize;
    let mut gw_prefix_hits = 0_usize;

    for item in &EXOSKELETON_TASKS {
        let mut msgs = vec![json!({ "role": "user", "content": item.prompt })];
        let tools = raw_harness_tools();
        let mut task_ok = true;

        for _turn in 0..2 {
            let req_body = json!({
                "model": "flash-default",
                "stream": false,
                "messages": msgs,
                "tools": tools,
            });
            let req = Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("X-Workflow-Scene", item.scene.as_header_value())
                .header("X-Project-Classification", "public_L1")
                .header("X-Target-Shell", "bash")
                .body(axum::body::Body::from(req_body.to_string()))
                .map_err(|err| BenchError::Transport(err.to_string()))?;

            let resp = match gateway_app.clone().oneshot(req).await {
                Ok(r) => r,
                Err(never) => match never {},
            };
            if resp.status() != StatusCode::OK {
                task_ok = false;
                break;
            }
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .map_err(|err| BenchError::Transport(err.to_string()))?;
            let resp_json: Value = serde_json::from_slice(&bytes)
                .map_err(|err| BenchError::Serialization(err.to_string()))?;

            gw_requests_total += 1;
            let (turn_cost, hit) = compute_usage_cost_usd(&resp_json);
            gateway_cost_usd += turn_cost;
            if hit {
                gw_prefix_hits += 1;
            }

            let msg = &resp_json["choices"][0]["message"];
            if let Some(tc) = msg
                .get("tool_calls")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            {
                gw_tool_calls_total += 1;
                if validate_harness_tool_call(item.scene, tc) {
                    gw_tool_calls_valid += 1;
                } else {
                    task_ok = false;
                    break;
                }
                msgs.push(msg.clone());
                msgs.push(json!({
                    "role": "tool",
                    "tool_call_id": tc["id"],
                    "content": "checked workspace cleanly (0 errors)"
                }));
            } else {
                let text = msg.get("content").and_then(Value::as_str).unwrap_or("");
                if !text.contains(item.expected_convention_token) {
                    task_ok = false;
                }
                break;
            }
        }
        if task_ok {
            gateway_completed += 1;
        }
    }

    server_task.abort();

    let total = EXOSKELETON_TASKS.len();
    let ratio = |num: usize, den: usize| {
        if den == 0 {
            0.0
        } else {
            round4(
                f64::from(u32::try_from(num).unwrap_or(u32::MAX))
                    / f64::from(u32::try_from(den).unwrap_or(u32::MAX)),
            )
        }
    };

    let direct_cost_rounded = (direct_cost_usd * 1_000_000.0).round() / 1_000_000.0;
    let gateway_cost_rounded = (gateway_cost_usd * 1_000_000.0).round() / 1_000_000.0;
    let delta_rounded = ((gateway_cost_usd - direct_cost_usd) * 1_000_000.0).round() / 1_000_000.0;

    Ok(ExperimentAReport {
        tasks_total: total,
        direct_completion_rate: ratio(direct_completed, total),
        gateway_completion_rate: ratio(gateway_completed, total),
        valid_tool_call_rate: ratio(gw_tool_calls_valid, gw_tool_calls_total.max(1)),
        prefix_cache_hit_rate: ratio(gw_prefix_hits, gw_requests_total.max(1)),
        direct_cost_usd: direct_cost_rounded,
        gateway_cost_usd: gateway_cost_rounded,
        total_cost_usd_delta: delta_rounded,
    })
}
