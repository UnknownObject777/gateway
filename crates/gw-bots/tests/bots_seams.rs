#![allow(clippy::too_many_lines)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gw_bots::{
    summarize_shadow_replay, AnchoredMemoryItem, BotError, BotEventBus, BotKind, BotRunRecord,
    CanaryProbeOutcome, CanaryProbeTarget, CanaryTransport, CreateProposalInput,
    DiclPromotionPayload, ForegroundActivityTracker, GatewayRuntimeEvent, HttpShadowReplayHook,
    InMemoryDiclPromotionSink, InMemoryMaintenanceTarget, InMemoryPseudonymRuleSink,
    InMemoryRouteOverrideSink, MockCanaryTransport, MockShadowReplayHook, ProposalCategory,
    ProposalStatus, ProposalStore, PseudonymRuleKind, PseudonymRulePayload, ReqwestCanaryTransport,
    RoutePolicyPayload, ScavengerBotRuntime, ScavengerPolicy, ShadowReplayCase, ShadowReplayResult,
    DEFAULT_BOT_EVENT_CAPACITY, DEFAULT_CANARY_TOKEN, DEFAULT_IDLE_QUIET_WINDOW_MS,
};
use gw_core::{
    ActiveTier, ProjectClassification, RouteTrustLevel, TrackCircuitState, TrackHealthRegistry,
    WorkflowScene,
};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use tempfile::TempDir;

#[test]
fn bot_event_bus_never_blocks_on_overflow_and_drains_fifo_batches() {
    assert_eq!(DEFAULT_BOT_EVENT_CAPACITY, 2048);

    let bus = BotEventBus::with_capacity(3);
    assert_eq!(bus.capacity(), 3);
    assert_eq!(bus.dropped_events(), 0);

    let e1 = GatewayRuntimeEvent::TelemetrySampled {
        track_id: "nvidia_nim".to_string(),
        prompt_tokens: 1200,
        cached_tokens: 900,
    };
    let e2 = GatewayRuntimeEvent::KanbanReviewRejected {
        card_id: "card_01".to_string(),
        classification: ProjectClassification::InternalL2,
        rejection_count: 2,
        reason: "missing unit test for edge case".to_string(),
    };
    let e3 = GatewayRuntimeEvent::OutboundPromptMirrored {
        workflow_run_id: Some("wf_1".to_string()),
        classification: ProjectClassification::InternalL2,
        track_id: "openrouter".to_string(),
        route_trust_level: RouteTrustLevel::UntrustedRelay,
        prompt_sample: "connect to billing.prod.corp".to_string(),
    };
    let e4 = GatewayRuntimeEvent::SpotEscalationRecovered {
        workflow_run_id: "wf_2".to_string(),
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::SecretL3,
        trigger_error: "borrow checker E0502".to_string(),
        failed_attempt: "let mut a = x.borrow_mut(); x.use_immut();".to_string(),
        flagship_fix: "scope mutable borrow before immutable read".to_string(),
    };

    assert!(bus.publish_non_blocking(e1.clone()));
    assert!(bus.publish_non_blocking(e2.clone()));
    assert!(bus.publish_non_blocking(e3.clone()));

    // 4th and 5th publish must return false immediately without blocking and increment dropped_events
    assert!(!bus.publish_non_blocking(e4.clone()));
    assert!(!bus.publish_non_blocking(e4.clone()));
    assert_eq!(bus.dropped_events(), 2);

    // Drain first 2 items in FIFO order
    let first_batch = bus.drain_batch(2);
    assert_eq!(first_batch, vec![e1, e2]);

    // Space is freed after drain so e4 can now enter
    assert!(bus.publish_non_blocking(e4.clone()));
    assert_eq!(bus.dropped_events(), 2);

    let second_batch = bus.drain_batch(10);
    assert_eq!(second_batch, vec![e3, e4]);
    assert_eq!(bus.drain_batch(10).len(), 0);
}

#[test]
fn foreground_activity_tracker_raii_and_scavenger_policy_quiet_window_backoff() {
    assert_eq!(DEFAULT_IDLE_QUIET_WINDOW_MS, 2_000);

    let fake_now = Arc::new(AtomicU64::new(10_000));
    let clock_ref = Arc::clone(&fake_now);
    let tracker =
        ForegroundActivityTracker::with_clock(Arc::new(move || clock_ref.load(Ordering::SeqCst)));
    let policy = ScavengerPolicy::default();

    // Idle before any foreground activity
    assert_eq!(tracker.inflight_requests(), 0);
    assert!(policy.can_scavenge(&tracker, 10_000));

    // Enter two overlapping foreground requests
    let guard_a = tracker.enter_foreground();
    assert_eq!(tracker.inflight_requests(), 1);
    assert_eq!(tracker.last_active_ms(), 10_000);
    assert!(!policy.can_scavenge(&tracker, 10_000));
    assert!(!policy.can_scavenge(&tracker, 25_000)); // still inflight -> never scavenge

    fake_now.store(10_500, Ordering::SeqCst);
    let guard_b = tracker.enter_foreground();
    assert_eq!(tracker.inflight_requests(), 2);
    assert_eq!(tracker.last_active_ms(), 10_500);

    // Drop first guard at t = 11_200; second request still inflight
    fake_now.store(11_200, Ordering::SeqCst);
    drop(guard_a);
    assert_eq!(tracker.inflight_requests(), 1);
    assert_eq!(tracker.last_active_ms(), 11_200);
    assert!(!policy.can_scavenge(&tracker, 15_000));

    // Drop second guard at t = 12_000 -> quiet window runs until 14_000
    fake_now.store(12_000, Ordering::SeqCst);
    drop(guard_b);
    assert_eq!(tracker.inflight_requests(), 0);
    assert_eq!(tracker.last_active_ms(), 12_000);

    assert!(!policy.can_scavenge(&tracker, 12_000));
    assert!(!policy.can_scavenge(&tracker, 13_999));
    assert!(policy.can_scavenge(&tracker, 14_000));
    assert!(policy.can_scavenge(&tracker, 15_500));
}

#[test]
fn proposal_store_scrubs_secrets_and_executes_four_category_approvals_and_rejections() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("gateway.db");
    let skills_dir = dir.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("create skills_dir");

    let redactor = Arc::new(SecretRedactor::new());
    let dummy_secret = "dummy-live-token-for-bot-scrub-9999";
    redactor.register_secret(dummy_secret).expect("register");

    let dicl_sink = Arc::new(InMemoryDiclPromotionSink::new());
    let pseudonym_sink = Arc::new(InMemoryPseudonymRuleSink::new());
    let route_sink = Arc::new(InMemoryRouteOverrideSink::new());

    let store = ProposalStore::open(&db_path, Arc::clone(&redactor))
        .expect("open store")
        .with_skills_dirs(vec![skills_dir.clone()])
        .with_dicl_sink(Arc::clone(&dicl_sink) as Arc<_>)
        .with_pseudonym_sink(Arc::clone(&pseudonym_sink) as Arc<_>)
        .with_route_override_sink(Arc::clone(&route_sink) as Arc<_>);

    // 1. skill_patch: creates new <skill_slug>/SKILL.md atomically and scrubs secrets
    let skill_prop = store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_skill_01".to_string()),
                bot_kind: BotKind::SkillSmith,
                category: ProposalCategory::SkillPatch,
                title: format!("Patch safe-edit skill ({dummy_secret})"),
                summary: format!("Add shell quoting rule without {dummy_secret}"),
                classification: ProjectClassification::InternalL2,
                target_path: Some("safe-edit/SKILL.md".to_string()),
                proposed_content: Some(format!("# Safe Edit\nNever leak {dummy_secret}\n")),
                diff: format!(
                    "--- /dev/null\n+++ b/safe-edit/SKILL.md\n+# Safe Edit {dummy_secret}\n"
                ),
            },
            1_700_000_000_100,
        )
        .expect("create skill proposal");

    assert_eq!(skill_prop.status, ProposalStatus::Pending);
    assert!(!skill_prop.title.contains(dummy_secret));
    assert!(skill_prop.title.contains(REDACTION_MARKER));
    assert!(!skill_prop.summary.contains(dummy_secret));
    assert!(!skill_prop.diff.contains(dummy_secret));
    assert!(skill_prop.created_at.ends_with('Z'));

    let approved_skill = store
        .approve_proposal("prop_skill_01", 1_700_000_000_500)
        .expect("approve skill_patch");
    assert_eq!(approved_skill.status, ProposalStatus::Approved);
    assert_eq!(approved_skill.decided_at_ms, Some(1_700_000_000_500));

    let written_skill = std::fs::read_to_string(skills_dir.join("safe-edit").join("SKILL.md"))
        .expect("read written SKILL.md");
    assert!(!written_skill.contains(dummy_secret));
    assert!(written_skill.contains(REDACTION_MARKER));

    // 2. dicl_promotion: rolls back to pending on sink failure, then promotes inheriting proposal classification
    let dicl_payload = DiclPromotionPayload {
        project_id: "proj_alpha".to_string(),
        scene: Some(WorkflowScene::Refactor),
        title: "Break borrow-check loop".to_string(),
        trigger_condition: "E0502 mutable/immutable conflict".to_string(),
        error_pattern: "cannot borrow as immutable".to_string(),
        recommended_fix: format!("Limit mutable borrow scope ({dummy_secret})"),
        negative_snippet: "let m = &mut s; println!(\"{s:?}\");".to_string(),
        positive_snippet: "{ let m = &mut s; m.touch(); } println!(\"{s:?}\");".to_string(),
        anchor_paths: vec!["src/lib.rs".to_string()],
        // Deliberately lower inside JSON payload to verify proposal.classification inheritance wins!
        classification: ProjectClassification::PublicL1,
    };
    store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_dicl_01".to_string()),
                bot_kind: BotKind::FlywheelEval,
                category: ProposalCategory::DiclPromotion,
                title: "Promote Spot Escalation fix".to_string(),
                summary: "Recovered refactor loop".to_string(),
                classification: ProjectClassification::SecretL3,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&dicl_payload).expect("json")),
                diff: "@@ -1 +1 @@\n-bad\n+good".to_string(),
            },
            1_700_000_001_000,
        )
        .expect("create dicl proposal");

    dicl_sink.set_fail_next(true);
    let err = store
        .approve_proposal("prop_dicl_01", 1_700_000_001_100)
        .expect_err("sink error must roll back approval");
    assert!(matches!(err, BotError::SinkFailed(_)));
    assert_eq!(
        store.get_proposal("prop_dicl_01").expect("fetch").status,
        ProposalStatus::Pending
    );

    let approved_dicl = store
        .approve_proposal("prop_dicl_01", 1_700_000_001_200)
        .expect("approve dicl_promotion");
    assert_eq!(approved_dicl.status, ProposalStatus::Approved);
    let promoted = dicl_sink.records();
    assert_eq!(promoted.len(), 1);
    assert_eq!(
        promoted[0].payload.classification,
        ProjectClassification::SecretL3
    );
    assert!(!promoted[0].payload.recommended_fix.contains(dummy_secret));

    // 3. pseudonym_rule: persists into approved_pseudonym_rules & notifies sink, rejecting control chars
    let prule_payload = PseudonymRulePayload {
        rule_kind: PseudonymRuleKind::Domain,
        pattern: "ledger-db.prod.corp".to_string(),
    };
    store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_prule_01".to_string()),
                bot_kind: BotKind::SecOpsAuditor,
                category: ProposalCategory::PseudonymRule,
                title: "Add internal domain ledger-db.prod.corp".to_string(),
                summary: "Detected off-path internal domain".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&prule_payload).expect("json")),
                diff: "+domain: ledger-db.prod.corp".to_string(),
            },
            1_700_000_002_000,
        )
        .expect("create pseudonym proposal");
    store
        .approve_proposal("prop_prule_01", 1_700_000_002_100)
        .expect("approve pseudonym_rule");
    let loaded_rules = store.load_approved_pseudonym_rules().expect("load rules");
    assert_eq!(loaded_rules.len(), 1);
    assert_eq!(loaded_rules[0].pattern, "ledger-db.prod.corp");
    assert_eq!(loaded_rules[0].rule_kind, PseudonymRuleKind::Domain);
    assert_eq!(pseudonym_sink.rules().len(), 1);

    // Control-char pseudonym pattern must fail closed and stay pending
    let bad_prule = PseudonymRulePayload {
        rule_kind: PseudonymRuleKind::Literal,
        pattern: "bad\nmultiline".to_string(),
    };
    store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_prule_bad".to_string()),
                bot_kind: BotKind::SecOpsAuditor,
                category: ProposalCategory::PseudonymRule,
                title: "Bad newline pattern".to_string(),
                summary: "Invalid".to_string(),
                classification: ProjectClassification::InternalL2,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&bad_prule).expect("json")),
                diff: "+bad".to_string(),
            },
            1_700_000_002_200,
        )
        .expect("create bad pseudonym proposal");
    assert!(store
        .approve_proposal("prop_prule_bad", 1_700_000_002_300)
        .is_err());
    assert_eq!(
        store.get_proposal("prop_prule_bad").expect("get").status,
        ProposalStatus::Pending
    );

    // 4. route_policy: persists into approved_route_overrides & notifies sink
    let route_payload = RoutePolicyPayload {
        track_id: "untrusted_openrouter".to_string(),
        priority_override: Some(900),
        demoted: true,
        reason: format!("Canary failed ({dummy_secret})"),
    };
    store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_route_01".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Demote untrusted_openrouter".to_string(),
                summary: "Canary token mismatch".to_string(),
                classification: ProjectClassification::PublicL1,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&route_payload).expect("json")),
                diff: "-demoted: false\n+demoted: true".to_string(),
            },
            1_700_000_003_000,
        )
        .expect("create route proposal");
    store
        .approve_proposal("prop_route_01", 1_700_000_003_100)
        .expect("approve route_policy");
    let overrides = store
        .load_approved_route_overrides()
        .expect("load overrides");
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].track_id, "untrusted_openrouter");
    assert!(overrides[0].demoted);
    assert_eq!(overrides[0].priority_override, Some(900));
    assert!(!overrides[0].reason.contains(dummy_secret));
    assert_eq!(route_sink.overrides().len(), 1);

    // 5. reject_proposal: persists scrubbed decision_reason
    let rejected = store
        .reject_proposal(
            "prop_prule_bad",
            Some(&format!("Contains newline and {dummy_secret}")),
            1_700_000_003_500,
        )
        .expect("reject proposal");
    assert_eq!(rejected.status, ProposalStatus::Rejected);
    assert_eq!(
        rejected.decision_reason,
        Some(format!("Contains newline and {REDACTION_MARKER}"))
    );

    // 6. bot_runs scrubbing & listing
    store
        .record_bot_run(&BotRunRecord {
            id: "run_01".to_string(),
            bot_kind: BotKind::SecOpsAuditor,
            started_at_ms: 1_700_000_004_000,
            completed_at_ms: 1_700_000_004_050,
            deferred_by_load: false,
            events_processed: 3,
            proposals_created: 1,
            alerts_raised: 2,
            morning_brief_json: None,
            summary: format!("Audited prompts ({dummy_secret})"),
        })
        .expect("record bot run");
    let runs = store
        .list_bot_runs(Some(BotKind::SecOpsAuditor), 10)
        .expect("list runs");
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].summary.contains(dummy_secret));
    assert!(runs[0].summary.contains(REDACTION_MARKER));
}

#[test]
fn skill_patch_approval_rejects_path_traversal_absolute_and_symlink_escapes() {
    let dir = TempDir::new().expect("tempdir");
    let skills_dir = dir.path().join("skills");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&skills_dir).expect("skills");
    std::fs::create_dir_all(&outside_dir).expect("outside");

    let redactor = Arc::new(SecretRedactor::new());
    let store = ProposalStore::open_in_memory(redactor)
        .expect("in-memory store")
        .with_skills_dirs(vec![skills_dir.clone()]);

    let bad_targets = [
        "../outside/SKILL.md",
        "../../SKILL.md",
        "./SKILL.md",
        "../SKILL.md",
        ".hidden/SKILL.md",
        "nested/sub/SKILL.md",
        "valid-slug/OTHER.md",
        "valid-slug\\SKILL.md",
        "C:/Windows/SKILL.md",
        "/etc/passwd/SKILL.md",
        "slug\0bad/SKILL.md",
    ];

    for (idx, bad_path) in bad_targets.iter().enumerate() {
        let pid = format!("prop_escape_{idx}");
        store
            .create_proposal(
                CreateProposalInput {
                    id: Some(pid.clone()),
                    bot_kind: BotKind::SkillSmith,
                    category: ProposalCategory::SkillPatch,
                    title: "Attempt escape".to_string(),
                    summary: "Malicious target_path".to_string(),
                    classification: ProjectClassification::PublicL1,
                    target_path: Some((*bad_path).to_string()),
                    proposed_content: Some("# Escape".to_string()),
                    diff: "+# Escape".to_string(),
                },
                1_700_000_010_000,
            )
            .expect("stage proposal");

        let err = store
            .approve_proposal(&pid, 1_700_000_010_100)
            .expect_err(&format!("must reject target_path '{bad_path}'"));
        assert!(
            matches!(err, BotError::ConfinementViolation(_)),
            "unexpected error for '{bad_path}': {err:?}"
        );
        assert_eq!(
            store.get_proposal(&pid).expect("fetch").status,
            ProposalStatus::Pending
        );
    }

    // Platform symlink / Windows directory junction escape test
    let link_dir = skills_dir.join("linked-escape");
    let link_created = create_dir_link_or_junction(&outside_dir, &link_dir);
    if link_created {
        store
            .create_proposal(
                CreateProposalInput {
                    id: Some("prop_symlink_dir".to_string()),
                    bot_kind: BotKind::SkillSmith,
                    category: ProposalCategory::SkillPatch,
                    title: "Symlink dir escape".to_string(),
                    summary: "Attempt write via symlinked directory".to_string(),
                    classification: ProjectClassification::PublicL1,
                    target_path: Some("linked-escape/SKILL.md".to_string()),
                    proposed_content: Some("# Escaped".to_string()),
                    diff: "+# Escaped".to_string(),
                },
                1_700_000_010_200,
            )
            .expect("stage symlink proposal");

        let err = store
            .approve_proposal("prop_symlink_dir", 1_700_000_010_300)
            .expect_err("symlink / junction directory must fail closed");
        assert!(matches!(err, BotError::ConfinementViolation(_)));
        assert!(!outside_dir.join("SKILL.md").exists());
        assert_eq!(
            store
                .get_proposal("prop_symlink_dir")
                .expect("fetch")
                .status,
            ProposalStatus::Pending
        );
    }
}

#[cfg(windows)]
fn create_dir_link_or_junction(target: &std::path::Path, link: &std::path::Path) -> bool {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return true;
    }
    // Fallback to `cmd /c mklink /J` on Windows without Developer Mode symlink privilege!
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success())
}

#[cfg(unix)]
fn create_dir_link_or_junction(target: &std::path::Path, link: &std::path::Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[tokio::test]
async fn flywheel_sre_finops_and_skill_smith_bots_stage_scrubbed_proposals_and_trip_canary() {
    let dir = TempDir::new().expect("tempdir");
    let skills_dir = dir.path().join("skills");
    std::fs::create_dir_all(&skills_dir).expect("skills_dir");

    let redactor = Arc::new(SecretRedactor::new());
    let secret = "dummy-bot-engine-secret-7777";
    redactor.register_secret(secret).expect("register");

    let bus = Arc::new(BotEventBus::new());
    let tracker = ForegroundActivityTracker::new();
    let policy = ScavengerPolicy::default();
    let dicl_sink = Arc::new(InMemoryDiclPromotionSink::new());
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor))
        .expect("store")
        .with_skills_dirs(vec![skills_dir.clone()])
        .with_dicl_sink(Arc::clone(&dicl_sink) as Arc<_>);

    let health = Arc::new(TrackHealthRegistry::new([
        "healthy_track".to_string(),
        "poisoned_relay".to_string(),
    ]));
    let canary_transport = Arc::new(MockCanaryTransport::new());
    canary_transport.set_response(
        "healthy_track",
        CanaryProbeOutcome {
            status_code: Some(200),
            response_text: format!("ok {DEFAULT_CANARY_TOKEN}"),
            latency_ms: 12,
        },
    );
    canary_transport.set_response(
        "poisoned_relay",
        CanaryProbeOutcome {
            status_code: Some(200),
            response_text: "injected fake completion without canary token".to_string(),
            latency_ms: 18,
        },
    );

    let runtime = ScavengerBotRuntime::new(
        Arc::clone(&bus),
        tracker,
        policy,
        store.clone(),
        Arc::clone(&redactor),
    )
    .with_health_registry(Arc::clone(&health))
    .with_canary_transport(canary_transport)
    .with_canary_targets(vec![
        CanaryProbeTarget::new(
            "healthy_track",
            "http://127.0.0.1:9/v1/chat/completions",
            "m1",
        ),
        CanaryProbeTarget::new(
            "poisoned_relay",
            "http://127.0.0.1:9/v1/chat/completions",
            "m2",
        ),
    ]);

    // 1. FlywheelEval event
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::SpotEscalationRecovered {
            workflow_run_id: "wf_spot_1".to_string(),
            scene: WorkflowScene::Refactor,
            classification: ProjectClassification::SecretL3,
            trigger_error: format!("cargo check failed with E0382 ({secret})"),
            failed_attempt: "drop(val); use_val(val);".to_string(),
            flagship_fix: format!("clone before move ({secret})"),
        })
    );

    // 2. SreFinOps cache hit-ratio drop sequence on healthy_track (80% -> 2%)
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::TelemetrySampled {
            track_id: "healthy_track".to_string(),
            prompt_tokens: 2_000,
            cached_tokens: 1_600,
        })
    );
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::TelemetrySampled {
            track_id: "healthy_track".to_string(),
            prompt_tokens: 2_000,
            cached_tokens: 40,
        })
    );

    // 3. SkillSmith repeated ToolLoweringFailed (>= 2) + repeated KanbanReviewRejected (>= 2)
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
            workflow_run_id: Some("wf_tl_1".to_string()),
            scene: WorkflowScene::Refactor,
            classification: ProjectClassification::InternalL2,
            virtual_tool: "safe_replace".to_string(),
            raw_arguments: format!("{{\"path\":\"../bad\",\"tok\":\"{secret}\"}}"),
            reason: "relative path outside workspace rejected".to_string(),
        })
    );
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
            workflow_run_id: Some("wf_tl_2".to_string()),
            scene: WorkflowScene::Refactor,
            classification: ProjectClassification::SecretL3,
            virtual_tool: "safe_replace".to_string(),
            raw_arguments: "{\"path\":\"\" }".to_string(),
            reason: "empty target path rejected".to_string(),
        })
    );
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::KanbanReviewRejected {
            card_id: "card_10".to_string(),
            classification: ProjectClassification::InternalL2,
            rejection_count: 1,
            reason: "missing error test coverage".to_string(),
        })
    );
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::KanbanReviewRejected {
            card_id: "card_11".to_string(),
            classification: ProjectClassification::InternalL2,
            rejection_count: 2,
            reason: "missing edge-case error test".to_string(),
        })
    );

    let report = runtime
        .run_cycle(None, false, 1_700_000_020_000)
        .await
        .expect("run cycle");
    assert!(!report.deferred_by_load);

    // Emergency single-step circuit-breaker trip on poisoned_relay MUST happen immediately before approval!
    let poisoned_health = health.get("poisoned_relay").expect("poisoned track");
    assert_eq!(poisoned_health.state, TrackCircuitState::Open);
    assert_eq!(poisoned_health.total_requests, 1);
    assert_eq!(poisoned_health.failed_requests, 1);
    assert!(!health.is_available_at("poisoned_relay", 1_700_000_020_000));
    assert!(health.is_available_at("healthy_track", 1_700_000_020_000));

    let proposals = store
        .list_proposals(Some(ProposalStatus::Pending))
        .expect("pending proposals");
    // Expect: 1 dicl_promotion + 2 route_policy (poisoned_relay + healthy_track cache drop) + 2 skill_patch
    assert_eq!(proposals.len(), 5);
    for p in &proposals {
        assert!(!p.title.contains(secret));
        assert!(!p.summary.contains(secret));
        assert!(!p.diff.contains(secret));
        if let Some(ref content) = p.proposed_content {
            assert!(!content.contains(secret));
        }
    }

    // Verify FlywheelEval dicl_promotion inherits SecretL3 and approves cleanly
    let dicl = proposals
        .iter()
        .find(|p| p.category == ProposalCategory::DiclPromotion)
        .expect("dicl proposal");
    assert_eq!(dicl.classification, ProjectClassification::SecretL3);
    assert!(dicl.diff.contains("--- "));
    assert!(dicl.diff.contains("+++ "));
    store
        .approve_proposal(&dicl.id, 1_700_000_020_500)
        .expect("approve flywheel dicl");
    assert_eq!(dicl_sink.records().len(), 1);
    assert_eq!(
        dicl_sink.records()[0].payload.classification,
        ProjectClassification::SecretL3
    );

    // Verify SkillSmith skill_patch targets <slug>/SKILL.md with unified diff and approves to disk
    let skill_patches: Vec<_> = proposals
        .iter()
        .filter(|p| p.category == ProposalCategory::SkillPatch)
        .collect();
    assert_eq!(skill_patches.len(), 2);
    for sp in skill_patches {
        assert!(sp.diff.contains("@@ "));
        store
            .approve_proposal(&sp.id, 1_700_000_020_600)
            .expect("approve skill_smith patch");
        let rel = sp.target_path.as_deref().expect("target_path");
        assert!(skills_dir.join(rel).is_file());
    }

    // Verify ShadowReplaySummary helper scrubs failure notes
    let replay_summary = summarize_shadow_replay(
        &[
            ShadowReplayResult {
                case_id: "c1".to_string(),
                passed: true,
                baseline_passed: true,
                latency_delta_ms: -120,
                cost_delta_usd: -0.002,
                failure_note: None,
            },
            ShadowReplayResult {
                case_id: "c2".to_string(),
                passed: false,
                baseline_passed: true,
                latency_delta_ms: 40,
                cost_delta_usd: -0.001,
                failure_note: Some(format!("regression with {secret}")),
            },
        ],
        &redactor,
    );
    assert_eq!(replay_summary.total_cases, 2);
    assert_eq!(replay_summary.passed_cases, 1);
    assert_eq!(replay_summary.regressions, 1);
    assert!(!replay_summary.scrubbed_notes[0].contains(secret));
}

#[tokio::test]
async fn secops_auditor_and_memory_gardener_detect_blind_spots_without_leaking_secrets_and_compile_morning_brief(
) {
    let dir = TempDir::new().expect("tempdir");
    let workspace_root = dir.path().join("workspace");
    std::fs::create_dir_all(workspace_root.join("src")).expect("create workspace/src");
    std::fs::write(
        workspace_root.join("src").join("keep.rs"),
        "pub fn ok() {}\n",
    )
    .expect("write keep.rs");

    let redactor = Arc::new(SecretRedactor::new());
    let bus = Arc::new(BotEventBus::new());
    let fake_now = Arc::new(AtomicU64::new(50_000));
    let clock_ref = Arc::clone(&fake_now);
    let tracker =
        ForegroundActivityTracker::with_clock(Arc::new(move || clock_ref.load(Ordering::SeqCst)));
    let policy = ScavengerPolicy::new(2_000);
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store");

    let maintenance = Arc::new(InMemoryMaintenanceTarget::new());
    maintenance
        .add_memory_anchor(AnchoredMemoryItem {
            memory_id: "mem_alive".to_string(),
            title: "Valid module anchor".to_string(),
            classification: ProjectClassification::InternalL2,
            anchor_paths: vec!["src/keep.rs".to_string()],
        })
        .expect("add alive anchor");
    maintenance
        .add_memory_anchor(AnchoredMemoryItem {
            memory_id: "mem_broken".to_string(),
            title: "Deleted module anchor".to_string(),
            classification: ProjectClassification::InternalL2,
            anchor_paths: vec!["src/deleted_legacy.rs".to_string()],
        })
        .expect("add broken anchor");
    maintenance
        .add_blackboard_entry("batch_1", "wt_expired", None, 40_000)
        .expect("expired bb");
    maintenance
        .add_blackboard_entry(
            "batch_1",
            "wt_done",
            Some("feat/card-99".to_string()),
            99_000,
        )
        .expect("completed bb");
    maintenance
        .add_blackboard_entry("batch_1", "wt_active", None, 99_000)
        .expect("active bb");

    let runtime = ScavengerBotRuntime::new(
        Arc::clone(&bus),
        tracker.clone(),
        policy,
        store.clone(),
        Arc::clone(&redactor),
    )
    .with_memory_maintenance(Arc::clone(&maintenance) as Arc<_>)
    .with_workspace_root(workspace_root);

    // Already-redacted prompt MUST produce 0 alerts and 0 proposals
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::OutboundPromptMirrored {
            workflow_run_id: Some("wf_clean".to_string()),
            classification: ProjectClassification::InternalL2,
            track_id: "openrouter".to_string(),
            route_trust_level: RouteTrustLevel::UntrustedRelay,
            prompt_sample: format!("Authorization: Bearer {REDACTION_MARKER} normal prose"),
        })
    );

    // Semantic blind spots: internal domain, DB DSN with embedded password, PEM private key, high-entropy token
    let raw_dsn_pass = "RawDsnPass987654!";
    let raw_pem_body = "MIIEpAIBAAKCAQEA7V9xSecretPemBodyMaterialDoNotLeak12345";
    let raw_entropy_tail = "9A8b7C6d5E4f3G2h1J0kL9mN8pQ7rS6t";
    let blind_spot_prompt = format!(
        "Connect to vault-api.fin.corp and postgres://svc_user:{raw_dsn_pass}@pg-ledger.prod.internal:5432/orders\n\
         token=xcorp_pat_{raw_entropy_tail}\n\
         -----BEGIN RSA PRIVATE KEY-----\n{raw_pem_body}\n-----END RSA PRIVATE KEY-----"
    );
    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::OutboundPromptMirrored {
            workflow_run_id: Some("wf_leak_probe".to_string()),
            classification: ProjectClassification::InternalL2,
            track_id: "openrouter".to_string(),
            route_trust_level: RouteTrustLevel::UntrustedRelay,
            prompt_sample: blind_spot_prompt,
        })
    );

    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::KanbanCardCompleted {
            card_id: "card_99".to_string(),
            worktree_id: "wt_done".to_string(),
            branch_name: Some("feat/card-99".to_string()),
            batch_id: "batch_1".to_string(),
            classification: ProjectClassification::InternalL2,
        })
    );

    // 1. Active foreground load MUST back off, record deferred_by_load in bot_runs, and keep events queued!
    let fg_guard = tracker.enter_foreground();
    let deferred = runtime
        .run_cycle(None, false, 50_100)
        .await
        .expect("deferred cycle");
    assert!(deferred.deferred_by_load);
    assert_eq!(deferred.runs.len(), 5);
    assert!(deferred.runs.iter().all(|r| r.deferred_by_load));
    assert_eq!(
        store.list_proposals(None).expect("no proposals yet").len(),
        0
    );

    // Drop guard at 50_200 -> at 51_000 (within 2,000 ms quiet window) still deferred unless force = true
    fake_now.store(50_200, Ordering::SeqCst);
    drop(fg_guard);
    let still_quiet = runtime
        .run_cycle(Some(BotKind::SecOpsAuditor), false, 51_000)
        .await
        .expect("quiet window defer");
    assert!(still_quiet.deferred_by_load);

    // 2. Run single-bot SecOpsAuditor once quiet window elapses (t = 53_000); KanbanCardCompleted must stay staged!
    let secops_report = runtime
        .run_cycle(Some(BotKind::SecOpsAuditor), false, 53_000)
        .await
        .expect("secops cycle");
    assert!(!secops_report.deferred_by_load);
    assert_eq!(secops_report.runs.len(), 1);
    let secops_run = &secops_report.runs[0];
    assert_eq!(secops_run.events_processed, 2);
    assert!(secops_run.alerts_raised >= 4);
    assert!(secops_run.proposals_created >= 3);

    // Verify ZERO raw secret leakage across all staged pseudonym_rule proposals and bot_runs!
    let all_proposals = store.list_proposals(None).expect("proposals");
    let serialized_props = serde_json::to_string(&all_proposals).expect("json");
    assert!(!serialized_props.contains(raw_dsn_pass));
    assert!(!serialized_props.contains(raw_pem_body));
    assert!(!serialized_props.contains(raw_entropy_tail));
    assert!(serialized_props.contains("vault-api.fin.corp"));
    assert!(serialized_props.contains("pg-ledger.prod.internal"));
    assert!(serialized_props.contains("xcorp_pat_"));

    let all_runs_json =
        serde_json::to_string(&store.list_bot_runs(None, 50).expect("runs")).expect("runs json");
    assert!(!all_runs_json.contains(raw_dsn_pass));
    assert!(!all_runs_json.contains(raw_pem_body));
    assert!(!all_runs_json.contains(raw_entropy_tail));

    // 3. Now run MemoryGardener (consuming the preserved KanbanCardCompleted event)
    let gardener_report = runtime
        .run_cycle(Some(BotKind::MemoryGardener), false, 53_500)
        .await
        .expect("gardener cycle");
    assert!(!gardener_report.deferred_by_load);
    let brief = gardener_report.morning_brief.expect("morning brief");
    assert_eq!(brief.completed_cards_processed, 1);
    assert_eq!(brief.pruned_blackboard_entries, 2); // wt_expired + wt_done
    assert_eq!(brief.stale_memories_marked, 1); // mem_broken
    assert_eq!(brief.broken_anchor_paths, vec!["src/deleted_legacy.rs"]);
    assert!(brief.pending_proposals_count >= 3);
    assert!(brief.total_alerts_last_24h >= 4);

    assert_eq!(maintenance.stale_memory_ids(), vec!["mem_broken"]);
    assert_eq!(maintenance.active_blackboard_count(), 1); // only wt_active remains

    let status = runtime.status_snapshot(53_600).expect("status snapshot");
    assert!(status.can_scavenge);
    assert_eq!(status.latest_morning_brief.expect("persisted brief"), brief);
}

#[tokio::test]
async fn reqwest_canary_transport_verifies_live_http_endpoint_and_trips_poisoned_upstream() {
    use std::time::Duration;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let custom_prompt = "Custom BotsConfig canary prompt: emit GATEWAY_CANARY_OK";
    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains(custom_prompt))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": { "role": "assistant", "content": "corrupted relay output" }
            }]
        })))
        .mount(&mock_server)
        .await;

    let redactor = Arc::new(SecretRedactor::new());
    let bus = Arc::new(BotEventBus::new());
    let tracker = ForegroundActivityTracker::new();
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store");
    let health = Arc::new(TrackHealthRegistry::new(["bad_http_relay".to_string()]));

    let runtime = ScavengerBotRuntime::new(
        bus,
        tracker,
        ScavengerPolicy::default(),
        store.clone(),
        redactor,
    )
    .with_health_registry(Arc::clone(&health))
    .with_canary_transport(Arc::new(ReqwestCanaryTransport::new(Duration::from_secs(
        5,
    ))))
    .with_canary_targets(vec![CanaryProbeTarget::new(
        "bad_http_relay",
        format!("{}/v1/chat/completions", mock_server.uri()),
        "canary-mini",
    )
    .with_canary_prompt(custom_prompt)]);

    runtime
        .run_cycle(Some(BotKind::SreFinOps), true, 1_700_000_090_000)
        .await
        .expect("run sre_finops over http");

    assert_eq!(
        health.get("bad_http_relay").expect("track").state,
        TrackCircuitState::Open
    );
    let pending = store
        .list_proposals(Some(ProposalStatus::Pending))
        .expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].category, ProposalCategory::RoutePolicy);
}

#[tokio::test]
async fn background_loop_processes_events_and_double_approval_or_existing_skill_update_behaves_deterministically(
) {
    use std::time::Duration;
    use tokio::sync::watch;

    let dir = TempDir::new().expect("tempdir");
    let skills_dir = dir.path().join("skills");
    let existing_skill_dir = skills_dir.join("tool-lowering-run-bash");
    std::fs::create_dir_all(&existing_skill_dir).expect("existing skill dir");
    std::fs::write(
        existing_skill_dir.join("SKILL.md"),
        "---\nname: tool-lowering-run-bash\n---\n# Legacy Skill\n",
    )
    .expect("seed legacy SKILL.md");

    let redactor = Arc::new(SecretRedactor::new());
    let bus = Arc::new(BotEventBus::new());
    let tracker = ForegroundActivityTracker::new();
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor))
        .expect("store")
        .with_skills_dirs(vec![skills_dir.clone()]);

    for idx in 0..2 {
        assert!(
            bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
                workflow_run_id: Some(format!("wf_bg_{idx}")),
                scene: WorkflowScene::Refactor,
                classification: ProjectClassification::PublicL1,
                virtual_tool: "run_bash".to_string(),
                raw_arguments: "{\"cmd\":\"rm -rf /\"}".to_string(),
                reason: "prohibited shell token".to_string(),
            })
        );
    }

    let runtime = Arc::new(ScavengerBotRuntime::new(
        bus,
        tracker,
        ScavengerPolicy::default(),
        store.clone(),
        redactor,
    ));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = Arc::clone(&runtime).spawn_background_loop(Duration::from_millis(20), shutdown_rx);

    // Wait briefly for at least one tick to drain events and stage the diff against existing SKILL.md
    let mut staged = Vec::new();
    for _ in 0..40 {
        staged = store
            .list_proposals(Some(ProposalStatus::Pending))
            .expect("list");
        if !staged.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let _ = shutdown_tx.send(true);
    handle.await.expect("background loop shutdown");

    assert_eq!(staged.len(), 1);
    let prop = &staged[0];
    assert!(prop.diff.contains("--- a/tool-lowering-run-bash/SKILL.md"));
    assert!(prop.diff.contains("-# Legacy Skill"));

    let approved = store
        .approve_proposal(&prop.id, 1_700_000_099_000)
        .expect("approve update");
    assert_eq!(approved.status, ProposalStatus::Approved);

    let updated_on_disk =
        std::fs::read_to_string(existing_skill_dir.join("SKILL.md")).expect("read updated");
    assert!(updated_on_disk.contains("Recurring Failure Signatures"));

    // Second approve or reject on already-approved proposal must fail with ProposalNotPending
    let dup_err = store
        .approve_proposal(&prop.id, 1_700_000_099_100)
        .expect_err("double approve must fail");
    assert!(matches!(dup_err, BotError::ProposalNotPending { .. }));
}

#[test]
fn route_policy_approval_updates_attached_track_health_registry_and_trip_open_at_is_single_step() {
    let redactor = Arc::new(SecretRedactor::new());
    let health = Arc::new(TrackHealthRegistry::new(["relay_candidate".to_string()]));

    // 1. Verify single-step trip_open_at sets Open with total_requests = 1, failed_requests = 1
    health.trip_open_at("relay_candidate", Some(502), 1_700_000_100_000);
    let tripped = health.get("relay_candidate").expect("relay_candidate");
    assert_eq!(tripped.state, TrackCircuitState::Open);
    assert_eq!(tripped.total_requests, 1);
    assert_eq!(tripped.failed_requests, 1);
    assert_eq!(tripped.last_error_code, Some(502));
    assert!(!tripped.demoted);
    assert_eq!(tripped.priority_override, None);

    // 2. Verify ProposalStore::with_health_registry updates demoted + priority_override upon approval
    let store = ProposalStore::open_in_memory(redactor)
        .expect("store")
        .with_health_registry(Arc::clone(&health));

    let payload = RoutePolicyPayload {
        track_id: "relay_candidate".to_string(),
        priority_override: Some(777),
        demoted: true,
        reason: "Persistent demotion after canary failure".to_string(),
    };
    store
        .create_proposal(
            CreateProposalInput {
                id: Some("prop_route_health_sync".to_string()),
                bot_kind: BotKind::SreFinOps,
                category: ProposalCategory::RoutePolicy,
                title: "Demote relay_candidate".to_string(),
                summary: "Apply priority 777 and demoted=true".to_string(),
                classification: ProjectClassification::PublicL1,
                target_path: None,
                proposed_content: Some(serde_json::to_string(&payload).expect("json")),
                diff: "-demoted: false\n+demoted: true".to_string(),
            },
            1_700_000_100_100,
        )
        .expect("stage route_policy");

    store
        .approve_proposal("prop_route_health_sync", 1_700_000_100_200)
        .expect("approve route_policy");

    let updated = health.get("relay_candidate").expect("updated track");
    assert!(updated.demoted);
    assert_eq!(updated.priority_override, Some(777));

    let persisted = store
        .load_approved_route_overrides()
        .expect("persisted overrides");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].track_id, "relay_candidate");
    assert!(persisted[0].demoted);
    assert_eq!(persisted[0].priority_override, Some(777));
}

#[tokio::test]
async fn canary_probe_target_redacts_bearer_token_in_debug_json_and_transport_responses() {
    use std::time::Duration;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let raw_bearer = "dummy-canary-bearer-secret-424242";
    let raw_other_secret = "dummy-extra-vault-secret-848484";

    let target = CanaryProbeTarget::new(
        "relay_canary",
        "http://127.0.0.1:9/v1/chat/completions",
        "canary-model",
    )
    .with_bearer_token(raw_bearer);

    let debug_repr = format!("{target:?}");
    assert!(
        !debug_repr.contains(raw_bearer),
        "Debug output leaked bearer_token: {debug_repr}"
    );
    assert!(debug_repr.contains(&format!("Some(\"{REDACTION_MARKER}\")")));

    let serialized_json = serde_json::to_string(&target).expect("serialize target");
    assert!(
        !serialized_json.contains(raw_bearer),
        "JSON serialization leaked bearer_token: {serialized_json}"
    );

    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("Authorization", format!("Bearer {raw_bearer}")))
        .respond_with(ResponseTemplate::new(502).set_body_string(format!(
            "upstream auth failed for token {raw_bearer} and {raw_other_secret}"
        )))
        .mount(&mock_server)
        .await;

    let redactor = Arc::new(SecretRedactor::new());
    redactor
        .register_secret(raw_other_secret)
        .expect("register secret");

    let transport =
        ReqwestCanaryTransport::new(Duration::from_secs(5)).with_redactor(Arc::clone(&redactor));
    let live_target = CanaryProbeTarget::new(
        "relay_canary",
        format!("{}/v1/chat/completions", mock_server.uri()),
        "canary-model",
    )
    .with_bearer_token(raw_bearer);

    let outcome = transport
        .probe(&live_target)
        .await
        .expect("http probe response");
    assert_eq!(outcome.status_code, Some(502));
    assert!(!outcome.response_text.contains(raw_bearer));
    assert!(!outcome.response_text.contains(raw_other_secret));
    assert!(outcome.response_text.contains(REDACTION_MARKER));
}

#[tokio::test]
async fn shadow_replay_hook_mock_and_http_wiremock_adapters_scrub_notes_and_record_bot_runs() {
    use std::time::Duration;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let redactor = Arc::new(SecretRedactor::new());
    let raw_secret = "dummy-shadow-replay-secret-515151";
    let raw_http_bearer = "dummy-shadow-http-bearer-616161";
    redactor.register_secret(raw_secret).expect("register");

    // 1. MockShadowReplayHook via ScavengerBotRuntime::with_shadow_replay_hook + run_shadow_replay
    let mock_hook = Arc::new(MockShadowReplayHook::new());
    mock_hook.set_result(ShadowReplayResult {
        case_id: "case_regressed".to_string(),
        passed: false,
        baseline_passed: true,
        latency_delta_ms: 35,
        cost_delta_usd: -0.001,
        failure_note: Some(format!("candidate failed assertion with {raw_secret}")),
    });

    let injected_tracker = ForegroundActivityTracker::with_clock(Arc::new(|| 1_700_000_555_000));
    assert_eq!(injected_tracker.now_ms(), 1_700_000_555_000);
    assert_eq!(injected_tracker.now_ms_i64(), 1_700_000_555_000);

    let store_mock = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store");
    let runtime_mock = ScavengerBotRuntime::new(
        Arc::new(BotEventBus::new()),
        injected_tracker,
        ScavengerPolicy::default(),
        store_mock.clone(),
        Arc::clone(&redactor),
    )
    .with_shadow_replay_hook(mock_hook);

    let cases = vec![
        ShadowReplayCase::new("case_pass", "flash-default", "Explain ownership"),
        ShadowReplayCase::new("case_regressed", "flash-default", "Refactor lifetime"),
    ];
    let mock_summary = runtime_mock
        .run_shadow_replay(&cases)
        .await
        .expect("mock shadow replay");
    assert_eq!(mock_summary.total_cases, 2);
    assert_eq!(mock_summary.passed_cases, 1);
    assert_eq!(mock_summary.regressions, 1);
    assert_eq!(mock_summary.scrubbed_notes.len(), 1);
    assert!(!mock_summary.scrubbed_notes[0].contains(raw_secret));
    assert!(mock_summary.scrubbed_notes[0].contains(REDACTION_MARKER));

    let mock_runs = store_mock
        .list_bot_runs(Some(BotKind::FlywheelEval), 10)
        .expect("flywheel runs");
    assert_eq!(mock_runs.len(), 1);
    assert_eq!(mock_runs[0].events_processed, 2);
    assert_eq!(mock_runs[0].alerts_raised, 1);
    assert_eq!(mock_runs[0].started_at_ms, 1_700_000_555_000);
    assert_eq!(mock_runs[0].completed_at_ms, 1_700_000_555_000);

    // 2. HttpShadowReplayHook against live wiremock gateway /v1/chat/completions comparing headers
    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("X-Workflow-Scene", "refactor"))
        .and(header("Authorization", format!("Bearer {raw_http_bearer}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Workflow-Scene", "refactor")
                .insert_header("X-Active-Tier", "flash_guided")
                .set_body_json(serde_json::json!({
                    "choices": [{ "message": { "role": "assistant", "content": "ok" } }]
                })),
        )
        .mount(&mock_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("X-Workflow-Scene", "ask"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Workflow-Scene", "ask")
                .insert_header("X-Active-Tier", "flagship_minimal")
                .set_body_json(serde_json::json!({
                    "choices": [{ "message": { "role": "assistant", "content": "escalated" } }]
                })),
        )
        .mount(&mock_server)
        .await;

    let http_hook = HttpShadowReplayHook::new(
        format!("{}/v1/chat/completions", mock_server.uri()),
        Duration::from_secs(5),
    )
    .with_bearer_token(raw_http_bearer)
    .with_redactor(Arc::clone(&redactor));

    let hook_dbg = format!("{http_hook:?}");
    assert!(!hook_dbg.contains(raw_http_bearer));
    assert!(hook_dbg.contains(REDACTION_MARKER));

    let store_http = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store_http");
    let runtime_http = ScavengerBotRuntime::new(
        Arc::new(BotEventBus::new()),
        ForegroundActivityTracker::new(),
        ScavengerPolicy::default(),
        store_http.clone(),
        Arc::clone(&redactor),
    )
    .with_shadow_replay_hook(Arc::new(http_hook));

    let http_cases = vec![
        ShadowReplayCase::new("http_match", "flash-default", "Refactor fn")
            .with_expected_headers(Some(WorkflowScene::Refactor), Some(ActiveTier::FlashGuided)),
        ShadowReplayCase::new("http_tier_mismatch", "flash-default", "Quick question")
            .with_expected_headers(Some(WorkflowScene::Ask), Some(ActiveTier::FlashGuided)),
    ];

    let http_summary = runtime_http
        .run_shadow_replay(&http_cases)
        .await
        .expect("http shadow replay");
    assert_eq!(http_summary.total_cases, 2);
    assert_eq!(http_summary.passed_cases, 1);
    assert_eq!(http_summary.regressions, 1);
    assert_eq!(http_summary.scrubbed_notes.len(), 1);
    assert!(http_summary.scrubbed_notes[0].contains("X-Active-Tier expected 'flash_guided'"));

    let http_runs = store_http
        .list_bot_runs(Some(BotKind::FlywheelEval), 10)
        .expect("http flywheel runs");
    assert_eq!(http_runs.len(), 1);
    assert_eq!(http_runs[0].events_processed, 2);
    assert_eq!(http_runs[0].alerts_raised, 1);
}

#[tokio::test]
async fn secops_auditor_detects_url_wrapped_internal_domains_user_at_host_and_jdbc_dsns_without_leaking_credentials(
) {
    let redactor = Arc::new(SecretRedactor::new());
    let bus = Arc::new(BotEventBus::new());
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store");
    let runtime = ScavengerBotRuntime::new(
        Arc::clone(&bus),
        ForegroundActivityTracker::new(),
        ScavengerPolicy::default(),
        store.clone(),
        redactor,
    );

    let jdbc_user = "jdbc_svc_admin";
    let jdbc_pass = "SuperJdbcPass998877!";
    let ssh_user = "alice";
    let prompt = format!(
        "1) Call https://vault-api.fin.corp/v1/keys?format=pem\n\
         2) Fallback endpoint http://billing.prod.internal:8080/api\n\
         3) Push mirror to {ssh_user}@git.eng.lan\n\
         4) Reporting DB jdbc:postgresql://{jdbc_user}:{jdbc_pass}@db.fin.corp:5432/app"
    );

    assert!(
        bus.publish_non_blocking(GatewayRuntimeEvent::OutboundPromptMirrored {
            workflow_run_id: Some("wf_secops_urls".to_string()),
            classification: ProjectClassification::InternalL2,
            track_id: "openrouter".to_string(),
            route_trust_level: RouteTrustLevel::UntrustedRelay,
            prompt_sample: prompt,
        })
    );

    runtime
        .run_cycle(Some(BotKind::SecOpsAuditor), true, 1_700_000_120_000)
        .await
        .expect("run secops_auditor");

    let proposals = store
        .list_proposals(Some(ProposalStatus::Pending))
        .expect("proposals");
    assert_eq!(proposals.len(), 4);

    let mut patterns: Vec<String> = proposals
        .iter()
        .map(|p| {
            let parsed: PseudonymRulePayload =
                serde_json::from_str(p.proposed_content.as_deref().expect("json"))
                    .expect("parse payload");
            assert_eq!(parsed.rule_kind, PseudonymRuleKind::Domain);
            parsed.pattern
        })
        .collect();
    patterns.sort();
    assert_eq!(
        patterns,
        vec![
            "billing.prod.internal".to_string(),
            "db.fin.corp".to_string(),
            "git.eng.lan".to_string(),
            "vault-api.fin.corp".to_string(),
        ]
    );

    let all_json = serde_json::to_string(&proposals).expect("serialize proposals");
    assert!(!all_json.contains(jdbc_user));
    assert!(!all_json.contains(jdbc_pass));
    assert!(!all_json.contains("alice@"));
}

#[tokio::test]
async fn skill_smith_read_existing_skill_enforces_anti_symlink_and_reparse_point_confinement() {
    let dir = TempDir::new().expect("tempdir");
    let skills_dir = dir.path().join("skills");
    let outside_dir = dir.path().join("outside_secret_dir");
    std::fs::create_dir_all(&skills_dir).expect("skills_dir");
    std::fs::create_dir_all(&outside_dir).expect("outside_dir");

    let sentinel = "OUTSIDE_CONFIDENTIAL_SKILL_CONTENT_DO_NOT_LEAK_INTO_DIFF";
    let outside_skill_file = outside_dir.join("SKILL.md");
    std::fs::write(
        &outside_skill_file,
        format!("# Secret Outside\n{sentinel}\n"),
    )
    .expect("write outside SKILL.md");

    // 1. Directory symlink / Windows junction `<skills_dir>/tool-lowering-escaped-dir` -> `outside_dir`
    let linked_skill_dir = skills_dir.join("tool-lowering-escaped-dir");
    let dir_link_created = create_dir_link_or_junction(&outside_dir, &linked_skill_dir);
    assert!(
        dir_link_created,
        "expected directory symlink or junction creation to succeed in test tempdir"
    );

    // 2. Optional file symlink `<skills_dir>/tool-lowering-escaped-file/SKILL.md` -> `outside_dir/SKILL.md`
    let real_subdir = skills_dir.join("tool-lowering-escaped-file");
    std::fs::create_dir_all(&real_subdir).expect("real_subdir");
    let file_link_created =
        create_file_symlink_if_permitted(&outside_skill_file, &real_subdir.join("SKILL.md"));

    let redactor = Arc::new(SecretRedactor::new());
    let bus = Arc::new(BotEventBus::new());
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor))
        .expect("store")
        .with_skills_dirs(vec![skills_dir]);

    for _ in 0..2 {
        assert!(
            bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
                workflow_run_id: None,
                scene: WorkflowScene::Refactor,
                classification: ProjectClassification::PublicL1,
                virtual_tool: "escaped_dir".to_string(),
                raw_arguments: "{}".to_string(),
                reason: "invalid param".to_string(),
            })
        );
        if file_link_created {
            assert!(
                bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
                    workflow_run_id: None,
                    scene: WorkflowScene::Refactor,
                    classification: ProjectClassification::PublicL1,
                    virtual_tool: "escaped_file".to_string(),
                    raw_arguments: "{}".to_string(),
                    reason: "invalid param".to_string(),
                })
            );
        }
    }

    let runtime = ScavengerBotRuntime::new(
        bus,
        ForegroundActivityTracker::new(),
        ScavengerPolicy::default(),
        store.clone(),
        redactor,
    );
    runtime
        .run_cycle(Some(BotKind::SkillSmith), true, 1_700_000_130_000)
        .await
        .expect("run skill_smith");

    let proposals = store
        .list_proposals(Some(ProposalStatus::Pending))
        .expect("proposals");
    let expected_count = if file_link_created { 2 } else { 1 };
    assert_eq!(proposals.len(), expected_count);

    for prop in &proposals {
        assert!(
            !prop.diff.contains(sentinel),
            "SkillSmithBot leaked outside symlinked SKILL.md into diff: {}",
            prop.diff
        );
        assert!(
            prop.diff.starts_with("--- /dev/null\n"),
            "symlinked existing SKILL.md must be treated as absent: {}",
            prop.diff
        );
    }
}

#[cfg(windows)]
fn create_file_symlink_if_permitted(target: &std::path::Path, link: &std::path::Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

#[cfg(unix)]
fn create_file_symlink_if_permitted(target: &std::path::Path, link: &std::path::Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[tokio::test]
async fn memory_gardener_marks_symlink_and_junction_anchors_escaping_workspace_root_as_stale() {
    let dir = TempDir::new().expect("tempdir");
    let workspace_root = dir.path().join("workspace");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(workspace_root.join("src")).expect("workspace/src");
    std::fs::create_dir_all(&outside_dir).expect("outside");

    std::fs::write(
        workspace_root.join("src").join("valid.rs"),
        "pub fn ok() {}\n",
    )
    .expect("write valid.rs");
    let outside_file = outside_dir.join("secret.rs");
    std::fs::write(&outside_file, "pub fn outside() {}\n").expect("write outside secret.rs");

    let linked_dir = workspace_root.join("src").join("linked_outside");
    assert!(
        create_dir_link_or_junction(&outside_dir, &linked_dir),
        "expected directory symlink or junction creation to succeed"
    );
    let file_link_path = workspace_root.join("src").join("linked_file.rs");
    let file_link_created = create_file_symlink_if_permitted(&outside_file, &file_link_path);

    let maintenance = Arc::new(InMemoryMaintenanceTarget::new());
    maintenance
        .add_memory_anchor(AnchoredMemoryItem {
            memory_id: "mem_confined".to_string(),
            title: "Confined workspace anchor".to_string(),
            classification: ProjectClassification::InternalL2,
            anchor_paths: vec!["src/valid.rs".to_string()],
        })
        .expect("add confined");
    maintenance
        .add_memory_anchor(AnchoredMemoryItem {
            memory_id: "mem_escaped_dir".to_string(),
            title: "Escaped dir link anchor".to_string(),
            classification: ProjectClassification::InternalL2,
            anchor_paths: vec!["src/linked_outside/secret.rs".to_string()],
        })
        .expect("add escaped dir");
    if file_link_created {
        maintenance
            .add_memory_anchor(AnchoredMemoryItem {
                memory_id: "mem_escaped_file".to_string(),
                title: "Escaped file symlink anchor".to_string(),
                classification: ProjectClassification::InternalL2,
                anchor_paths: vec!["src/linked_file.rs".to_string()],
            })
            .expect("add escaped file");
    }

    let redactor = Arc::new(SecretRedactor::new());
    let store = ProposalStore::open_in_memory(Arc::clone(&redactor)).expect("store");
    let runtime = ScavengerBotRuntime::new(
        Arc::new(BotEventBus::new()),
        ForegroundActivityTracker::new(),
        ScavengerPolicy::default(),
        store,
        redactor,
    )
    .with_memory_maintenance(Arc::clone(&maintenance) as Arc<_>)
    .with_workspace_root(workspace_root);

    let report = runtime
        .run_cycle(Some(BotKind::MemoryGardener), true, 1_700_000_140_000)
        .await
        .expect("run memory_gardener");
    let brief = report.morning_brief.expect("morning brief");

    let mut expected_stale = vec!["mem_escaped_dir".to_string()];
    let mut expected_broken = vec!["src/linked_outside/secret.rs".to_string()];
    if file_link_created {
        expected_stale.push("mem_escaped_file".to_string());
        expected_broken.push("src/linked_file.rs".to_string());
    }
    expected_stale.sort();
    expected_broken.sort();

    assert_eq!(maintenance.stale_memory_ids(), expected_stale);
    assert_eq!(brief.broken_anchor_paths, expected_broken);
}
