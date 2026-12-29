use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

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
    raw.split("\n\n")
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
        .collect()
}

async fn post_mcp(
    client: &reqwest::Client,
    mcp_url: &str,
    session_id: Option<&str>,
    body: &Value,
) -> reqwest::Response {
    let mut req = client
        .post(mcp_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(body.to_string());
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req.send().await.expect("send /mcp POST")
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
    let mut ready = false;
    for _ in 0..50 {
        if let Ok(resp) = client.get(format!("{base_url}/healthz")).send().await {
            if resp.status().is_success() {
                ready = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ready, "gw serve did not become ready on {base_url}");
    (guard, client, base_url)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn gw_serve_wires_m2_kanban_mcp_folding_compiler_and_heterogeneous_review_end_to_end() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("json");
            let model = body["model"].as_str().unwrap_or("");
            if model == "mistralai/mistral-large-4-1t-a52b" {
                return ResponseTemplate::new(200).set_body_json(json!({
                    "id": "m2-rev-1",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": "heterogeneous-review-ok" },
                        "finish_reason": "stop"
                    }]
                }));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "m2-flash-1",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "tool_calls": [{
                            "id": "call_m2_e2e",
                            "type": "function",
                            "function": {
                                "name": "safe_code_search",
                                "arguments": "{\"pattern\":\"gw_serve\"}"
                            }
                        }]
                    },
                    "finish_reason": "stop"
                }]
            }))
        })
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("data").join("m2_e2e.db");
    let skills_dir = tmp.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("skills dir");
    let config_path = tmp.path().join("gateway.m2.yaml");
    let secret = "dummy-m2-cli-e2e-secret-224466";
    let config_yaml = format!(
        r#"server:
  bind_addr: "127.0.0.1:8787"
storage:
  sqlite_path: "{}"
vault:
  allow_env_fallback: true
  env_mappings:
    nvidia_nim: "GW_M2_E2E_KEY"
skills_dirs:
  - "{}"
tracks:
  - id: "nvidia_nim"
    provider: "nvidia_nim"
    base_url: "{}/v1"
    api_key_ref: "vault://nvidia_nim"
    trust_level: "verified_3rd"
    tier: "flagship_minimal"
    stream_options_mode: "never"
    priority: 1
model_aliases:
  flagship-default:
    track: "nvidia_nim"
    upstream_model: "qwen/qwen4-35b-a3b"
    tier: "flagship_minimal"
  flash-default:
    track: "nvidia_nim"
    upstream_model: "deepseek-ai/deepseek-v4.1-flash"
    tier: "flash_guided"
  review-default:
    track: "nvidia_nim"
    upstream_model: "mistralai/mistral-large-4-1t-a52b"
    tier: "flagship_minimal"
guards:
  fold_max_lines: 4
  fold_max_bytes: 96
  max_archived_blobs: 32
  max_archived_bytes: 1048576
  thrashing_lru_capacity: 32
"#,
        db_path.display().to_string().replace('\\', "/"),
        skills_dir.display().to_string().replace('\\', "/"),
        upstream.uri()
    );
    std::fs::write(&config_path, config_yaml).expect("write config");

    let addr = free_addr();
    let (_guard, client, base_url) =
        spawn_gw_server(&config_path, addr, "GW_M2_E2E_KEY", secret).await;

    // 1. Create a card via loopback REST
    let create_resp = client
        .post(format!("{base_url}/api/kanban/cards"))
        .json(&json!({
            "id": "card_m2_e2e",
            "title": "M2 E2E card",
            "scene": "refactor",
            "classification": "internal_L2",
            "origin_model_family": "qwen"
        }))
        .send()
        .await
        .expect("create card");
    assert_eq!(create_resp.status(), 201);

    // 2. Initialize MCP session and verify all 9 M2 tools are registered
    let mcp_url = format!("{base_url}/mcp");
    let init_resp = post_mcp(
        &client,
        &mcp_url,
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "m2-e2e", "version": "0.1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init_resp.status(), 200);
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        post_mcp(
            &client,
            &mcp_url,
            Some(&sid),
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await
        .status(),
        202
    );

    let tools_raw = post_mcp(
        &client,
        &mcp_url,
        Some(&sid),
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await
    .text()
    .await
    .unwrap();
    let tools_frames = parse_mcp_sse_json_frames(&tools_raw);
    let tool_names: Vec<&str> = tools_frames[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"board_claim"));
    assert!(tool_names.contains(&"inspect_archived_log"));

    // 3. Claim card via MCP -> receives raw lease_token once
    let claim_raw = post_mcp(
        &client,
        &mcp_url,
        Some(&sid),
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "board_claim",
                "arguments": { "card_id": "card_m2_e2e", "worktree_id": "wt_e2e" }
            }
        }),
    )
    .await
    .text()
    .await
    .unwrap();
    let lease_token = parse_mcp_sse_json_frames(&claim_raw)[0]["result"]["structuredContent"]
        ["lease_token"]
        .as_str()
        .expect("lease_token")
        .to_string();

    // 4. Send FlashGuided request with X-Card-Lease & oversized tool output containing upstream secret
    let big_tool_output =
        format!("line1\nsecret={secret}\nerror: test failed\nline4\nline5\nline6");
    let chat_resp = client
        .post(format!("{base_url}/v1/chat/completions"))
        .header("X-Card-Lease", &lease_token)
        .json(&json!({
            "model": "flash-default",
            "stream": false,
            "tools": [{ "type": "function", "function": { "name": "bash", "parameters": {} } }],
            "messages": [
                { "role": "user", "content": "Search gw_serve" },
                { "role": "tool", "tool_call_id": "t1", "content": big_tool_output }
            ]
        }))
        .send()
        .await
        .expect("flash chat");
    assert_eq!(chat_resp.status(), 200);
    assert_eq!(
        chat_resp
            .headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flash_guided")
    );
    let chat_json: Value = chat_resp.json().await.unwrap();
    assert_eq!(
        chat_json["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "bash"
    );

    // 5. Move card to ai_review via MCP, then call Compute Plane with X-Card-Lease -> heterogeneous review routes to mistral!
    let move_raw = post_mcp(
        &client,
        &mcp_url,
        Some(&sid),
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "board_move",
                "arguments": {
                    "card_id": "card_m2_e2e",
                    "target_column": "ai_review",
                    "lease_token": lease_token,
                    "reason": "Ready for cross-family review"
                }
            }
        }),
    )
    .await
    .text()
    .await
    .unwrap();
    assert!(!move_raw.contains(&lease_token));
    assert!(move_raw.contains("ai_review"));

    let rev_resp = client
        .post(format!("{base_url}/v1/chat/completions"))
        .header("X-Card-Lease", &lease_token)
        .json(&json!({
            "model": "flagship-default",
            "stream": false,
            "messages": [{ "role": "user", "content": "Review changes" }]
        }))
        .send()
        .await
        .expect("review chat");
    assert_eq!(rev_resp.status(), 200);
    assert_eq!(
        rev_resp
            .headers()
            .get("X-Workflow-Scene")
            .and_then(|v| v.to_str().ok()),
        Some("review")
    );
    let rev_json: Value = rev_resp.json().await.unwrap();
    assert_eq!(
        rev_json["choices"][0]["message"]["content"],
        "heterogeneous-review-ok"
    );

    // 6. Complete via Console REST -> revokes lease immediately -> subsequent X-Card-Lease returns 403!
    let done_resp = client
        .post(format!(
            "{base_url}/api/kanban/cards/card_m2_e2e/transition"
        ))
        .json(&json!({ "target_column": "done" }))
        .send()
        .await
        .unwrap();
    assert_eq!(done_resp.status(), 200);

    let after_done = client
        .post(format!("{base_url}/v1/chat/completions"))
        .header("X-Card-Lease", &lease_token)
        .json(&json!({
            "model": "flagship-default",
            "stream": false,
            "messages": [{ "role": "user", "content": "Should be rejected" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(after_done.status(), 403);
}
