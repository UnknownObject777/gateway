use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use gw_core::{
    ActiveTier, ProjectClassification, RouteTrustLevel, TelemetryEvent, TelemetrySink,
    TrackHealthRegistry, WorkflowScene,
};
use gw_mcp::{mcp_router, run_mcp_stdio, ControlPlane};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_mcp_server(plane: &ControlPlane) -> (String, tokio::task::JoinHandle<()>) {
    let app = mcp_router(plane);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/mcp"), handle)
}

fn parse_sse_json_frames(body: &str) -> Vec<Value> {
    let mut frames = Vec::new();
    for block in body.split("\n\n") {
        let mut data_lines = Vec::new();
        for raw_line in block.lines() {
            let line = raw_line.trim_end_matches('\r');
            if let Some(rest) = line.strip_prefix("data:") {
                let payload = rest.strip_prefix(' ').unwrap_or(rest);
                data_lines.push(payload);
            }
        }
        let joined = data_lines.join("\n");
        let trimmed = joined.trim();
        if !trimmed.is_empty() {
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                frames.push(val);
            }
        }
    }
    frames
}

fn write_skill(dir: &std::path::Path, name: &str, content: &str) {
    let skill_dir = dir.join(name);
    std::fs::create_dir_all(&skill_dir).expect("create skill dir");
    std::fs::write(skill_dir.join("SKILL.md"), content).expect("write SKILL.md");
}

async fn post_mcp_json(
    client: &reqwest::Client,
    url: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> reqwest::Response {
    let mut req = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(payload.to_string());
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req.send().await.expect("send /mcp POST")
}

async fn init_and_confirm_session(client: &reqwest::Client, url: &str) -> String {
    let init_resp = post_mcp_json(
        client,
        url,
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "integration-test", "version": "1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init_resp.status(), 200);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("Mcp-Session-Id header")
        .to_str()
        .expect("utf8 session id")
        .to_string();
    assert_ne!(session_id, "");
    let init_frames = parse_sse_json_frames(&init_resp.text().await.expect("init body"));
    assert_eq!(init_frames.len(), 1);
    assert_eq!(init_frames[0]["id"], 1);
    assert_eq!(
        init_frames[0]["result"]["serverInfo"]["name"],
        "agentic-ai-gateway"
    );

    let notif_resp = post_mcp_json(
        client,
        url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(notif_resp.status(), 202);
    session_id
}

async fn build_runtime_fixture(
    skills_root: &std::path::Path,
    missing_dir: &std::path::Path,
    secret: &str,
) -> ControlPlane {
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register_secret(secret).expect("register secret");

    write_skill(
        skills_root,
        "zeta-skill",
        "---\nname: zeta-skill\ndescription: Zeta debugging workflow\n---\n# Zeta\nBody text\n",
    );
    write_skill(
        skills_root,
        "alpha-tdd",
        &format!(
            "---\nname: alpha-tdd\ndescription: Red green refactor with {secret}\n---\n# Alpha TDD\nToken={secret}\n"
        ),
    );

    let registry = Arc::new(TrackHealthRegistry::new([
        "nvidia_nim".to_string(),
        "openrouter".to_string(),
    ]));
    registry.record_success("nvidia_nim");
    registry.record_failure_at("openrouter", Some(429), 1_000);

    let telemetry = TelemetrySink::open_in_memory(Arc::clone(&registry)).expect("telemetry");
    telemetry.record_non_blocking(TelemetryEvent {
        created_at_ms: 1_700_000_000_000,
        workflow_run_id: Some("wf_mcp_1".to_string()),
        workflow_scene: WorkflowScene::Refactor,
        project_classification: ProjectClassification::InternalL2,
        track_id: "nvidia_nim".to_string(),
        route_trust_level: RouteTrustLevel::Verified3rd,
        active_tier: ActiveTier::FlagshipMinimal,
        model: "deepseek-ai/deepseek-v3.2".to_string(),
        status_code: 200,
        prompt_tokens: 150,
        completion_tokens: 50,
        cached_tokens: 25,
        reasoning_tokens: 0,
        usage_estimated: false,
        estimated_cost_usd: 0.001,
        estimated_savings_usd: 0.0002,
        redactions_count: 0,
        latency_ms: 42,
        error_code: None,
    });
    telemetry.flush().await.expect("flush telemetry");

    ControlPlane::from_runtime(
        format!("127.0.0.1:8787#{secret}"),
        vec![skills_root.to_path_buf(), missing_dir.to_path_buf()],
        Arc::clone(&registry),
        Some(telemetry),
        Arc::clone(&redactor),
    )
}

#[tokio::test]
async fn streamable_http_mcp_initialize_tools_list_and_gateway_health() {
    let temp = TempDir::new().expect("tempdir");
    let skills_root = temp.path().join("skills");
    std::fs::create_dir_all(&skills_root).expect("create skills root");
    let secret = "dummy-mcp-skill-secret-value-12345";

    let plane = build_runtime_fixture(
        &skills_root,
        &temp.path().join("nonexistent-skills"),
        secret,
    )
    .await;
    let (url, server_handle) = spawn_mcp_server(&plane).await;
    let client = reqwest::Client::new();
    let session_id = init_and_confirm_session(&client, &url).await;

    let list_resp = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_resp.status(), 200);
    let list_frames = parse_sse_json_frames(&list_resp.text().await.expect("list body"));
    let tools = list_frames[0]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let mut tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    tool_names.sort_unstable();
    assert_eq!(
        tool_names,
        vec!["gateway_health", "skills_list", "skills_read"]
    );
    let skills_read_tool = tools
        .iter()
        .find(|t| t["name"] == "skills_read")
        .expect("skills_read tool schema");
    assert_eq!(
        skills_read_tool["inputSchema"]["properties"]["name"]["minLength"],
        json!(1)
    );

    let health_raw = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "gateway_health", "arguments": {} } }),
    )
    .await
    .text()
    .await
    .expect("health body");
    assert!(!health_raw.contains(secret));
    let health_structured = &parse_sse_json_frames(&health_raw)[0]["result"]["structuredContent"];
    assert_eq!(health_structured["status"], "ok");
    assert!(health_structured["bind"]
        .as_str()
        .expect("bind")
        .contains(REDACTION_MARKER));
    assert_eq!(health_structured["telemetry"]["total_requests"], 1);
    assert_eq!(health_structured["telemetry"]["prompt_tokens"], 150);
    assert_eq!(health_structured["tracks"].as_array().unwrap().len(), 2);

    server_handle.abort();
}

#[tokio::test]
async fn streamable_http_mcp_skills_list_and_skills_read_guards() {
    let temp = TempDir::new().expect("tempdir");
    let skills_root = temp.path().join("skills");
    std::fs::create_dir_all(&skills_root).expect("create skills root");
    let secret = "dummy-mcp-skill-secret-value-12345";

    let plane = build_runtime_fixture(
        &skills_root,
        &temp.path().join("nonexistent-skills"),
        secret,
    )
    .await;
    let (url, server_handle) = spawn_mcp_server(&plane).await;
    let client = reqwest::Client::new();
    let session_id = init_and_confirm_session(&client, &url).await;

    let skills_list_raw = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "skills_list", "arguments": {} } }),
    )
    .await
    .text()
    .await
    .expect("skills_list body");
    assert!(!skills_list_raw.contains(secret));
    let skills = parse_sse_json_frames(&skills_list_raw)[0]["result"]["structuredContent"]
        ["skills"]
        .as_array()
        .expect("skills array")
        .clone();
    assert_eq!(skills.len(), 2);
    assert_eq!(skills[0]["name"], "alpha-tdd");
    assert_eq!(skills[0]["relative_path"], "alpha-tdd/SKILL.md");
    assert!(skills[0]["description"]
        .as_str()
        .unwrap()
        .contains(REDACTION_MARKER));
    assert_eq!(skills[1]["name"], "zeta-skill");

    let filtered_raw = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "skills_list", "arguments": { "filter": "ZETA" } } }),
    )
    .await
    .text()
    .await
    .unwrap();
    let filtered_skills = parse_sse_json_frames(&filtered_raw)[0]["result"]["structuredContent"]
        ["skills"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(filtered_skills.len(), 1);
    assert_eq!(filtered_skills[0]["name"], "zeta-skill");

    let read_raw = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "skills_read", "arguments": { "name": "alpha-tdd" } } }),
    )
    .await
    .text()
    .await
    .expect("skills_read body");
    assert!(!read_raw.contains(secret));
    let read_frames = parse_sse_json_frames(&read_raw);
    assert_eq!(read_frames[0]["result"]["isError"], Value::Bool(false));
    let content = read_frames[0]["result"]["structuredContent"]["content"]
        .as_str()
        .expect("content");
    assert!(content.contains("# Alpha TDD"));
    assert!(content.contains(&format!("Token={REDACTION_MARKER}")));

    let traversal_raw = post_mcp_json(
        &client,
        &url,
        Some(&session_id),
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "skills_read", "arguments": { "name": "../../etc/passwd" } } }),
    )
    .await
    .text()
    .await
    .unwrap();
    assert_eq!(
        parse_sse_json_frames(&traversal_raw)[0]["result"]["isError"],
        Value::Bool(true)
    );

    server_handle.abort();
}

#[tokio::test]
async fn skills_read_bounds_large_files_and_rejects_traversal_and_symlinks() {
    let temp = TempDir::new().expect("tempdir");
    let skills_root = temp.path().join("skills");
    std::fs::create_dir_all(&skills_root).expect("skills_root");

    let secret = "dummy-large-file-secret-998877";
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register_secret(secret).expect("register");

    // Create a >256 KiB SKILL.md
    let large_body = format!("{}\n{secret}\n", "a".repeat(300 * 1024));
    write_skill(&skills_root, "huge-skill", &large_body);

    // Outside file for symlink escape test
    let outside_dir = temp.path().join("outside-secret");
    std::fs::create_dir_all(&outside_dir).expect("outside_dir");
    std::fs::write(outside_dir.join("SKILL.md"), "SECRET OUTSIDE FILE").expect("write outside");

    let plane = ControlPlane::from_runtime(
        "127.0.0.1:8787",
        vec![skills_root.clone()],
        Arc::new(TrackHealthRegistry::default()),
        None,
        Arc::clone(&redactor),
    );

    // Bounded byte cap check (<= 256 KiB content)
    let read_out = plane.skills_read("huge-skill").expect("bounded read");
    assert!(read_out.truncated);
    assert!(read_out.content.len() <= 256 * 1024);
    assert!(!read_out.content.contains(secret));

    // Reject traversal patterns
    for bad in [
        "",
        ".",
        "..",
        "../outside-secret",
        "../../etc/passwd",
        "/etc/passwd",
        "C:\\Windows\\System32",
        "alpha/beta",
        "alpha\\beta",
        "bad\0name",
        &format!("missing-{secret}"),
    ] {
        let err = plane
            .skills_read(bad)
            .expect_err(&format!("must reject {bad}"));
        let msg = err.to_string();
        assert!(
            !msg.contains(secret),
            "error message leaked secret for {bad}: {msg}"
        );
    }

    // Attempt symlink escape test if OS permits creating symlinks in this user context
    let link_path = skills_root.join("escaped-link");
    #[cfg(unix)]
    let symlink_res = std::os::unix::fs::symlink(&outside_dir, &link_path);
    #[cfg(windows)]
    let symlink_res = std::os::windows::fs::symlink_dir(&outside_dir, &link_path);

    if symlink_res.is_ok() {
        let err = plane
            .skills_read("escaped-link")
            .expect_err("symlink escape must be rejected");
        assert!(
            err.to_string().contains("escapes") || err.to_string().contains("traversal"),
            "unexpected symlink error: {err}"
        );
        assert!(
            plane
                .skills_list(None)
                .skills
                .iter()
                .all(|s| s.name != "escaped-link"),
            "symlinked outside skill must not be listed"
        );
    }
}

#[tokio::test]
async fn mcp_stdio_e2e_persists_session_and_unwraps_sse_to_ndjson() {
    let temp = TempDir::new().expect("tempdir");
    let skills_root = temp.path().join("skills");
    write_skill(
        &skills_root,
        "bridge-check",
        "---\ndescription: Stdio bridge check skill\n---\nHello from stdio bridge\n",
    );

    let plane = ControlPlane::from_runtime(
        "127.0.0.1:8787",
        vec![skills_root],
        Arc::new(TrackHealthRegistry::new(["nvidia_nim".to_string()])),
        None,
        Arc::new(SecretRedactor::new()),
    );
    let (url, server_handle) = spawn_mcp_server(&plane).await;

    let (stdin_writer, stdin_reader) = tokio::io::duplex(16 * 1024);
    let (stdout_writer, mut stdout_reader) = tokio::io::duplex(16 * 1024);

    let client = reqwest::Client::new();
    let url_clone = url.clone();
    let bridge_task = tokio::spawn(async move {
        run_mcp_stdio(&url_clone, stdin_reader, stdout_writer, &client).await
    });

    let mut stdin_writer = stdin_writer;
    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "stdio-test", "version": "1.0" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "skills_read", "arguments": { "name": "bridge-check" } }
        }),
    ];

    for req in &requests {
        let mut line = serde_json::to_string(req).unwrap();
        line.push('\n');
        stdin_writer.write_all(line.as_bytes()).await.unwrap();
    }
    stdin_writer.shutdown().await.unwrap();
    drop(stdin_writer);

    let bridge_res = bridge_task.await.expect("join bridge");
    assert!(
        bridge_res.is_ok(),
        "run_mcp_stdio failed: {:?}",
        bridge_res.err()
    );

    let mut out_buf = String::new();
    stdout_reader.read_to_string(&mut out_buf).await.unwrap();
    let lines: Vec<&str> = out_buf.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 3, "expected 3 NDJSON frames, got:\n{out_buf}");

    let f1: Value = serde_json::from_str(lines[0]).expect("valid json line 1");
    let f2: Value = serde_json::from_str(lines[1]).expect("valid json line 2");
    let f3: Value = serde_json::from_str(lines[2]).expect("valid json line 3");
    assert_eq!(f1["id"], 1);
    assert_eq!(f1["result"]["serverInfo"]["name"], "agentic-ai-gateway");
    assert_eq!(f2["id"], 2);
    assert_eq!(f2["result"]["tools"].as_array().unwrap().len(), 3);
    assert_eq!(f3["id"], 3);
    assert!(f3["result"]["structuredContent"]["content"]
        .as_str()
        .unwrap()
        .contains("Hello from stdio bridge"));

    server_handle.abort();
}

#[tokio::test]
async fn mcp_stdio_handles_application_json_responses_and_persists_session() {
    let deleted = Arc::new(AtomicBool::new(false));
    let deleted_clone = Arc::clone(&deleted);

    let app = Router::new().route(
        "/mcp",
        post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            let method = body["method"].as_str().unwrap_or("");
            let mut resp_headers = HeaderMap::new();
            if method == "initialize" {
                resp_headers.insert("mcp-session-id", HeaderValue::from_static("sess-json-42"));
                return (
                    StatusCode::OK,
                    resp_headers,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": { "ok": true }
                    })),
                );
            }
            assert_eq!(
                headers.get("mcp-session-id").and_then(|v| v.to_str().ok()),
                Some("sess-json-42")
            );
            (
                StatusCode::OK,
                resp_headers,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": { "echo": method }
                })),
            )
        })
        .delete(move |headers: HeaderMap| {
            let deleted = Arc::clone(&deleted_clone);
            async move {
                if headers.get("mcp-session-id").and_then(|v| v.to_str().ok())
                    == Some("sess-json-42")
                {
                    deleted.store(true, Ordering::SeqCst);
                }
                StatusCode::ACCEPTED
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let input = concat!(
        r#"{"jsonrpc":"2.0","id":10,"method":"initialize","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/list","params":{}}"#,
        "\n"
    );
    let mut output = Vec::new();
    let client = reqwest::Client::new();
    run_mcp_stdio(
        &format!("http://{addr}/mcp"),
        input.as_bytes(),
        &mut output,
        &client,
    )
    .await
    .expect("json mode succeeds");

    assert!(
        deleted.load(Ordering::SeqCst),
        "expected DELETE with Mcp-Session-Id on stdin EOF"
    );

    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    let v1: Value = serde_json::from_str(lines[0]).unwrap();
    let v2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(v1["id"], 10);
    assert_eq!(v2["id"], 11);
    assert_eq!(v2["result"]["echo"], "tools/list");

    handle.abort();
}

#[tokio::test]
async fn mcp_stdio_emits_valid_jsonrpc_error_and_returns_err_when_unreachable() {
    // Bind and immediately drop a listener to guarantee an unused refused port.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = listener.local_addr().unwrap();
    drop(listener);

    let input = r#"{"jsonrpc":"2.0","id":99,"method":"initialize","params":{}}"#.to_string() + "\n";
    let mut output = Vec::new();
    let client = reqwest::Client::new();

    let res = run_mcp_stdio(
        &format!("http://{dead_addr}/mcp"),
        input.as_bytes(),
        &mut output,
        &client,
    )
    .await;

    assert!(
        res.is_err(),
        "expected transport error for unreachable /mcp"
    );
    let text = String::from_utf8(output).expect("utf8 stdout");
    let line = text.lines().next().expect("JSON-RPC error frame on stdout");
    let err_frame: Value = serde_json::from_str(line).expect("valid JSON-RPC error object");
    assert_eq!(err_frame["jsonrpc"], "2.0");
    assert_eq!(err_frame["id"], 99);
    assert!(err_frame["error"]["code"].as_i64().is_some());
    assert!(err_frame["error"]["message"]
        .as_str()
        .is_some_and(|m| !m.is_empty()));
}

#[tokio::test]
async fn mcp_stdio_emits_jsonrpc_error_on_invalid_utf8_truncated_json_and_oversized_body() {
    let app = Router::new()
        .route(
            "/invalid-utf8",
            post(|| async {
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    vec![0xff_u8, 0xfe, 0xfd],
                )
            }),
        )
        .route(
            "/truncated-json",
            post(|| async {
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    r#"{"jsonrpc":"2.0","id":77,"result":"#,
                )
            }),
        )
        .route(
            "/oversized-body",
            post(|| async {
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    vec![b' '; 4 * 1024 * 1024 + 64],
                )
            }),
        )
        .route(
            "/bad-sse",
            post(|| async {
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    vec![b'd', b'a', b't', b'a', b':', b' ', 0xff, b'\n', b'\n'],
                )
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::new();
    for (path, req_id) in [
        ("/invalid-utf8", json!(101)),
        ("/truncated-json", json!("req-trunc")),
        ("/oversized-body", json!(202)),
        ("/bad-sse", json!(303)),
    ] {
        let input = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "tools/list",
            "params": {}
        })
        .to_string()
            + "\n";
        let mut output = Vec::new();
        let res = run_mcp_stdio(
            &format!("http://{addr}{path}"),
            input.as_bytes(),
            &mut output,
            &client,
        )
        .await;

        assert!(res.is_err(), "expected Err for {path}");
        let text = String::from_utf8(output).expect("utf8 stdout");
        let line = text
            .lines()
            .next()
            .unwrap_or_else(|| panic!("expected JSON-RPC error line for {path}"));
        let err_frame: Value = serde_json::from_str(line).expect("valid JSON-RPC error object");
        assert_eq!(err_frame["jsonrpc"], "2.0");
        assert_eq!(err_frame["id"], req_id);
        assert_eq!(err_frame["error"]["code"], -32000);
        assert!(err_frame["error"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty()));
    }

    handle.abort();
}
