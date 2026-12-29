use std::sync::Arc;

use gw_bots::{BotEventBus, GatewayRuntimeEvent};
use gw_core::{MemoryConfig, ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_mcp::{mcp_router, ControlPlane, MemoryMcpPolicy};
use gw_memory::{
    DeterministicHashEmbedder, MemoryBackend, SleepCycleWorker, SluiceWatermark, SqliteMemoryStore,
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
                "clientInfo": { "name": "m3-mcp-leases", "version": "1.0" }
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
async fn mcp_memory_lease_binding_blackboard_and_kanban_distillation_taps() {
    let redactor = Arc::new(SecretRedactor::new());
    let dummy_secret = "dummy-mcp-lease-secret-7788";
    redactor.register_secret(dummy_secret).expect("register");

    let embedder = Arc::new(DeterministicHashEmbedder::default());
    let mem_store: Arc<dyn MemoryBackend> = Arc::new(
        SqliteMemoryStore::open_in_memory(Arc::clone(&redactor), embedder).expect("sqlite mem"),
    );
    let kanban = Arc::new(KanbanStore::open_in_memory().expect("kanban"));
    let event_bus = Arc::new(BotEventBus::new());
    let sleep_worker = SleepCycleWorker::spawn(Arc::clone(&mem_store), Arc::clone(&redactor));

    let plane = ControlPlane::new("127.0.0.1:8787", Arc::clone(&redactor))
        .with_kanban(Arc::clone(&kanban))
        .with_memory(
            Arc::clone(&mem_store),
            MemoryMcpPolicy::from(&MemoryConfig::default()),
        )
        .with_bot_events(Arc::clone(&event_bus))
        .with_sleep_worker(sleep_worker.clone());

    let (url, handle) = spawn_mcp_server(&plane).await;
    let client = reqwest::Client::new();
    let sid = init_session(&client, &url).await;

    // 1. Invalid lease fails closed with invalid_card_lease
    let bad_lease = call_tool(
        &client,
        &url,
        &sid,
        2,
        "blackboard_list",
        json!({ "lease_token": "lease_bogus_token_999" }),
    )
    .await;
    assert_eq!(bad_lease["isError"], Value::Bool(true));
    assert_eq!(bad_lease["structuredContent"]["kind"], "invalid_card_lease");

    // 2. PublicL1 card lease binds Read Ceiling and Write Floor to PublicL1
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

    let l1_ceiling_err = call_tool(
        &client,
        &url,
        &sid,
        3,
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

    let bb_post = call_tool(
        &client,
        &url,
        &sid,
        4,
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
        5,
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

    // 3. Kanban board_move(review_rejected: true) and board_complete publish BotEventBus + SleepCycleWorker events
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
        6,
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
        7,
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
