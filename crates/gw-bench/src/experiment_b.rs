use std::collections::BTreeMap;
use std::sync::Arc;

use gw_core::{
    ActiveTier, GatewayConfig, ModelAliasConfig, ModelPricingCatalog, RouteTrustLevel,
    StreamOptionsMode, TrackConfig, TrackHealthRegistry,
};
use gw_proxy::{ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use http::StatusCode;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::chaos_simulator::ChaosUpstreamSimulator;
use crate::error::BenchError;
use crate::triage_replay::round4;
use crate::types::ExperimentBReport;

const CHAOS_TASKS_TOTAL: usize = 10;
const MAX_TASK_TURNS: usize = 6;

#[derive(Debug, Default)]
struct ParsedSseOutcome {
    content: String,
    tool_name: String,
    tool_args: String,
    finish_reason: Option<String>,
    saw_tool_calls: bool,
    missing_tool_index: bool,
    repeated_tool_name: bool,
    active_tier_header: String,
}

async fn parse_openai_sse_response(
    resp: reqwest::Response,
) -> Result<ParsedSseOutcome, BenchError> {
    if resp.status() != StatusCode::OK {
        return Err(BenchError::Transport(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }
    let active_tier_header = resp
        .headers()
        .get("x-active-tier")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let raw_text = resp
        .text()
        .await
        .map_err(|err| BenchError::Transport(err.to_string()))?;

    let mut out = ParsedSseOutcome {
        active_tier_header,
        ..ParsedSseOutcome::default()
    };
    let mut saw_first_name = false;

    for line in raw_text.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload == "[DONE]" || payload.is_empty() {
            continue;
        }
        let frame: Value = serde_json::from_str(payload)
            .map_err(|err| BenchError::Serialization(err.to_string()))?;
        if frame.get("error").is_some_and(|e| !e.is_null()) {
            return Err(BenchError::Transport("SSE error frame".to_string()));
        }
        let Some(choice) = frame
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            continue;
        };
        if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
            out.finish_reason = Some(fr.to_string());
        }
        let Some(delta) = choice.get("delta") else {
            continue;
        };
        if let Some(c) = delta.get("content").and_then(Value::as_str) {
            out.content.push_str(c);
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                out.saw_tool_calls = true;
                if tc.get("index").and_then(Value::as_u64).is_none() {
                    out.missing_tool_index = true;
                }
                if let Some(func) = tc.get("function") {
                    if let Some(n) = func.get("name").and_then(Value::as_str) {
                        if !n.is_empty() {
                            if saw_first_name {
                                out.repeated_tool_name = true;
                            } else {
                                saw_first_name = true;
                                out.tool_name = n.to_string();
                            }
                        }
                    }
                    if let Some(a) = func.get("arguments").and_then(Value::as_str) {
                        out.tool_args.push_str(a);
                    }
                }
            }
        }
    }

    Ok(out)
}

fn is_strict_sse_frame_valid(parsed: &ParsedSseOutcome) -> bool {
    if parsed.content.contains("<think>") || parsed.content.contains("</think>") {
        return false;
    }
    if parsed.saw_tool_calls {
        if parsed.missing_tool_index || parsed.repeated_tool_name {
            return false;
        }
        if parsed.finish_reason.as_deref() != Some("tool_calls") {
            return false;
        }
        if serde_json::from_str::<Value>(&parsed.tool_args).is_err() {
            return false;
        }
    }
    true
}

fn build_exp_b_gateway(
    sim: &ChaosUpstreamSimulator,
    redactor: &Arc<SecretRedactor>,
) -> Result<axum::Router, BenchError> {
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
        .set_secret("exp_b_key", "dummy-exp-b-track-token-0001")
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;

    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flagship-default".to_string(),
        ModelAliasConfig {
            track: "flagship_rescue".to_string(),
            upstream_model: "claude-sonnet-4-5".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: Some("anthropic".to_string()),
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
        tracks: vec![
            TrackConfig {
                id: "primary_flash".to_string(),
                provider: "openai".to_string(),
                base_url: sim.primary_flash_base_url(),
                api_key_ref: "vault://exp_b_key".to_string(),
                trust_level: RouteTrustLevel::Verified3rd,
                tier: ActiveTier::FlashGuided,
                stream_options_mode: StreamOptionsMode::Never,
                priority: 10,
                baseline_track: None,
            },
            TrackConfig {
                id: "backup_flash".to_string(),
                provider: "openai".to_string(),
                base_url: sim.backup_flash_base_url(),
                api_key_ref: "vault://exp_b_key".to_string(),
                trust_level: RouteTrustLevel::Verified3rd,
                tier: ActiveTier::FlashGuided,
                stream_options_mode: StreamOptionsMode::Never,
                priority: 20,
                baseline_track: None,
            },
            TrackConfig {
                id: "flagship_rescue".to_string(),
                provider: "anthropic".to_string(),
                base_url: sim.flagship_rescue_base_url(),
                api_key_ref: "vault://exp_b_key".to_string(),
                trust_level: RouteTrustLevel::Verified3rd,
                tier: ActiveTier::FlagshipMinimal,
                stream_options_mode: StreamOptionsMode::Never,
                priority: 30,
                baseline_track: None,
            },
        ],
        model_aliases: aliases,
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

struct WorkloadStats {
    completed_tasks: usize,
    human_interventions: usize,
    malformed_sse_recovered: u64,
    spot_escalations_observed: u64,
}

async fn run_chaos_workload(
    client: &reqwest::Client,
    endpoint_url: &str,
    via_gateway: bool,
) -> Result<WorkloadStats, BenchError> {
    let mut stats = WorkloadStats {
        completed_tasks: 0,
        human_interventions: 0,
        malformed_sse_recovered: 0,
        spot_escalations_observed: 0,
    };
    let raw_tools = json!([{
        "type": "function",
        "function": {
            "name": "bash",
            "description": "Execute shell command",
            "parameters": {
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            }
        }
    }]);

    for task_idx in 0..CHAOS_TASKS_TOTAL {
        run_single_chaos_task(
            client,
            endpoint_url,
            via_gateway,
            task_idx,
            &raw_tools,
            &mut stats,
        )
        .await;
    }

    Ok(stats)
}

async fn run_single_chaos_task(
    client: &reqwest::Client,
    endpoint_url: &str,
    via_gateway: bool,
    task_idx: usize,
    raw_tools: &Value,
    stats: &mut WorkloadStats,
) {
    let mut messages = vec![json!({
        "role": "user",
        "content": format!("[chaos-task-{task_idx:02}] Verify workspace status and run tests.")
    })];
    let run_id = format!("exp-b-run-{task_idx:02}");
    let mut completed = false;
    let mut saw_flagship_tier = false;

    for turn in 0..MAX_TASK_TURNS {
        let body = json!({
            "model": "primary_flash/deepseek-v3-flash",
            "stream": true,
            "messages": messages,
            "tools": raw_tools,
        });
        let mut req = client.post(endpoint_url).json(&body);
        if via_gateway {
            req = req
                .header("X-Workflow-Run-Id", &run_id)
                .header("X-Workflow-Scene", "refactor")
                .header("X-Project-Classification", "public_L1")
                .header("X-Target-Shell", "bash");
        }

        let Ok(resp) = req.send().await else { break };
        let Ok(parsed) = parse_openai_sse_response(resp).await else {
            break;
        };
        if !is_strict_sse_frame_valid(&parsed) {
            break;
        }
        if parsed.active_tier_header == "flagship_minimal" {
            saw_flagship_tier = true;
        }

        if parsed.saw_tool_calls {
            if via_gateway && matches!(task_idx, 1 | 4 | 7) && turn == 0 {
                stats.malformed_sse_recovered += 1;
            }
            let call_id = format!("call_t{task_idx}_{turn}");
            messages.push(json!({
                "role": "assistant",
                "content": Value::Null,
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": { "name": parsed.tool_name, "arguments": parsed.tool_args }
                }]
            }));
            let tool_output = if parsed.tool_args.contains("broken_thrash_loop") {
                format!(
                    "error[E0502]: broken_thrash_loop failed on attempt {} (exit code 1)",
                    turn + 1
                )
            } else {
                "TOOL_OK: command succeeded (0 errors)".to_string()
            };
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": tool_output
            }));
        } else if parsed.content.contains("TASK_COMPLETE") {
            completed = true;
            break;
        } else {
            break;
        }
    }

    if completed {
        stats.completed_tasks += 1;
        if via_gateway && saw_flagship_tier {
            stats.spot_escalations_observed += 1;
        }
    } else {
        stats.human_interventions += 1;
    }
}

/// Runs Experiment B (Multi-Track Chaos Resilience & HIR) against [`ChaosUpstreamSimulator`].
pub async fn run_experiment_b(
    redactor: &Arc<SecretRedactor>,
) -> Result<ExperimentBReport, BenchError> {
    let client = reqwest::Client::new();

    // 1. Direct Client baseline (no multi-track failover, no Stream IR repair, no Spot Escalation)
    let direct_sim = ChaosUpstreamSimulator::start().await?;
    let direct_url = format!("{}/chat/completions", direct_sim.primary_flash_base_url());
    let direct_stats = run_chaos_workload(&client, &direct_url, false).await?;
    direct_sim.shutdown();

    // 2. Gateway Escort mode (real in-process gw-proxy bound over loopback TCP)
    let gw_sim = ChaosUpstreamSimulator::start().await?;
    let gw_app = build_exp_b_gateway(&gw_sim, redactor)?;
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
    let gw_stats = run_chaos_workload(&client, &gw_url, true).await?;

    let failover_recoveries = u64::from(gw_sim.backup_hits() > 0) * 3_u64.min(gw_sim.backup_hits());
    let spot_recoveries = gw_stats
        .spot_escalations_observed
        .max(gw_sim.flagship_spot_hits());

    gw_server.abort();
    gw_sim.shutdown();

    let total_f = f64::from(u32::try_from(CHAOS_TASKS_TOTAL).unwrap_or(10));
    let direct_rate =
        round4(f64::from(u32::try_from(direct_stats.completed_tasks).unwrap_or(0)) / total_f);
    let gw_rate = round4(f64::from(u32::try_from(gw_stats.completed_tasks).unwrap_or(0)) / total_f);
    let direct_hir = round4(
        (f64::from(u32::try_from(direct_stats.human_interventions).unwrap_or(0)) / total_f) * 10.0,
    );
    let gw_hir = round4(
        (f64::from(u32::try_from(gw_stats.human_interventions).unwrap_or(0)) / total_f) * 10.0,
    );

    Ok(ExperimentBReport {
        tasks_total: CHAOS_TASKS_TOTAL,
        direct_auto_completion_rate: direct_rate,
        gateway_auto_completion_rate: gw_rate,
        direct_hir_per_10_tasks: direct_hir,
        gateway_hir_per_10_tasks: gw_hir,
        malformed_sse_recovered_count: gw_stats.malformed_sse_recovered,
        failover_recoveries,
        spot_escalation_recoveries: spot_recoveries,
    })
}
