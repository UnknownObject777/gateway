use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::Duration;

use gw_core::{
    ActiveTier, ProjectClassification, RouteTrustLevel, TelemetryEvent, TelemetrySink,
    TrackHealthRegistry, WorkflowScene,
};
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

async fn verify_gateway_http_endpoints(client: &reqwest::Client, base_url: &str) {
    let health: Value = client
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .expect("healthz")
        .json()
        .await
        .expect("healthz json");
    assert_eq!(health["status"], "ok");

    let models: Value = client
        .get(format!("{base_url}/v1/models"))
        .send()
        .await
        .expect("models")
        .json()
        .await
        .expect("models json");
    assert_eq!(models["object"], "list");
    assert_ne!(
        models["data"].as_array().expect("models array").as_slice(),
        &[] as &[Value]
    );

    let console_resp = client
        .get(format!("{base_url}/console"))
        .send()
        .await
        .expect("console");
    assert!(console_resp.status().is_success());
    let console_html = console_resp.text().await.expect("console text");
    if gw_proxy::has_embedded_spa() {
        assert!(console_html.contains("<div id=\"app\"></div>"));
        assert!(console_html.contains("Agentic AI Gateway"));
    } else {
        assert!(console_html.contains("Observability Console"));
    }

    let chat_resp = client
        .post(format!("{base_url}/v1/chat/completions"))
        .json(&json!({
            "model": "flagship-default",
            "messages": [{ "role": "user", "content": "private-prompt-marker dummy-cli-e2e-upstream-secret-01" }],
            "stream": false
        }))
        .send()
        .await
        .expect("chat completions");
    assert!(chat_resp.status().is_success());
    let chat_json: Value = chat_resp.json().await.expect("chat json");
    assert_eq!(
        chat_json["choices"][0]["message"]["content"],
        "ok-from-mock"
    );
}

fn verify_mcp_stdio_roundtrip(base_url: &str) {
    let mut stdio_child = Command::new(gw_bin())
        .args(["mcp-stdio", "--url", &format!("{base_url}/mcp")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gw mcp-stdio");

    {
        let mut stdin = stdio_child.stdin.take().expect("stdin");
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "cli-e2e", "version": "0.1.0" }
            }
        });
        writeln!(stdin, "{init_req}").expect("write init");
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        writeln!(stdin, "{notif}").expect("write notif");
        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "gateway_health",
                "arguments": {}
            }
        });
        writeln!(stdin, "{call_req}").expect("write call");
        stdin.flush().expect("flush");
    }

    let stdout = stdio_child.stdout.take().expect("stdout");
    let lines: Vec<String> = BufReader::new(stdout)
        .lines()
        .map(|l| l.expect("line"))
        .collect();
    let stdio_status = stdio_child.wait().expect("wait mcp-stdio");
    assert!(stdio_status.success(), "gw mcp-stdio exited non-zero");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("\"id\":2") && l.contains("gateway")),
        "expected gateway_health response in mcp-stdio output: {lines:?}"
    );
}

#[tokio::test]
async fn gw_serve_hosts_proxy_mcp_console_and_mcp_stdio_forwards_calls() {
    let (_, stderr) = serve_roundtrip(&[]).await;
    assert!(!stderr.contains("trace status="));
    assert!(!stderr.contains("trace requests="));
    assert!(!stderr.contains("\"latency_ms\""));
}

#[tokio::test]
async fn gw_serve_trace_printer_json_emits_only_request_metadata() {
    let (stdout, stderr) = serve_roundtrip(&["--trace-printer", "json"]).await;
    assert!(!stderr.contains("dummy-cli-e2e-upstream-secret-01"));
    assert!(!stderr.contains("private-prompt-marker"));
    assert!(!stderr.contains("ok-from-mock"));
    assert!(!stdout.contains("\"latency_ms\""));
    let events: Vec<Value> = stderr
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event.get("latency_ms").is_some())
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].as_object().expect("object").len(), 6);
    assert_eq!(events[0]["status"], 200);
    assert_eq!(events[0]["track"], "mock_track");
    assert_eq!(events[0]["tokens"], 16);
}

async fn serve_roundtrip(extra_args: &[&str]) -> (String, String) {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-test-1",
            "object": "chat.completion",
            "model": "deepseek-ai/deepseek-v3.2",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "ok-from-mock" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 4, "total_tokens": 16 }
        })))
        .mount(&upstream)
        .await;

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("data").join("gateway.db");
    let config_path = tmp.path().join("gateway.yaml");
    let config_yaml = format!(
        r#"server:
  bind_addr: "127.0.0.1:8787"
storage:
  sqlite_path: "{}"
vault:
  allow_env_fallback: true
  env_mappings:
    mock_track: "GW_CLI_TEST_UPSTREAM_KEY"
skills_dirs:
  - "{}"
tracks:
  - id: "mock_track"
    provider: "nvidia_nim"
    base_url: "{}/v1"
    api_key_ref: "vault://mock_track"
    trust_level: "verified_3rd"
    tier: "flagship_minimal"
    stream_options_mode: "never"
    priority: 1
model_aliases:
  flagship-default:
    track: "mock_track"
    upstream_model: "deepseek-ai/deepseek-v3.2"
"#,
        db_path.display().to_string().replace('\\', "/"),
        tmp.path()
            .join("skills")
            .display()
            .to_string()
            .replace('\\', "/"),
        upstream.uri()
    );
    std::fs::write(&config_path, config_yaml).expect("write config");

    let addr = free_addr();
    // An unread pipe can block the child before the health endpoint is ready.
    let stdout = tmp.path().join("stdout.log");
    let stderr = tmp.path().join("stderr.log");
    let mut child = Command::new(gw_bin())
        .args([
            "serve",
            "--config",
            &config_path.display().to_string(),
            "--bind",
            &addr.to_string(),
        ])
        .args(extra_args)
        .env(
            "GW_CLI_TEST_UPSTREAM_KEY",
            "dummy-cli-e2e-upstream-secret-01",
        )
        .stdout(std::fs::File::create(&stdout).expect("stdout"))
        .stderr(std::fs::File::create(&stderr).expect("stderr"))
        .spawn()
        .expect("spawn gw serve");

    let client = reqwest::Client::new();
    let base_url = format!("http://{addr}");
    let ready = wait_until_ready(&client, &base_url).await;
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(ready, "gw serve did not become ready on {base_url}");

    verify_gateway_http_endpoints(&client, &base_url).await;
    verify_mcp_stdio_roundtrip(&base_url);

    // The printer runs on the SQLite worker before the batch commits.
    for _ in 0..50 {
        if TelemetrySink::read_snapshot_from_db(&db_path).is_ok_and(|s| s.total_requests > 0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = child.kill();
    child.wait().expect("wait for gw");
    (
        std::fs::read_to_string(stdout).expect("stdout"),
        std::fs::read_to_string(stderr).expect("stderr"),
    )
}

async fn wait_until_ready(client: &reqwest::Client, base_url: &str) -> bool {
    for _ in 0..40 {
        if client
            .get(format!("{base_url}/healthz"))
            .send()
            .await
            .is_ok_and(|resp| resp.status().is_success())
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[test]
fn gw_attach_cli_dry_run_and_apply_preserve_existing_configs() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let dsh_home = tmp.path().join("dsh_home");
    std::fs::create_dir_all(home.join(".codex")).expect("codex dir");
    std::fs::create_dir_all(home.join(".gemini")).expect("gemini dir");
    std::fs::create_dir_all(&dsh_home).expect("dsh dir");

    std::fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"existing_claude":{"command":"npx","args":["foo"]}},"theme":"dark"}"#,
    )
    .expect("write claude");
    std::fs::write(
        home.join(".codex").join("config.toml"),
        "# user comment\nmodel = \"o3\"\n\n[mcp_servers.existing_codex]\ncommand = \"uvx\"\n",
    )
    .expect("write codex");
    std::fs::write(
        home.join(".gemini").join("settings.json"),
        r#"{"mcpServers":{"existing_gemini":{"command":"node"}},"selectedAuthType":"oauth"}"#,
    )
    .expect("write gemini");

    let plugin_path = tmp.path().join("dist").join("index.js");

    let dry = Command::new(gw_bin())
        .args([
            "attach",
            "--detect",
            "--dry-run",
            "--dsh-home",
            &dsh_home.display().to_string(),
            "--gateway-url",
            "http://127.0.0.1:8787",
            "--plugin-path",
            &plugin_path.display().to_string(),
        ])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .expect("run attach dry-run");
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!dsh_home.join("cordis.patch.yml").exists());

    let apply = Command::new(gw_bin())
        .args([
            "attach",
            "--detect",
            "--apply",
            "--dsh-home",
            &dsh_home.display().to_string(),
            "--gateway-url",
            "http://127.0.0.1:8787",
            "--plugin-path",
            &plugin_path.display().to_string(),
        ])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .expect("run attach apply");
    assert!(
        apply.status.success(),
        "apply failed: {}",
        String::from_utf8_lossy(&apply.stderr)
    );

    let patch_text =
        std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch");
    assert!(!patch_text.contains("apiKeyEnv"));
    assert!(patch_text.contains("@deepseek-ai/dsh-llm-pi-ai/provider"));
    assert!(patch_text.contains("http://127.0.0.1:8787/v1"));

    let claude_json: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).expect("claude"))
            .expect("claude json");
    assert!(claude_json["mcpServers"]["existing_claude"].is_object());
    assert!(claude_json["mcpServers"]["gateway"].is_object());

    let codex_toml =
        std::fs::read_to_string(home.join(".codex").join("config.toml")).expect("codex");
    assert!(codex_toml.contains("# user comment"));
    assert!(codex_toml.contains("[mcp_servers.existing_codex]"));
    assert!(codex_toml.contains("[mcp_servers.gateway]"));

    let gemini_json: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".gemini").join("settings.json")).expect("gemini"),
    )
    .expect("gemini json");
    assert!(gemini_json["mcpServers"]["existing_gemini"].is_object());
    assert!(gemini_json["mcpServers"]["gateway"].is_object());
}

#[tokio::test]
async fn gw_report_outputs_json_and_terminal_from_seeded_db() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let registry = std::sync::Arc::new(TrackHealthRegistry::new(["nvidia_nim".to_string()]));
    let sink = TelemetrySink::open(&db_path, registry).expect("open sink");
    sink.record_non_blocking(TelemetryEvent {
        created_at_ms: 1_700_000_000_000,
        workflow_run_id: Some("wf_report_1".to_string()),
        workflow_scene: WorkflowScene::Refactor,
        project_classification: ProjectClassification::InternalL2,
        track_id: "nvidia_nim".to_string(),
        route_trust_level: RouteTrustLevel::Verified3rd,
        active_tier: ActiveTier::FlagshipMinimal,
        model: "deepseek-ai/deepseek-v3.2".to_string(),
        status_code: 200,
        prompt_tokens: 1000,
        completion_tokens: 250,
        cached_tokens: 400,
        reasoning_tokens: 0,
        usage_estimated: false,
        estimated_cost_usd: 0.0012,
        estimated_savings_usd: 0.0004,
        redactions_count: 2,
        latency_ms: 150,
        error_code: None,
    });
    sink.flush().await.expect("flush");
    drop(sink);

    let json_out = Command::new(gw_bin())
        .args(["report", "--db", &db_path.display().to_string(), "--json"])
        .output()
        .expect("run gw report --json");
    assert!(json_out.status.success());
    let parsed: Value = serde_json::from_slice(&json_out.stdout).expect("report json");
    assert_eq!(parsed["total_requests"], 1);
    assert_eq!(parsed["prompt_tokens"], 1000);
    assert_eq!(parsed["completion_tokens"], 250);
    assert_eq!(parsed["cached_tokens"], 400);
    assert_eq!(parsed["redactions_count"], 2);
    assert_eq!(parsed["tracks"][0]["track_id"], "nvidia_nim");

    let text_out = Command::new(gw_bin())
        .args(["report", "--db", &db_path.display().to_string()])
        .output()
        .expect("run gw report");
    assert!(text_out.status.success());
    let text = String::from_utf8(text_out.stdout).expect("utf8");
    assert!(text.contains("nvidia_nim"));
    assert!(text.contains("1000"));
}

#[test]
fn gw_secret_check_reports_missing_without_leaking_and_exits_nonzero() {
    let out = Command::new(gw_bin())
        .args(["secret", "check", "nonexistent_gw_cli_key_999"])
        .output()
        .expect("run gw secret check");
    assert!(!out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("missing"));
}

#[test]
fn gw_secret_check_resolves_nvidia_nim_via_example_config_env_mappings_without_leaking() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonicalize repo root");
    let example_config = repo_root.join("configs").join("gateway.example.yaml");
    assert!(
        example_config.exists(),
        "expected example config at {}",
        example_config.display()
    );

    let dummy_env_secret = "dummy-nvidia-nim-cli-e2e-secret-42";
    let env_out = Command::new(gw_bin())
        .current_dir(&repo_root)
        .args(["secret", "check", "nvidia_nim"])
        .env("NVIDIA_API_KEY", dummy_env_secret)
        .output()
        .expect("run gw secret check nvidia_nim");
    assert!(
        env_out.status.success(),
        "gw secret check nvidia_nim failed: {}",
        String::from_utf8_lossy(&env_out.stderr)
    );
    let env_stdout = String::from_utf8(env_out.stdout).expect("utf8");
    let env_stderr = String::from_utf8(env_out.stderr).expect("utf8");
    assert!(
        env_stdout.contains("vault://nvidia_nim: ok"),
        "unexpected stdout: {env_stdout}"
    );
    assert!(!env_stdout.contains(dummy_env_secret));
    assert!(!env_stderr.contains(dummy_env_secret));

    let tmp = TempDir::new().expect("tempdir");
    let dummy_dotenv_secret = "dummy-nvidia-nim-dotenv-e2e-secret-84";
    std::fs::write(
        tmp.path().join(".env"),
        format!("NVIDIA_API_KEY=\"{dummy_dotenv_secret}\"\n"),
    )
    .expect("write .env");

    let cfg_out = Command::new(gw_bin())
        .current_dir(tmp.path())
        .args([
            "secret",
            "--config",
            &example_config.display().to_string(),
            "check",
            "nvidia_nim",
        ])
        .env_remove("NVIDIA_API_KEY")
        .output()
        .expect("run gw secret --config check nvidia_nim");
    assert!(
        cfg_out.status.success(),
        "gw secret --config check nvidia_nim failed: {}",
        String::from_utf8_lossy(&cfg_out.stderr)
    );
    let cfg_stdout = String::from_utf8(cfg_out.stdout).expect("utf8");
    let cfg_stderr = String::from_utf8(cfg_out.stderr).expect("utf8");
    assert!(
        cfg_stdout.contains("vault://nvidia_nim: ok"),
        "unexpected stdout: {cfg_stdout}"
    );
    assert!(!cfg_stdout.contains(dummy_dotenv_secret));
    assert!(!cfg_stderr.contains(dummy_dotenv_secret));
}

#[test]
fn gw_mcp_stdio_exits_nonzero_with_jsonrpc_error_when_unreachable() {
    let dead_addr = free_addr();
    let mut child = Command::new(gw_bin())
        .args(["mcp-stdio", "--url", &format!("http://{dead_addr}/mcp")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gw mcp-stdio");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        let req = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "initialize",
            "params": {}
        });
        writeln!(stdin, "{req}").expect("write");
        stdin.flush().expect("flush");
    }

    let output = child.wait_with_output().expect("wait");
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    let frame: Value = serde_json::from_str(stdout.trim()).expect("jsonrpc error frame");
    assert_eq!(frame["id"], 99);
    assert_eq!(frame["error"]["code"], -32000);
}

async fn seed_report_db(db_path: &std::path::Path, track_id: &str) {
    let registry = std::sync::Arc::new(TrackHealthRegistry::new([track_id.to_string()]));
    let sink = TelemetrySink::open(db_path, registry).expect("open sink");
    sink.record_non_blocking(TelemetryEvent {
        created_at_ms: 1_700_000_000_000,
        workflow_run_id: Some("wf_i18n_report_1".to_string()),
        workflow_scene: WorkflowScene::Refactor,
        project_classification: ProjectClassification::InternalL2,
        track_id: track_id.to_string(),
        route_trust_level: RouteTrustLevel::Verified3rd,
        active_tier: ActiveTier::FlagshipMinimal,
        model: "deepseek-ai/deepseek-v3.2".to_string(),
        status_code: 200,
        prompt_tokens: 1000,
        completion_tokens: 250,
        cached_tokens: 400,
        reasoning_tokens: 0,
        usage_estimated: false,
        estimated_cost_usd: 0.0012,
        estimated_savings_usd: 0.0004,
        redactions_count: 2,
        latency_ms: 150,
        error_code: None,
    });
    sink.flush().await.expect("flush");
}

fn assert_zh_report_output(stdout: &str, context: &str) {
    assert!(
        stdout.contains("=== Agentic AI Gateway 遥测战报 ==="),
        "{context}: missing zh header: {stdout}"
    );
    assert!(
        stdout.contains("总请求数             : 1"),
        "{context}: missing total requests: {stdout}"
    );
    assert!(
        stdout.contains("Token（输入/输出/缓存）: 1000 / 250 / 400"),
        "{context}: missing token breakdown: {stdout}"
    );
    assert!(
        stdout.contains("估算成本（USD）      : $0.001200"),
        "{context}: missing USD cost: {stdout}"
    );
    assert!(
        stdout.contains("估算节省（USD）      : $0.000400"),
        "{context}: missing USD savings: {stdout}"
    );
    assert!(
        stdout.contains("密钥脱敏次数         : 2"),
        "{context}: missing redactions count: {stdout}"
    );
    assert!(
        stdout.contains(
            "  - nvidia_nim | 状态=健康 | 已配置=是 | 请求=1 | 失败=0 | 连续失败=0 | 最近错误=-"
        ),
        "{context}: missing localized track line: {stdout}"
    );
}

#[tokio::test]
async fn gw_report_supports_bilingual_output_precedence_and_json_invariance() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    seed_report_db(&db_path, "nvidia_nim").await;
    let db_str = db_path.display().to_string();

    // 1. Default `gw report` (with GW_LANG removed) emits English terminal report.
    let default_out = Command::new(gw_bin())
        .args(["report", "--db", &db_str])
        .env_remove("GW_LANG")
        .output()
        .expect("run default gw report");
    assert!(default_out.status.success());
    let default_text = String::from_utf8(default_out.stdout).expect("utf8");
    assert!(default_text.contains("=== Agentic AI Gateway Telemetry Report ==="));
    assert!(default_text.contains("Estimated Cost (USD) : $0.001200"));
    assert!(default_text.contains("Estimated Savings    : $0.000400"));
    assert!(default_text.contains(
        "  - nvidia_nim | state=healthy | configured=true | reqs=1 | failed=0 | streak=0 | last_err=-"
    ));

    // 2. `--lang zh`, `GW_LANG=zh-CN`, and `GW_LANG=zh_CN` emit Chinese terminal report.
    let flag_zh = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--lang", "zh"])
        .env_remove("GW_LANG")
        .output()
        .expect("run gw report --lang zh");
    assert!(flag_zh.status.success());
    assert_zh_report_output(
        &String::from_utf8(flag_zh.stdout).expect("utf8"),
        "--lang zh",
    );

    for env_val in ["zh-CN", "zh_CN"] {
        let env_zh = Command::new(gw_bin())
            .args(["report", "--db", &db_str])
            .env("GW_LANG", env_val)
            .output()
            .expect("run GW_LANG gw report");
        assert!(env_zh.status.success(), "GW_LANG={env_val} failed");
        assert_zh_report_output(
            &String::from_utf8(env_zh.stdout).expect("utf8"),
            &format!("GW_LANG={env_val}"),
        );
    }

    // 3. `--lang en` overrides `GW_LANG=zh-CN`.
    let override_en = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--lang", "en"])
        .env("GW_LANG", "zh-CN")
        .output()
        .expect("run gw report --lang en overriding GW_LANG");
    assert!(override_en.status.success());
    let override_text = String::from_utf8(override_en.stdout).expect("utf8");
    assert!(override_text.contains("=== Agentic AI Gateway Telemetry Report ==="));
    assert!(!override_text.contains("遥测战报"));

    // 4. `--json` stdout is byte-identical across `--lang en`, `--lang zh`, and `GW_LANG=zh-CN`.
    let json_en = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--json", "--lang", "en"])
        .env_remove("GW_LANG")
        .output()
        .expect("run gw report --json --lang en");
    let json_zh = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--json", "--lang", "zh"])
        .env_remove("GW_LANG")
        .output()
        .expect("run gw report --json --lang zh");
    let json_env_zh = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--json"])
        .env("GW_LANG", "zh-CN")
        .output()
        .expect("run GW_LANG=zh-CN gw report --json");

    assert!(json_en.status.success());
    assert!(json_zh.status.success());
    assert!(json_env_zh.status.success());
    assert_eq!(json_zh.stdout, json_en.stdout);
    assert_eq!(json_env_zh.stdout, json_en.stdout);

    let parsed: Value = serde_json::from_slice(&json_en.stdout).expect("valid json");
    assert_eq!(parsed["total_requests"], 1);
    assert_eq!(parsed["tracks"][0]["track_id"], "nvidia_nim");
}

#[test]
fn gw_cli_rejects_invalid_lang_fail_closed() {
    let tmp = TempDir::new().expect("tempdir");
    let db_str = tmp.path().join("absent.db").display().to_string();
    let dead_bind = free_addr().to_string();

    let report_flag_err = Command::new(gw_bin())
        .args(["report", "--db", &db_str, "--lang", "fr"])
        .env_remove("GW_LANG")
        .output()
        .expect("run gw report --lang fr");
    assert!(!report_flag_err.status.success());
    assert!(String::from_utf8_lossy(&report_flag_err.stderr).contains("unsupported --lang"));

    let report_env_err = Command::new(gw_bin())
        .args(["report", "--db", &db_str])
        .env("GW_LANG", "fr")
        .output()
        .expect("run GW_LANG=fr gw report");
    assert!(!report_env_err.status.success());
    assert!(String::from_utf8_lossy(&report_env_err.stderr).contains("GW_LANG"));

    let serve_flag_err = Command::new(gw_bin())
        .current_dir(tmp.path())
        .args(["serve", "--bind", &dead_bind, "--lang", "fr"])
        .env_remove("GW_LANG")
        .output()
        .expect("run gw serve --lang fr");
    assert!(!serve_flag_err.status.success());
    assert!(String::from_utf8_lossy(&serve_flag_err.stderr).contains("unsupported --lang"));

    let serve_env_err = Command::new(gw_bin())
        .current_dir(tmp.path())
        .args(["serve", "--bind", &dead_bind])
        .env("GW_LANG", "fr")
        .output()
        .expect("run GW_LANG=fr gw serve");
    assert!(!serve_env_err.status.success());
    assert!(String::from_utf8_lossy(&serve_env_err.stderr).contains("GW_LANG"));
}

#[tokio::test]
async fn gw_report_redacts_env_mapped_secret_identically_in_en_and_zh() {
    let tmp = TempDir::new().expect("tempdir");
    let configs_dir = tmp.path().join("configs");
    std::fs::create_dir_all(&configs_dir).expect("create configs dir");
    std::fs::write(
        configs_dir.join("gateway.example.yaml"),
        r#"vault:
  allow_env_fallback: true
  env_mappings:
    e2e_report_secret: "GW_E2E_REPORT_SECRET"
"#,
    )
    .expect("write gateway.example.yaml");

    let dummy_secret = "dummy-cli-report-e2e-secret-9988";
    let db_path = tmp.path().join("gateway.db");
    seed_report_db(&db_path, &format!("track_{dummy_secret}")).await;
    let db_str = db_path.display().to_string();

    for (lang, expected_header) in [
        ("en", "=== Agentic AI Gateway Telemetry Report ==="),
        ("zh", "=== Agentic AI Gateway 遥测战报 ==="),
    ] {
        let out = Command::new(gw_bin())
            .current_dir(tmp.path())
            .args(["report", "--db", &db_str, "--lang", lang])
            .env_remove("GW_LANG")
            .env("GW_E2E_REPORT_SECRET", dummy_secret)
            .output()
            .expect("run gw report with env secret");
        assert!(
            out.status.success(),
            "gw report --lang {lang} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).expect("utf8");
        let stderr = String::from_utf8(out.stderr).expect("utf8");
        assert!(stdout.contains(expected_header), "lang={lang}: {stdout}");
        assert!(
            stdout.contains("track_[GATEWAY_REDACTED_SECRET]"),
            "lang={lang} expected redaction marker: {stdout}"
        );
        assert!(
            !stdout.contains(dummy_secret),
            "lang={lang} leaked secret to stdout"
        );
        assert!(
            !stderr.contains(dummy_secret),
            "lang={lang} leaked secret to stderr"
        );
    }
}
