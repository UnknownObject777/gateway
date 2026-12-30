use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gw_bots::{
    BotKind, CreateProposalInput, DiclPromotionPayload, InMemoryDiclPromotionSink,
    ProposalCategory, ProposalStatus, ProposalStore,
};
use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use serde_json::{json, Value};
use tempfile::TempDir;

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

#[test]
fn same_file_sqlite_dicl_promotion_failure_executes_compensating_rollback_to_pending() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let dicl_sink = Arc::new(InMemoryDiclPromotionSink::new());
    let store = ProposalStore::open(&db_path, Arc::new(SecretRedactor::new()))
        .expect("open file store")
        .with_dicl_sink(Arc::clone(&dicl_sink) as Arc<_>);

    let payload = DiclPromotionPayload {
        project_id: "default".to_string(),
        scene: Some(WorkflowScene::Refactor),
        title: "Rollback test exemplar".to_string(),
        trigger_condition: "sqlite lock".to_string(),
        error_pattern: "SQLITE_BUSY".to_string(),
        recommended_fix: "Release Immediate tx before sink".to_string(),
        negative_snippet: "nested write tx".to_string(),
        positive_snippet: "claim + compensating rollback".to_string(),
        anchor_paths: Vec::new(),
        classification: ProjectClassification::InternalL2,
    };
    let created = store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_dicl_comp_rb".to_string()),
                bot_kind: BotKind::FlywheelEval,
                category: ProposalCategory::DiclPromotion,
                title: "Compensating rollback DICL test".to_string(),
                summary: "Ensures sink failure reverts status to pending".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&payload).expect("json")),
                diff: "+ claim + compensating rollback".to_string(),
            },
            1_700_000_000_000,
        )
        .expect("create proposal");

    dicl_sink.set_fail_next(true);
    let err = store
        .approve_proposal(&created.id, 1_700_000_000_500)
        .expect_err("sink failure must propagate");
    assert!(err.to_string().contains("simulated"));

    let after_fail = store
        .get_proposal(&created.id)
        .expect("fetch after rollback");
    assert_eq!(after_fail.status, ProposalStatus::Pending);
    assert!(after_fail.decided_at_ms.is_none());
    assert_eq!(dicl_sink.records().len(), 0);

    // Subsequent retry promotes cleanly!
    let approved = store
        .approve_proposal(&created.id, 1_700_000_000_900)
        .expect("retry approve");
    assert_eq!(approved.status, ProposalStatus::Approved);
    assert_eq!(approved.decided_at_ms, Some(1_700_000_000_900));
    assert_eq!(dicl_sink.records().len(), 1);
}

#[tokio::test]
async fn gw_serve_with_bots_disabled_still_serves_200_on_bots_status_and_persisted_proposals() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("bots_disabled.db");
    let skills_dir = tmp.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("mkdir skills");

    // Pre-seed a pending proposal in SQLite before starting `gw serve` with `bots.enabled: false`
    let seeded_store =
        ProposalStore::open(&db_path, Arc::new(SecretRedactor::new())).expect("seed store");
    seeded_store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_persisted_when_disabled".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Persisted proposal visible when bots disabled".to_string(),
                summary: "Console must not 503 when bots.enabled = false".to_string(),
                classification: ProjectClassification::PublicL1,
                target_path: None,
                proposed_content: Some(
                    json!({
                        "track_id": "nvidia_nim",
                        "priority_override": 5,
                        "demoted": false,
                        "reason": "test"
                    })
                    .to_string(),
                ),
                diff: "+ priority_override: 5".to_string(),
            },
            1_700_000_000_000,
        )
        .expect("seed proposal");
    drop(seeded_store);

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
  enabled: false
"#,
        db_path.display().to_string().replace('\\', "/"),
        skills_dir.display().to_string().replace('\\', "/"),
    );
    std::fs::write(&cfg_path, yaml).expect("write cfg");

    let bind_addr = free_addr();
    let child = Command::new(gw_bin())
        .args([
            "serve",
            "--config",
            &cfg_path.display().to_string(),
            "--bind",
            &bind_addr.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gw serve");
    let _guard = ChildGuard { child };

    let client = reqwest::Client::new();
    let base_url = format!("http://{bind_addr}");
    let mut healthy = false;
    for _ in 0..80 {
        if let Ok(resp) = client.get(format!("{base_url}/healthz")).send().await {
            if resp.status().is_success() {
                healthy = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(healthy, "gw serve did not become healthy");

    let status_resp = client
        .get(format!("{base_url}/api/bots/status"))
        .send()
        .await
        .expect("GET /api/bots/status");
    assert_eq!(status_resp.status(), 200);
    let status_json: Value = status_resp.json().await.expect("status json");
    assert_eq!(status_json["enabled"], false);
    assert_eq!(status_json["pending_proposals"], 1);

    let props_resp = client
        .get(format!("{base_url}/api/bots/proposals"))
        .send()
        .await
        .expect("GET /api/bots/proposals");
    assert_eq!(props_resp.status(), 200);
    let props_json: Value = props_resp.json().await.expect("proposals json");
    let arr = props_json["proposals"].as_array().expect("proposals array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], "prop_persisted_when_disabled");
}
