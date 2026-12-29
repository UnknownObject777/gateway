use std::sync::Arc;

use gw_bots::{BotEventBus, GatewayRuntimeEvent};
use gw_core::{MemoryConfig, ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_mcp::{mcp_router, ControlPlane, MemoryMcpPolicy};
use gw_memory::{
    DeterministicHashEmbedder, MemoryBackend, MemoryKind, RecordMemoryInput, SleepCycleWorker,
    SluiceWatermark, SqliteMemoryStore,
};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use gw_workflow::{ClaimCardInput, CreateCardInput, KanbanColumn, KanbanStore, MoveCardInput};
use serde_json::{json, Value};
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
    if frames.is_empty() {
        if let Ok(val) = serde_json::from_str::<Value>(body.trim()) {
            frames.push(val);
        }
    }
    frames
}

async fn post_mcp(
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

async fn init_session(client: &reqwest::Client, url: &str) -> String {
    let init_resp = post_mcp(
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
                "clientInfo": { "name": "m3-mcp-test", "version": "1.0" }
            }
        }),
    )
    .await;
    assert_eq!(init_resp.status(), 200);
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("mcp-session-id")
        .to_str()
        .expect("utf8")
        .to_string();
    let _ = init_resp.text().await;

    let notif = post_mcp(
        client,
        url,
        Some(&sid),
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(notif.status(), 202);
    sid
}

async fn call_tool(
    client: &reqwest::Client,
    url: &str,
    sid: &str,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let raw = post_mcp(
        client,
        url,
        Some(sid),
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
    .await
    .text()
    .await
    .expect("tool body");
    parse_sse_json_frames(&raw)
        .into_iter()
        .next()
        .expect("json-rpc frame")["result"]
        .clone()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn mcp_memory_tools_enforce_c1_read_ceiling_write_floor_lease_binding_and_redaction() {
    let redactor = Arc::new(SecretRedactor::new());
    let dummy_secret = "dummy-mcp-mem-secret-8899";
    redactor.register_secret(dummy_secret).expect("register");

    // 1. Default ControlPlane WITHOUT .with_memory() keeps exact 3 M1 tools
    let base_plane = ControlPlane::new("127.0.0.1:8787", Arc::clone(&redactor));
    assert!(base_plane.memory().is_none());
    let (base_url, base_handle) = spawn_mcp_server(&base_plane).await;
    let client = reqwest::Client::new();
    let base_sid = init_session(&client, &base_url).await;
    let base_tools_raw = post_mcp(
        &client,
        &base_url,
        Some(&base_sid),
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await
    .text()
    .await
    .expect("tools/list");
    let base_tools = parse_sse_json_frames(&base_tools_raw)[0]["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("name").to_string())
        .collect::<Vec<_>>();
    assert_eq!(base_tools.len(), 3);
    assert!(!base_tools.contains(&"memory_search".to_string()));
    base_handle.abort();

    // 2. Attach MemoryBackend + KanbanStore + BotEventBus + SleepCycleWorker
    let embedder = Arc::new(DeterministicHashEmbedder::default());
    let mem_store: Arc<dyn MemoryBackend> = Arc::new(
        SqliteMemoryStore::open_in_memory(Arc::clone(&redactor), embedder).expect("sqlite mem"),
    );

    // Pre-seed a SecretL3 memory directly in storage so we can prove MCP Verified3rd / InternalL2 ceiling blocks it
    mem_store
        .record_memory(RecordMemoryInput {
            id: Some("mem_l3_classified".to_string()),
            project_id: "default".to_string(),
            classification: ProjectClassification::SecretL3,
            kind: MemoryKind::Pitfall,
            scene: Some(WorkflowScene::Refactor),
            title: "Classified L3 Vault Architecture".to_string(),
            trigger_condition: "sqlite busy_timeout".to_string(),
            error_pattern: String::new(),
            recommended_fix: "Never expose L3 over Verified3rd MCP.".to_string(),
            negative_snippet: None,
            positive_snippet: None,
            anchor_paths: Vec::new(),
            now_ms: 1_700_000_000_000,
        })
        .await
        .expect("seed L3");

    let kanban = Arc::new(KanbanStore::open_in_memory().expect("kanban"));
    let event_bus = Arc::new(BotEventBus::new());
    let sleep_worker = SleepCycleWorker::spawn(Arc::clone(&mem_store), Arc::clone(&redactor));

    let policy = MemoryMcpPolicy::from(&MemoryConfig::default());
    assert_eq!(
        policy.mcp_max_classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(
        policy.mcp_min_write_classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(policy.mcp_trust_level, RouteTrustLevel::Verified3rd);

    let plane = ControlPlane::new("127.0.0.1:8787", Arc::clone(&redactor))
        .with_kanban(Arc::clone(&kanban))
        .with_memory(Arc::clone(&mem_store), policy)
        .with_bot_events(Arc::clone(&event_bus))
        .with_sleep_worker(sleep_worker.clone());
    assert!(plane.memory().is_some());

    let (url, handle) = spawn_mcp_server(&plane).await;
    let sid = init_session(&client, &url).await;

    let tools_raw = post_mcp(
        &client,
        &url,
        Some(&sid),
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }),
    )
    .await
    .text()
    .await
    .expect("tools/list");
    let tool_names = parse_sse_json_frames(&tools_raw)[0]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["name"].as_str().expect("name").to_string())
        .collect::<Vec<_>>();
    for expected in [
        "memory_search",
        "memory_record",
        "blackboard_post",
        "blackboard_list",
    ] {
        assert!(
            tool_names.contains(&expected.to_string()),
            "missing {expected}"
        );
    }

    // 3. [C1] Write Floor: attempting to downgrade write to public_L1 without L1 lease fails closed!
    let downgrade_res = call_tool(
        &client,
        &url,
        &sid,
        4,
        "memory_record",
        json!({
            "title": "Attempt downgrade",
            "trigger_condition": "sqlite",
            "recommended_fix": "fix",
            "project_classification": "public_L1"
        }),
    )
    .await;
    assert_eq!(downgrade_res["isError"], Value::Bool(true));
    assert_eq!(
        downgrade_res["structuredContent"]["kind"],
        "classification_downgrade_denied"
    );

    // Valid default write records at InternalL2 and scrubs secrets
    let rec_res = call_tool(
        &client,
        &url,
        &sid,
        5,
        "memory_record",
        json!({
            "title": format!("SQLite WAL pragma order {dummy_secret}"),
            "trigger_condition": "sqlite busy_timeout",
            "recommended_fix": "Execute busy_timeout before WAL",
            "kind": "pitfall",
            "scene": "refactor",
            "anchor_paths": ["crates/gw-memory/src/sqlite.rs"]
        }),
    )
    .await;
    assert_ne!(rec_res["isError"], Value::Bool(true));
    assert_eq!(
        rec_res["structuredContent"]["record"]["classification"],
        "internal_L2"
    );
    let rec_title = rec_res["structuredContent"]["record"]["title"]
        .as_str()
        .expect("title");
    assert!(!rec_title.contains(dummy_secret));
    assert!(rec_title.contains(REDACTION_MARKER));

    // 4. [C1] Read Ceiling: requesting secret_L3 fails closed with classification_ceiling_exceeded
    let ceiling_err = call_tool(
        &client,
        &url,
        &sid,
        6,
        "memory_search",
        json!({
            "query": "sqlite busy_timeout",
            "project_classification": "secret_L3"
        }),
    )
    .await;
    assert_eq!(ceiling_err["isError"], Value::Bool(true));
    assert_eq!(
        ceiling_err["structuredContent"]["kind"],
        "classification_ceiling_exceeded"
    );

    // Default read returns InternalL2 memory and strictly excludes SecretL3 memory
    let search_ok = call_tool(
        &client,
        &url,
        &sid,
        7,
        "memory_search",
        json!({ "query": "sqlite busy_timeout" }),
    )
    .await;
    let entries = search_ok["structuredContent"]["entries"]
        .as_array()
        .expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["record"]["classification"], "internal_L2");

    // Unknown enum value fails closed with invalid_argument
    let bad_arg = call_tool(
        &client,
        &url,
        &sid,
        8,
        "memory_search",
        json!({ "query": "sqlite", "kind": "unknown_kind" }),
    )
    .await;
    assert_eq!(bad_arg["isError"], Value::Bool(true));
    assert_eq!(bad_arg["structuredContent"]["kind"], "invalid_argument");

    // 5. Card Lease binding: PublicL1 card lease binds Read Ceiling to PublicL1; invalid lease fails closed
    let bad_lease = call_tool(
        &client,
        &url,
        &sid,
        9,
        "blackboard_list",
        json!({ "lease_token": "lease_bogus_token_999" }),
    )
    .await;
    assert_eq!(bad_lease["isError"], Value::Bool(true));
    assert_eq!(bad_lease["structuredContent"]["kind"], "invalid_card_lease");

    kanban
        .create_card(
            CreateCardInput {
                id: Some("card_l1".to_string()),
                title: "L1 public docs task".to_string(),
                description: String::new(),
                column_state: Some(KanbanColumn::Ready),
                scene: WorkflowScene::Refactor,
                classification: ProjectClassification::PublicL1,
                depends_on: Vec::new(),
                max_review_rejections: None,
                origin_model_family: None,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("create L1 card");
    let (_, l1_lease) = kanban
        .claim_card(
            ClaimCardInput {
                card_id: "card_l1".to_string(),
                worktree_id: "wt_l1".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: None,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("claim L1 card");

    // With L1 lease, requesting internal_L2 read exceeds L1 ceiling!
    let l1_ceiling_err = call_tool(
        &client,
        &url,
        &sid,
        10,
        "memory_search",
        json!({
            "query": "sqlite",
            "lease_token": l1_lease,
            "project_classification": "internal_L2"
        }),
    )
    .await;
    assert_eq!(l1_ceiling_err["isError"], Value::Bool(true));
    assert_eq!(
        l1_ceiling_err["structuredContent"]["kind"],
        "classification_ceiling_exceeded"
    );

    // Blackboard post + list round-trip under L1 lease
    let bb_post = call_tool(
        &client,
        &url,
        &sid,
        11,
        "blackboard_post",
        json!({
            "worktree_id": "wt_l1",
            "summary": format!("Updated public docs ({dummy_secret})"),
            "lease_token": l1_lease,
            "affected_paths": ["docs/README.md"]
        }),
    )
    .await;
    assert_eq!(
        bb_post["structuredContent"]["entry"]["classification"],
        "public_L1"
    );
    assert!(bb_post["structuredContent"]["entry"]["summary"]
        .as_str()
        .expect("summary")
        .contains(REDACTION_MARKER));

    let bb_list = call_tool(
        &client,
        &url,
        &sid,
        12,
        "blackboard_list",
        json!({ "lease_token": l1_lease }),
    )
    .await;
    assert_eq!(
        bb_list["structuredContent"]["entries"]
            .as_array()
            .expect("bb entries")
            .len(),
        1
    );

    // 6. Kanban board_move(review_rejected: true) and board_complete publish BotEventBus + SleepCycleWorker events!
    kanban
        .move_card(
            MoveCardInput {
                card_id: "card_l1".to_string(),
                target_column: KanbanColumn::AiReview,
                lease_token: Some(l1_lease.clone()),
                origin_model_family: None,
                review_rejected: false,
                reason: None,
                operator_override: false,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("move to ai_review");

    let reject_res = call_tool(
        &client,
        &url,
        &sid,
        13,
        "board_move",
        json!({
            "card_id": "card_l1",
            "target_column": "in_progress",
            "lease_token": l1_lease,
            "review_rejected": true,
            "reason": "Missing code-anchor marker in docs"
        }),
    )
    .await;
    assert_ne!(reject_res["isError"], Value::Bool(true));

    kanban
        .move_card(
            MoveCardInput {
                card_id: "card_l1".to_string(),
                target_column: KanbanColumn::AiReview,
                lease_token: Some(l1_lease.clone()),
                origin_model_family: None,
                review_rejected: false,
                reason: None,
                operator_override: false,
            },
            KanbanStore::current_time_ms(),
        )
        .expect("move back to ai_review");

    let complete_res = call_tool(
        &client,
        &url,
        &sid,
        14,
        "board_complete",
        json!({
            "card_id": "card_l1",
            "lease_token": l1_lease,
            "summary": "Added missing code-anchor marker"
        }),
    )
    .await;
    assert_ne!(complete_res["isError"], Value::Bool(true));

    let bot_events = event_bus.drain_batch(16);
    assert!(bot_events.iter().any(|ev| matches!(
        ev,
        GatewayRuntimeEvent::KanbanReviewRejected { card_id, .. } if card_id == "card_l1"
    )));
    assert!(bot_events.iter().any(|ev| matches!(
        ev,
        GatewayRuntimeEvent::KanbanCardCompleted { card_id, .. } if card_id == "card_l1"
    )));

    sleep_worker.flush().await.expect("flush sleep worker");
    let distilled = mem_store
        .search_memories(gw_memory::MemorySearchQuery {
            watermark: SluiceWatermark::new(
                ProjectClassification::PublicL1,
                RouteTrustLevel::UntrustedRelay,
            ),
            query: String::new(),
            project_id: None,
            kinds: None,
            scene: None,
            include_stale: false,
            limit: 10,
        })
        .await
        .expect("query distilled L1 memories");
    assert!(
        distilled.len() >= 2,
        "expected ReviewRejected and CardCompleted distilled memories, got {}",
        distilled.len()
    );

    handle.abort();
}
