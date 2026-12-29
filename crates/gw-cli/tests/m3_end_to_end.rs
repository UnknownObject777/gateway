use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gw_bots::{
    BotKind, CreateProposalInput, DiclPromotionPayload, ProposalCategory, ProposalStore,
};
use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn gw_bin() -> &'static str {
    env!("CARGO_BIN_EXE_gw")
}

fn free_addr() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr")
}

struct ChildGuard {
    child: Child,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_mcp_sse_json_frames(raw: &str) -> Vec<Value> {
    let mut out: Vec<Value> = raw
        .split("\n\n")
        .filter_map(|block| {
            let mut data_lines = Vec::new();
            for raw_line in block.lines() {
                let line = raw_line.trim_end_matches('\r');
                if let Some(rest) = line.strip_prefix("data:") {
                    data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
            let joined = data_lines.join("\n");
            let trimmed = joined.trim();
            if trimmed.is_empty() {
                None
            } else {
                serde_json::from_str::<Value>(trimmed).ok()
            }
        })
        .collect();
    if out.is_empty() {
        if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
            out.push(v);
        }
    }
    out
}

async fn spawn_gw_server(
    config_path: &Path,
    bind_addr: std::net::SocketAddr,
    env_var: &str,
    secret: &str,
) -> (ChildGuard, reqwest::Client, String) {
    let child = Command::new(gw_bin())
        .args([
            "serve",
            "--config",
            &config_path.display().to_string(),
            "--bind",
            &bind_addr.to_string(),
        ])
        .env(env_var, secret)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gw serve");
    let guard = ChildGuard { child };

    let client = reqwest::Client::new();
    let base_url = format!("http://{bind_addr}");
    for _ in 0..80 {
        if let Ok(resp) = client.get(format!("{base_url}/healthz")).send().await {
            if resp.status().is_success() {
                return (guard, client, base_url);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("gw serve failed to become healthy on {base_url}");
}

#[test]
#[allow(clippy::too_many_lines)]
fn gw_bot_cli_list_inspect_approve_reject_and_run_round_trip() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let skills_dir = tmp.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("mkdir skills");

    let cfg_path = tmp.path().join("gateway.yaml");
    let yaml = format!(
        r#"
server:
  bind_addr: "127.0.0.1:8787"
storage:
  sqlite_path: "{}"
skills_dirs:
  - "{}"
bots:
  enabled: true
"#,
        db_path.display().to_string().replace('\\', "/"),
        skills_dir.display().to_string().replace('\\', "/")
    );
    std::fs::write(&cfg_path, yaml).expect("write gateway.yaml");

    // Stage one dicl_promotion proposal and one route_policy proposal in SQLite
    let store = ProposalStore::open(&db_path, Arc::new(SecretRedactor::new())).expect("open store");
    let dicl_payload = DiclPromotionPayload {
        project_id: "default".to_string(),
        scene: Some(WorkflowScene::Refactor),
        title: "Promoted SQLite WAL Exemplar".to_string(),
        trigger_condition: "sqlite busy_timeout".to_string(),
        error_pattern: "SQLITE_BUSY".to_string(),
        recommended_fix: "Set busy_timeout = 5000 before journal_mode = WAL".to_string(),
        negative_snippet: "PRAGMA journal_mode = WAL;".to_string(),
        positive_snippet: "PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;".to_string(),
        anchor_paths: Vec::new(),
        classification: ProjectClassification::InternalL2,
    };
    let p_approve = store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_cli_dicl".to_string()),
                bot_kind: BotKind::FlywheelEval,
                category: ProposalCategory::DiclPromotion,
                title: "Promote SQLite WAL DICL exemplar".to_string(),
                summary: "Recovered via Spot Escalation".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&dicl_payload).expect("json")),
                diff: "+ PRAGMA busy_timeout = 5000;".to_string(),
            },
            1_700_000_000_000,
        )
        .expect("create dicl prop");

    let p_reject = store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_cli_reject".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Rejectable route policy".to_string(),
                summary: "Test rejection".to_string(),
                classification: ProjectClassification::PublicL1,
                target_path: None,
                proposed_content: Some(
                    json!({
                        "track_id": "nvidia_nim",
                        "priority_override": 10,
                        "demoted": false,
                        "reason": "test"
                    })
                    .to_string(),
                ),
                diff: "+ priority_override: 10".to_string(),
            },
            1_700_000_000_100,
        )
        .expect("create reject prop");
    drop(store);

    // 1. gw bot list --status pending --json
    let list_out = Command::new(gw_bin())
        .args([
            "bot",
            "list",
            "--status",
            "pending",
            "--config",
            &cfg_path.display().to_string(),
            "--json",
        ])
        .output()
        .expect("gw bot list");
    assert!(
        list_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let list_json: Value = serde_json::from_slice(&list_out.stdout).expect("list json");
    assert_eq!(list_json["proposals"].as_array().expect("arr").len(), 2);

    // 2. gw bot inspect <id> --json
    let inspect_out = Command::new(gw_bin())
        .args([
            "bot",
            "inspect",
            &p_approve.id,
            "--config",
            &cfg_path.display().to_string(),
            "--json",
        ])
        .output()
        .expect("gw bot inspect");
    assert!(inspect_out.status.success());
    let inspect_json: Value = serde_json::from_slice(&inspect_out.stdout).expect("inspect json");
    assert_eq!(inspect_json["proposal"]["id"], p_approve.id);

    // 3. gw bot approve <id> --json (promotes DiclExemplar into SQLite MemoryBackend!)
    let approve_out = Command::new(gw_bin())
        .args([
            "bot",
            "approve",
            &p_approve.id,
            "--config",
            &cfg_path.display().to_string(),
            "--json",
        ])
        .output()
        .expect("gw bot approve");
    assert!(
        approve_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&approve_out.stderr)
    );
    let approve_json: Value = serde_json::from_slice(&approve_out.stdout).expect("approve json");
    assert_eq!(approve_json["proposal"]["status"], "approved");

    // 4. gw bot reject <id> --reason "unneeded" --json
    let reject_out = Command::new(gw_bin())
        .args([
            "bot",
            "reject",
            &p_reject.id,
            "--reason",
            "unneeded",
            "--config",
            &cfg_path.display().to_string(),
            "--json",
        ])
        .output()
        .expect("gw bot reject");
    assert!(reject_out.status.success());
    let reject_json: Value = serde_json::from_slice(&reject_out.stdout).expect("reject json");
    assert_eq!(reject_json["proposal"]["status"], "rejected");
    assert_eq!(reject_json["proposal"]["decision_reason"], "unneeded");

    // 5. gw bot run --bot memory_gardener --force --json
    let run_out = Command::new(gw_bin())
        .args([
            "bot",
            "run",
            "--bot",
            "memory_gardener",
            "--force",
            "--config",
            &cfg_path.display().to_string(),
            "--json",
        ])
        .output()
        .expect("gw bot run");
    assert!(
        run_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_json: Value = serde_json::from_slice(&run_out.stdout).expect("run json");
    assert_eq!(run_json["deferred_by_load"], false);
    assert!(run_json["morning_brief"].is_object());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn gw_serve_wires_mcp_memory_tools_bots_rest_and_governance_endpoints() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "cmpl-m3-serve",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "GATEWAY_CANARY_OK" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 4, "total_tokens": 16 }
        })))
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("serve.db");
    let skills_dir = tmp.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("mkdir skills");

    let cfg_path = tmp.path().join("gateway.yaml");
    let yaml = format!(
        r#"
server:
  bind_addr: "127.0.0.1:8787"
storage:
  sqlite_path: "{}"
vault:
  allow_env_fallback: true
  env_mappings:
    mock_nim: "GW_M3_TEST_NIM_KEY"
skills_dirs:
  - "{}"
tracks:
  - id: "mock_nim"
    provider: "nvidia_nim"
    base_url: "{}/v1"
    api_key_ref: "vault://mock_nim"
    trust_level: "verified_3rd"
    tier: "flash_guided"
    stream_options_mode: "never"
    priority: 1
model_aliases:
  flash-default:
    track: "mock_nim"
    upstream_model: "thinkingmachines/inkling-2-mini"
    tier: "flash_guided"
memory:
  backend: "sqlite"
  embedding_provider: "deterministic_hash"
  embedding_dim: 64
  top_k: 3
bots:
  enabled: true
enterprise:
  enabled: false
"#,
        db_path.display().to_string().replace('\\', "/"),
        skills_dir.display().to_string().replace('\\', "/"),
        upstream.uri()
    );
    std::fs::write(&cfg_path, yaml).expect("write cfg");

    let addr = free_addr();
    let (_guard, client, base_url) = spawn_gw_server(
        &cfg_path,
        addr,
        "GW_M3_TEST_NIM_KEY",
        "dummy-m3-serve-key-9090",
    )
    .await;

    // 1. /mcp exposes memory_record + memory_search and shares MemoryBackend with /api/memory/entries!
    let mcp_url = format!("{base_url}/mcp");
    let init_resp = client
        .post(&mcp_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": { "name": "m3-e2e", "version": "1.0" }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp init");
    assert_eq!(init_resp.status(), 200);
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("sid")
        .to_str()
        .expect("utf8")
        .to_string();
    let _ = init_resp.text().await;

    let _ = client
        .post(&mcp_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("Mcp-Session-Id", &sid)
        .body(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string())
        .send()
        .await
        .expect("notif");

    let rec_raw = client
        .post(&mcp_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("Mcp-Session-Id", &sid)
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "memory_record",
                    "arguments": {
                        "title": "Shared Dual-Plane Memory Entry",
                        "trigger_condition": "dual plane test",
                        "recommended_fix": "Verify /mcp and /api/memory share SQLite"
                    }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("memory_record")
        .text()
        .await
        .expect("body");
    let rec_frame = &parse_mcp_sse_json_frames(&rec_raw)[0];
    assert_ne!(rec_frame["result"]["isError"], Value::Bool(true));

    // 2. Verify /api/memory/entries sees the exact memory recorded via /mcp!
    let mem_api: Value = client
        .get(format!("{base_url}/api/memory/entries"))
        .send()
        .await
        .expect("GET /api/memory/entries")
        .json()
        .await
        .expect("json");
    assert_eq!(mem_api["entries"].as_array().expect("entries").len(), 1);
    assert_eq!(
        mem_api["entries"][0]["record"]["title"],
        "Shared Dual-Plane Memory Entry"
    );

    // 3. Verify /api/bots/status, /api/bots/run, /api/governance/status, /api/governance/traces, /api/bench/latest
    let bots_status = client
        .get(format!("{base_url}/api/bots/status"))
        .send()
        .await
        .expect("bots status");
    assert_eq!(bots_status.status(), 200);
    let bots_status_json: Value = bots_status.json().await.expect("json");
    assert_eq!(bots_status_json["enabled"], true);

    let bots_run = client
        .post(format!("{base_url}/api/bots/run"))
        .json(&json!({ "bot": "all", "force": true }))
        .send()
        .await
        .expect("bots run");
    assert_eq!(bots_run.status(), 200);

    let gov_status: Value = client
        .get(format!("{base_url}/api/governance/status"))
        .send()
        .await
        .expect("gov status")
        .json()
        .await
        .expect("json");
    assert_eq!(gov_status["enterprise_enabled"], false);

    let gov_traces: Value = client
        .get(format!("{base_url}/api/governance/traces"))
        .send()
        .await
        .expect("gov traces")
        .json()
        .await
        .expect("json");
    assert_eq!(gov_traces["spans"].as_array().expect("spans").len(), 0);
}
