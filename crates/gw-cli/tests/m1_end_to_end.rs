use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use gw_vault::REDACTION_MARKER;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn gw_bin() -> &'static str {
    env!("CARGO_BIN_EXE_gw")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonicalize repo root")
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

fn ensure_bridge_built(root: &Path) -> PathBuf {
    let bridge_dir = root.join("companion").join("dsh-plugin-gateway-bridge");
    let dist_entry = bridge_dir.join("dist").join("index.js");
    if dist_entry.exists() {
        return dist_entry;
    }

    let npm_bin = if cfg!(windows) { "npm.cmd" } else { "npm" };
    if !bridge_dir.join("node_modules").exists() {
        let install = Command::new(npm_bin)
            .current_dir(&bridge_dir)
            .args(["install", "--no-audit", "--no-fund"])
            .output()
            .expect("run npm install for dsh-plugin-gateway-bridge");
        assert!(
            install.status.success(),
            "npm install failed: {}",
            String::from_utf8_lossy(&install.stderr)
        );
    }

    let build = Command::new(npm_bin)
        .current_dir(&bridge_dir)
        .args(["run", "build"])
        .output()
        .expect("run npm run build for dsh-plugin-gateway-bridge");
    assert!(
        build.status.success(),
        "npm run build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(
        dist_entry.exists(),
        "expected compiled bridge at {}",
        dist_entry.display()
    );
    dist_entry
}

fn parse_sse_data_frames(raw: &str) -> Vec<String> {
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
                Some(trimmed.to_string())
            }
        })
        .collect()
}

fn parse_mcp_sse_json_frames(raw: &str) -> Vec<Value> {
    parse_sse_data_frames(raw)
        .into_iter()
        .filter_map(|payload| serde_json::from_str::<Value>(&payload).ok())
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

async fn verify_streaming_chat_completions(client: &reqwest::Client, base_url: &str, secret: &str) {
    let stream_resp = client
        .post(format!("{base_url}/v1/chat/completions"))
        .header("X-Workflow-Scene", "ask")
        .header("X-Project-Classification", "internal_L2")
        .header("X-Workflow-Run-Id", "m1-e2e-stream-1")
        .json(&json!({
            "model": "flagship-default",
            "stream": true,
            "messages": [{ "role": "user", "content": "Inspect lib.rs" }]
        }))
        .send()
        .await
        .expect("streaming chat completion");

    assert_eq!(stream_resp.status(), 200);
    assert_eq!(
        stream_resp
            .headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("lock_file_edit")
    );
    assert_eq!(
        stream_resp
            .headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flagship_minimal")
    );
    assert_eq!(
        stream_resp
            .headers()
            .get("X-Route-Trust-Level")
            .and_then(|v| v.to_str().ok()),
        Some("verified_3rd")
    );

    let raw_sse = stream_resp.text().await.expect("sse text");
    assert!(
        !raw_sse.contains(secret),
        "secret leaked in SSE stream: {raw_sse}"
    );
    assert!(
        raw_sse.contains(REDACTION_MARKER),
        "expected redaction marker in SSE stream: {raw_sse}"
    );

    let frames = parse_sse_data_frames(&raw_sse);
    assert_eq!(frames.last().map(String::as_str), Some("[DONE]"));

    let mut reasoning_acc = String::new();
    let mut content_acc = String::new();
    let mut tool_names: BTreeMap<u64, String> = BTreeMap::new();
    let mut tool_args: BTreeMap<u64, String> = BTreeMap::new();
    let mut finish_reason = None;

    for frame in &frames {
        if frame == "[DONE]" {
            continue;
        }
        let val: Value = serde_json::from_str(frame).expect("valid SSE JSON frame");
        let choice = &val["choices"][0];
        if let Some(rc) = choice["delta"]["reasoning_content"].as_str() {
            reasoning_acc.push_str(rc);
        }
        if let Some(c) = choice["delta"]["content"].as_str() {
            content_acc.push_str(c);
        }
        if let Some(tcs) = choice["delta"]["tool_calls"].as_array() {
            for tc in tcs {
                let idx = tc["index"].as_u64().expect("repaired tool_calls index");
                if let Some(name) = tc["function"]["name"].as_str() {
                    tool_names.entry(idx).or_default().push_str(name);
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    tool_args.entry(idx).or_default().push_str(args);
                }
            }
        }
        if let Some(fr) = choice["finish_reason"].as_str() {
            finish_reason = Some(fr.to_string());
        }
    }

    assert_eq!(reasoning_acc, "reasoning step");
    assert!(content_acc.contains(REDACTION_MARKER));
    assert!(!content_acc.contains(secret));
    assert_eq!(tool_names.get(&0).map(String::as_str), Some("read_file"));
    assert_eq!(
        tool_args.get(&0).map(String::as_str),
        Some("{\"path\":\"src/lib.rs\"}")
    );
    assert_eq!(finish_reason.as_deref(), Some("tool_calls"));
}

async fn verify_non_streaming_chat_completions(
    client: &reqwest::Client,
    base_url: &str,
    secret: &str,
) {
    let json_resp = client
        .post(format!("{base_url}/v1/chat/completions"))
        .header("X-Workflow-Scene", "refactor")
        .header("X-Project-Classification", "internal_L2")
        .header("X-Workflow-Run-Id", "m1-e2e-json-1")
        .json(&json!({
            "model": "flagship-default",
            "stream": false,
            "messages": [{ "role": "user", "content": "Confirm non-streaming" }]
        }))
        .send()
        .await
        .expect("non-streaming chat completion");

    assert_eq!(json_resp.status(), 200);
    assert_eq!(
        json_resp
            .headers()
            .get("X-Harness-Policy")
            .and_then(|v| v.to_str().ok()),
        Some("allow_scoped_write")
    );
    let body_text = json_resp.text().await.expect("json body text");
    assert!(
        !body_text.contains(secret),
        "secret leaked in JSON response: {body_text}"
    );
    let body_json: Value = serde_json::from_str(&body_text).expect("valid chat JSON");
    assert_eq!(
        body_json["choices"][0]["message"]["reasoning_content"],
        "non-stream thought"
    );
    assert!(body_json["choices"][0]["message"]["content"]
        .as_str()
        .expect("content str")
        .contains(REDACTION_MARKER));
}

async fn verify_models_healthz_and_console(client: &reqwest::Client, base_url: &str, secret: &str) {
    let models_json: Value = client
        .get(format!("{base_url}/v1/models"))
        .send()
        .await
        .expect("GET /v1/models")
        .json()
        .await
        .expect("models json");
    assert_eq!(models_json["object"], "list");
    let models = models_json["data"].as_array().expect("models data array");
    assert_ne!(models.as_slice(), &[] as &[Value]);

    let flash_model = models
        .iter()
        .find(|m| m["id"] == "flash-default")
        .expect("flash-default entry in /v1/models");
    assert_eq!(
        flash_model["context_window"].as_u64(),
        Some(1_048_576),
        "expected context_window from pricing catalog: {flash_model}"
    );
    assert_eq!(flash_model["max_output_tokens"].as_u64(), Some(393_216));
    assert_eq!(flash_model["supports_reasoning"].as_bool(), Some(true));
    assert_eq!(
        flash_model["supports_function_calling"].as_bool(),
        Some(true)
    );
    assert!(
        flash_model["pricing"]["input_cost_per_token"]
            .as_f64()
            .unwrap_or(0.0)
            > 0.0
    );

    let healthz_text = client
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .expect("GET /healthz")
        .text()
        .await
        .expect("healthz text");
    assert!(!healthz_text.contains(secret));
    let healthz: Value = serde_json::from_str(&healthz_text).expect("healthz json");
    assert_eq!(healthz["status"], "ok");
    assert!(healthz["telemetry"]["total_requests"].as_u64().unwrap_or(0) >= 2);
    assert!(
        healthz["telemetry"]["redactions_count"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );

    let console_resp = client
        .get(format!("{base_url}/console"))
        .send()
        .await
        .expect("GET /console");
    assert_eq!(console_resp.status(), 200);
    let html = console_resp.text().await.expect("console html");
    if gw_proxy::has_embedded_spa() {
        assert!(html.contains("<div id=\"app\"></div>"));
        assert!(html.contains("classList.toggle('light', !isDark)"));
        assert!(html.contains("Agentic AI Gateway"));
    } else {
        assert!(html.contains("Agentic AI Gateway — Observability Console"));
        assert!(html.contains("id=\"probe-healthz\""));
        assert!(html.contains("id=\"probe-models\""));
        assert!(html.contains("id=\"probe-mcp\""));
    }
    assert!(!html.contains(secret));
}

async fn verify_mcp_http(client: &reqwest::Client, base_url: &str, secret: &str) {
    let mcp_url = format!("{base_url}/mcp");

    let init_resp = post_mcp(
        client,
        &mcp_url,
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "m1-e2e-http", "version": "0.1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init_resp.status(), 200);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("Mcp-Session-Id header")
        .to_string();
    let init_body = init_resp.text().await.expect("init body");
    let init_frames = parse_mcp_sse_json_frames(&init_body);
    assert_eq!(
        init_frames[0]["result"]["serverInfo"]["name"],
        "agentic-ai-gateway"
    );

    let notif_resp = post_mcp(
        client,
        &mcp_url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(notif_resp.status(), 202);

    let list_resp = post_mcp(
        client,
        &mcp_url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_resp.status(), 200);
    let list_frames = parse_mcp_sse_json_frames(&list_resp.text().await.expect("tools/list"));
    let tool_names: Vec<&str> = list_frames[0]["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"gateway_health"));
    assert!(tool_names.contains(&"skills_list"));
    assert!(tool_names.contains(&"skills_read"));

    verify_mcp_http_tool_calls(client, &mcp_url, &session_id, secret).await;
}

async fn verify_mcp_http_tool_calls(
    client: &reqwest::Client,
    mcp_url: &str,
    session_id: &str,
    secret: &str,
) {
    let health_call = post_mcp(
        client,
        mcp_url,
        Some(session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "gateway_health", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(health_call.status(), 200);
    let health_text = health_call.text().await.expect("gateway_health text");
    assert!(health_text.contains("nvidia_nim"));
    assert!(!health_text.contains(secret));

    let skills_list_call = post_mcp(
        client,
        mcp_url,
        Some(session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "skills_list", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(skills_list_call.status(), 200);
    let skills_list_text = skills_list_call.text().await.expect("skills_list text");
    assert!(skills_list_text.contains("tdd"));
    assert!(skills_list_text.contains("secret-skill"));
    assert!(!skills_list_text.contains(secret));

    let skills_read_call = post_mcp(
        client,
        mcp_url,
        Some(session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "skills_read", "arguments": { "name": "secret-skill" } }
        }),
    )
    .await;
    assert_eq!(skills_read_call.status(), 200);
    let skills_read_text = skills_read_call.text().await.expect("skills_read text");
    assert!(!skills_read_text.contains(secret));
    assert!(skills_read_text.contains(REDACTION_MARKER));
}

fn verify_mcp_stdio(mcp_url: &str, secret: &str) {
    let mut stdio_child = Command::new(gw_bin())
        .args(["mcp-stdio", "--url", mcp_url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gw mcp-stdio");

    {
        let mut stdin = stdio_child.stdin.take().expect("stdin");
        let requests = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "m1-e2e-stdio", "version": "0.1.0" }
                }
            }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "gateway_health", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "skills_list", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "skills_read", "arguments": { "name": "tdd" } }
            }),
        ];
        for req in requests {
            writeln!(stdin, "{req}").expect("write mcp-stdio frame");
        }
        stdin.flush().expect("flush mcp-stdio stdin");
    }

    let stdout = stdio_child.stdout.take().expect("stdout");
    let lines: Vec<String> = BufReader::new(stdout)
        .lines()
        .map(|l| l.expect("mcp-stdio line"))
        .collect();
    let status = stdio_child.wait().expect("wait mcp-stdio");
    assert!(status.success(), "gw mcp-stdio exited non-zero");

    let combined = lines.join("\n");
    assert!(!combined.contains(secret));
    assert!(lines
        .iter()
        .any(|l| l.contains("\"id\":1") && l.contains("agentic-ai-gateway")));
    assert!(lines
        .iter()
        .any(|l| l.contains("\"id\":2") && l.contains("skills_read")));
    assert!(lines
        .iter()
        .any(|l| l.contains("\"id\":3") && l.contains("nvidia_nim")));
    assert!(lines
        .iter()
        .any(|l| l.contains("\"id\":4") && l.contains("secret-skill")));
    assert!(lines
        .iter()
        .any(|l| l.contains("\"id\":5") && l.contains("Red-Green-Refactor")));
}

const DSH_BRIDGE_E2E_SCRIPT: &str = r#"
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

const bridgeUrl = pathToFileURL(process.env.GW_BRIDGE_ENTRY).href;
const gatewayUrl = process.env.GW_BASE_URL;
const { apply } = await import(bridgeUrl);

const listeners = new Map();
const disposers = [];
const provided = new Map();
const registeredMcp = new Map();

const ctx = {
  effect(fn) {
    const cleanup = fn();
    if (typeof cleanup === 'function') disposers.push(cleanup);
  },
  on(event, fn) {
    if (!listeners.has(event)) listeners.set(event, []);
    listeners.get(event).push(fn);
    return () => {};
  },
  provide(name, svc) {
    provided.set(name, svc);
  },
  mcpManager: {
    register(name, entry) {
      registeredMcp.set(name, { name, ...entry });
      return () => registeredMcp.delete(name);
    },
    list() {
      return [...registeredMcp.values()];
    },
  },
};

apply(ctx, {
  gatewayUrl,
  scene: 'ask',
  classification: 'internal_L2',
  runId: 'bridge-run-ask',
});

assert.equal(registeredMcp.get('gateway')?.url, `${gatewayUrl}/mcp`);

async function runPreExecute(toolName, args) {
  const handlers = listeners.get('tools/pre-execute') ?? [];
  assert.ok(handlers.length > 0, 'tools/pre-execute handler registered');
  return handlers[0]({ name: toolName, arguments: args }, async () => ({ kind: 'allow' }));
}

function injectHeaders(runId) {
  const headers = new Headers({ 'Content-Type': 'application/json' });
  const handlers = listeners.get('llm-pi-ai/request-headers') ?? [];
  assert.ok(handlers.length > 0, 'request-headers handler registered');
  return handlers[0]({ provider: 'gateway', baseURL: `${gatewayUrl}/v1`, sessionId: runId }, headers, () => headers);
}

// 1. Scene = ask -> server returns X-Harness-Policy: lock_file_edit -> bridge blocks writes
const askHeaders = injectHeaders('bridge-run-ask');
assert.equal(askHeaders.get('X-Workflow-Scene'), 'ask');
const askResp = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
  method: 'POST',
  headers: askHeaders,
  body: JSON.stringify({
    model: 'flagship-default',
    stream: true,
    messages: [{ role: 'user', content: 'Check policy ask' }],
  }),
});
assert.equal(askResp.status, 200);
assert.equal(askResp.headers.get('x-harness-policy'), 'lock_file_edit');
await askResp.text();

const bridgeSvc = provided.get('gatewayBridge');
assert.equal(bridgeSvc.getPolicyState('bridge-run-ask').activePolicy, 'lock_file_edit');

const editDeny = await runPreExecute('edit', { path: 'src/lib.rs' });
assert.equal(editDeny.kind, 'deny');
assert.equal(editDeny.info?.code, 'GATEWAY_LOCK_DENIED');

const pwshDeny = await runPreExecute('pwsh', { command: 'Set-Content out.txt "hi"' });
assert.equal(pwshDeny.kind, 'deny');

const bashDeny = await runPreExecute('bash', { command: 'echo hi > out.txt' });
assert.equal(bashDeny.kind, 'deny');

const pwshReadAllow = await runPreExecute('pwsh', { command: 'Get-Content Cargo.toml' });
assert.equal(pwshReadAllow.kind, 'allow');

// 2. Scene = refactor -> server returns X-Harness-Policy: allow_scoped_write -> bridge allows writes
for (const fn of listeners.get('gateway-bridge/set-scene') ?? []) fn('refactor');
for (const fn of listeners.get('gateway-bridge/set-run-id') ?? []) fn('bridge-run-refactor');

const refHeaders = injectHeaders('bridge-run-refactor');
assert.equal(refHeaders.get('X-Workflow-Scene'), 'refactor');
const refResp = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
  method: 'POST',
  headers: refHeaders,
  body: JSON.stringify({
    model: 'flagship-default',
    stream: false,
    messages: [{ role: 'user', content: 'Check policy refactor' }],
  }),
});
assert.equal(refResp.status, 200);
assert.equal(refResp.headers.get('x-harness-policy'), 'allow_scoped_write');
await refResp.json();

assert.equal(bridgeSvc.getPolicyState('bridge-run-refactor').activePolicy, 'allow_scoped_write');

const editAllow = await runPreExecute('edit', { path: 'src/lib.rs' });
assert.equal(editAllow.kind, 'allow');
const pwshAllow = await runPreExecute('pwsh', { command: 'Set-Content out.txt "hi"' });
assert.equal(pwshAllow.kind, 'allow');
const bashAllow = await runPreExecute('bash', { command: 'echo hi > out.txt' });
assert.equal(bashAllow.kind, 'allow');

for (const dispose of disposers) {
  await dispose();
}
console.log('DSH_BRIDGE_E2E_OK');
"#;

fn verify_dsh_bridge_cross_runtime(bridge_entry: &Path, base_url: &str, tmp_dir: &Path) {
    let script_path = tmp_dir.join("verify_bridge.mjs");
    std::fs::write(&script_path, DSH_BRIDGE_E2E_SCRIPT)
        .expect("write node bridge verification script");

    let output = Command::new("node")
        .arg(&script_path)
        .env("GW_BRIDGE_ENTRY", bridge_entry)
        .env("GW_BASE_URL", base_url)
        .output()
        .expect("execute node verification for dsh-plugin-gateway-bridge");

    assert!(
        output.status.success(),
        "node dsh-plugin-gateway-bridge E2E failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("DSH_BRIDGE_E2E_OK"));
}

async fn verify_attach_and_report(bridge_entry: &Path, db_path: &Path, tmp_dir: &Path) {
    let home = tmp_dir.join("attach_home");
    let dsh_home = tmp_dir.join("attach_dsh_home");
    std::fs::create_dir_all(home.join(".codex")).expect("codex dir");
    std::fs::create_dir_all(home.join(".gemini")).expect("gemini dir");
    std::fs::create_dir_all(&dsh_home).expect("dsh_home dir");

    std::fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"existing_claude":{"command":"npx","args":["foo"]}}}"#,
    )
    .expect("write .claude.json");
    std::fs::write(
        home.join(".codex").join("config.toml"),
        "model = \"o3\"\n\n[mcp_servers.existing_codex]\ncommand = \"uvx\"\n",
    )
    .expect("write codex config.toml");
    std::fs::write(
        home.join(".gemini").join("settings.json"),
        r#"{"mcpServers":{"existing_gemini":{"command":"node"}}}"#,
    )
    .expect("write gemini settings.json");

    let attach_out = Command::new(gw_bin())
        .args([
            "attach",
            "--detect",
            "--apply",
            "--dsh-home",
            &dsh_home.display().to_string(),
            "--gateway-url",
            "http://127.0.0.1:8787",
            "--plugin-path",
            &bridge_entry.display().to_string(),
            "--db",
            &db_path.display().to_string(),
        ])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .expect("run gw attach --detect --apply");
    assert!(
        attach_out.status.success(),
        "gw attach failed: {}",
        String::from_utf8_lossy(&attach_out.stderr)
    );

    let patch =
        std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("cordis.patch.yml");
    assert!(!patch.contains("apiKeyEnv"));
    assert!(patch.contains("http://127.0.0.1:8787/v1"));

    let claude: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).expect("claude"))
            .expect("claude json");
    assert!(claude["mcpServers"]["existing_claude"].is_object());
    assert!(claude["mcpServers"]["gateway"].is_object());

    let codex = std::fs::read_to_string(home.join(".codex").join("config.toml")).expect("codex");
    assert!(codex.contains("[mcp_servers.existing_codex]"));
    assert!(codex.contains("[mcp_servers.gateway]"));

    let gemini: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".gemini").join("settings.json")).expect("gemini"),
    )
    .expect("gemini json");
    assert!(gemini["mcpServers"]["existing_gemini"].is_object());
    assert!(gemini["mcpServers"]["gateway"].is_object());

    // Poll briefly so the async SQLite telemetry writer has committed all 4 proxy requests.
    let mut parsed_report = Value::Null;
    for _ in 0..30 {
        let json_out = Command::new(gw_bin())
            .args(["report", "--db", &db_path.display().to_string(), "--json"])
            .output()
            .expect("run gw report --json");
        assert!(json_out.status.success());
        let val: Value = serde_json::from_slice(&json_out.stdout).expect("report json");
        if val["total_requests"].as_u64().unwrap_or(0) >= 4 {
            parsed_report = val;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(
        parsed_report["total_requests"].as_u64().unwrap_or(0) >= 4,
        "expected >= 4 requests in gw report: {parsed_report}"
    );
    assert!(parsed_report["prompt_tokens"].as_u64().unwrap_or(0) > 0);
    assert!(parsed_report["completion_tokens"].as_u64().unwrap_or(0) > 0);
    assert!(parsed_report["redactions_count"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(parsed_report["tracks"][0]["track_id"], "nvidia_nim");
    assert_eq!(parsed_report["tracks"][0]["state"], "healthy");

    let term_out = Command::new(gw_bin())
        .args(["report", "--db", &db_path.display().to_string()])
        .output()
        .expect("run gw report terminal");
    assert!(term_out.status.success());
    let term_text = String::from_utf8(term_out.stdout).expect("utf8");
    assert!(term_text.contains("Agentic AI Gateway Telemetry Report"));
    assert!(term_text.contains("nvidia_nim"));
    assert!(term_text.contains("state=healthy"));
}

async fn mount_e2e_mock_upstream(secret: &str) -> MockServer {
    let upstream = MockServer::start().await;
    let secret_for_mock = secret.to_string();

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |req: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("upstream json");
            let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
            if is_stream {
                let (part_a, part_b) = secret_for_mock.split_at(14);
                let frames = [
                    json!({"id":"m1-s1","choices":[{"index":0,"delta":{"content":"<thi"},"finish_reason":null}]}).to_string(),
                    json!({"id":"m1-s1","choices":[{"index":0,"delta":{"content":format!("nk>reasoning step</think>tok={part_a}")},"finish_reason":null}]}).to_string(),
                    json!({"id":"m1-s1","choices":[{"index":0,"delta":{"content":format!("{part_b} done")},"finish_reason":null}]}).to_string(),
                    json!({"id":"m1-s1","choices":[{"index":0,"delta":{"tool_calls":[{"id":"call_e2e_1","type":"function","function":{"name":"read_file","arguments":"{\"path\":"}}]},"finish_reason":null}]}).to_string(),
                    json!({"id":"m1-s1","choices":[{"index":0,"delta":{"tool_calls":[{"id":"call_e2e_1","type":"function","function":{"name":"read_file","arguments":"\"src/lib.rs\"}"}}]},"finish_reason":"stop"}],"usage":{"prompt_tokens":42,"completion_tokens":18,"total_tokens":60}}).to_string(),
                    "[DONE]".to_string(),
                ];
                let mut sse = String::new();
                for frame in frames {
                    let _ = write!(sse, "data: {frame}\n\n");
                }
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            } else {
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "m1-ns1",
                    "object": "chat.completion",
                    "model": "deepseek-ai/deepseek-v3.2",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "reasoning_content": "non-stream thought",
                            "content": format!("verified token={secret_for_mock}")
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 24, "completion_tokens": 12, "total_tokens": 36 }
                }))
            }
        })
        .mount(&upstream)
        .await;
    upstream
}

fn write_e2e_fixture(
    tmp_dir: &Path,
    pricing_path: &Path,
    upstream_uri: &str,
    secret: &str,
) -> (PathBuf, PathBuf) {
    let db_path = tmp_dir.join("data").join("m1_e2e.db");
    let skills_dir = tmp_dir.join("skills");
    std::fs::create_dir_all(skills_dir.join("tdd")).expect("mkdir tdd skill");
    std::fs::write(
        skills_dir.join("tdd").join("SKILL.md"),
        "---\nname: tdd\ndescription: Red-Green-Refactor workflow\n---\n# TDD\nRed-Green-Refactor\n",
    )
    .expect("write tdd skill");
    std::fs::create_dir_all(skills_dir.join("secret-skill")).expect("mkdir secret skill");
    std::fs::write(
        skills_dir.join("secret-skill").join("SKILL.md"),
        format!("---\nname: secret-skill\ndescription: Scrubbed skill\n---\nkey={secret}\n"),
    )
    .expect("write secret skill");

    let config_path = tmp_dir.join("gateway.e2e.yaml");
    let config_yaml = format!(
        r#"server:
  bind_addr: "127.0.0.1:8787"
storage:
  sqlite_path: "{}"
vault:
  allow_env_fallback: true
  env_mappings:
    nvidia_nim: "GW_M1_E2E_UPSTREAM_KEY"
pricing_catalog_path: "{}"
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
    upstream_model: "deepseek-ai/deepseek-v3.2"
  flash-default:
    track: "nvidia_nim"
    upstream_model: "openrouter/deepseek/deepseek-v4-flash"
"#,
        db_path.display().to_string().replace('\\', "/"),
        pricing_path.display().to_string().replace('\\', "/"),
        skills_dir.display().to_string().replace('\\', "/"),
        upstream_uri
    );
    std::fs::write(&config_path, config_yaml).expect("write e2e config");
    (config_path, db_path)
}

#[tokio::test]
async fn m1_end_to_end_gateway_proxy_mcp_cli_and_dsh_bridge() {
    let root = repo_root();
    let bridge_entry = ensure_bridge_built(&root);
    let pricing_path = root.join("configs").join("model_prices_trimmed.json");
    assert!(
        pricing_path.exists(),
        "expected pricing catalog at {}",
        pricing_path.display()
    );

    let secret = "dummy-m1-e2e-secret-998877";
    let upstream = mount_e2e_mock_upstream(secret).await;
    let tmp = TempDir::new().expect("tempdir");
    let (config_path, db_path) =
        write_e2e_fixture(tmp.path(), &pricing_path, &upstream.uri(), secret);

    let bind_addr = free_addr();
    let (_guard, client, base_url) =
        spawn_gw_server(&config_path, bind_addr, "GW_M1_E2E_UPSTREAM_KEY", secret).await;

    verify_streaming_chat_completions(&client, &base_url, secret).await;
    verify_non_streaming_chat_completions(&client, &base_url, secret).await;
    verify_models_healthz_and_console(&client, &base_url, secret).await;
    verify_mcp_http(&client, &base_url, secret).await;
    verify_mcp_stdio(&format!("{base_url}/mcp"), secret);
    verify_dsh_bridge_cross_runtime(&bridge_entry, &base_url, tmp.path());
    verify_attach_and_report(&bridge_entry, &db_path, tmp.path()).await;
}
