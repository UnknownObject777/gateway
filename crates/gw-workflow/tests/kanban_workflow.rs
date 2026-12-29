use std::sync::Arc;
use std::thread;

use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use gw_workflow::{
    extract_model_family, select_heterogeneous_candidate, select_heterogeneous_model, AskChoice,
    BlockCardInput, ClaimCardInput, CompleteCardInput, CreateCardInput, HeterogeneousCandidate,
    KanbanColumn, KanbanError, KanbanStore, LeaseError, MoveCardInput, ResolveBlockInput,
    DEFAULT_LEASE_TTL_MS, MAX_LEASE_TTL_MS,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

fn create_sample_card(store: &KanbanStore, title: &str, now_ms: i64) -> String {
    store
        .create_card(
            CreateCardInput {
                title: title.to_string(),
                description: format!("Description for {title}"),
                scene: WorkflowScene::Refactor,
                classification: ProjectClassification::InternalL2,
                ..Default::default()
            },
            now_ms,
        )
        .expect("create sample card")
        .id
}

fn claim_and_complete_card(store: &KanbanStore, card_id: &str, worktree: &str, base_ms: i64) {
    let (_, tok) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_id.to_string(),
                worktree_id: worktree.to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: None,
            },
            base_ms,
        )
        .expect("claim card");
    store
        .move_card(
            MoveCardInput {
                card_id: card_id.to_string(),
                target_column: KanbanColumn::AiReview,
                lease_token: Some(tok.clone()),
                ..Default::default()
            },
            base_ms + 10,
        )
        .expect("move to ai_review");
    store
        .complete_card(
            CompleteCardInput {
                card_id: card_id.to_string(),
                lease_token: Some(tok),
                operator_override: false,
            },
            base_ms + 20,
        )
        .expect("complete card");
}

#[test]
fn sqlite_pragma_order_and_concurrent_file_access() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nested").join("gateway.db");
    let store = KanbanStore::open(&db_path).expect("open store");

    let conn = Connection::open(&db_path).expect("inspect sqlite");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
        .expect("journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let index_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_cards_column_state', 'idx_cards_lease_hash');",
            [],
            |row| row.get(0),
        )
        .expect("indexes");
    assert_eq!(index_count, 2);

    let shared = Arc::new(store);
    let mut handles = Vec::new();
    for i in 0..8 {
        let s = Arc::clone(&shared);
        handles.push(thread::spawn(move || {
            let card = s
                .create_card(
                    CreateCardInput {
                        title: format!("Concurrent card {i}"),
                        ..Default::default()
                    },
                    1_000 + i,
                )
                .expect("concurrent create");
            let (_, token) = s
                .claim_card(
                    ClaimCardInput {
                        card_id: card.id,
                        worktree_id: format!("wt-{i}"),
                        origin_model_family: Some("qwen".to_string()),
                        lease_ttl_ms: None,
                    },
                    2_000 + i,
                )
                .expect("concurrent claim");
            assert!(token.starts_with("gw_lease_"));
        }));
    }
    for h in handles {
        h.join().expect("thread join");
    }

    let snap = shared.board_snapshot(3_000).expect("snapshot");
    assert_eq!(snap.cards.len(), 8);
    assert_eq!(snap.counts.get(&KanbanColumn::InProgress).copied(), Some(8));
}

#[test]
fn transition_matrix_enforces_terminal_done_and_forbids_ready_to_done() {
    use KanbanColumn::{AiReview, BacklogAsk, Done, HumanGate, InProgress, Ready};

    assert!(BacklogAsk.is_legal_transition(Ready));
    assert!(!BacklogAsk.is_legal_transition(Done));
    assert!(!BacklogAsk.is_legal_transition(InProgress));

    assert!(Ready.is_legal_transition(InProgress));
    assert!(Ready.is_legal_transition(BacklogAsk));
    assert!(!Ready.is_legal_transition(Done));

    assert!(InProgress.is_legal_transition(AiReview));
    assert!(InProgress.is_legal_transition(BacklogAsk));
    assert!(InProgress.is_legal_transition(Ready));
    assert!(!InProgress.is_legal_transition(Done));

    assert!(AiReview.is_legal_transition(HumanGate));
    assert!(AiReview.is_legal_transition(InProgress));
    assert!(AiReview.is_legal_transition(BacklogAsk));
    assert!(AiReview.is_legal_transition(Done));

    assert!(HumanGate.is_legal_transition(Done));
    assert!(HumanGate.is_legal_transition(InProgress));
    assert!(HumanGate.is_legal_transition(BacklogAsk));

    for col in KanbanColumn::ALL {
        assert!(!Done.is_legal_transition(col));
        assert!(!col.is_legal_transition(col));
    }
}

#[test]
fn create_card_validates_title_deps_and_cycles() {
    let store = KanbanStore::open_in_memory().expect("in-memory store");

    let empty_title = store.create_card(
        CreateCardInput {
            title: "   ".to_string(),
            ..Default::default()
        },
        100,
    );
    assert!(matches!(empty_title, Err(KanbanError::InvalidInput(_))));

    let self_dep = store.create_card(
        CreateCardInput {
            id: Some("card-a".to_string()),
            title: "Self dep".to_string(),
            depends_on: vec!["card-a".to_string()],
            ..Default::default()
        },
        100,
    );
    assert!(matches!(self_dep, Err(KanbanError::SelfDependency(_))));

    let unknown_dep = store.create_card(
        CreateCardInput {
            id: Some("card-b".to_string()),
            title: "Missing dep".to_string(),
            depends_on: vec!["nonexistent".to_string()],
            ..Default::default()
        },
        100,
    );
    assert!(matches!(
        unknown_dep,
        Err(KanbanError::UnknownDependency(_))
    ));

    let zero_rejections = store.create_card(
        CreateCardInput {
            title: "Zero rejections".to_string(),
            max_review_rejections: Some(0),
            ..Default::default()
        },
        100,
    );
    assert!(matches!(zero_rejections, Err(KanbanError::InvalidInput(_))));

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("cycle.db");
    let cycle_store = KanbanStore::open(&db_path).expect("open");
    cycle_store
        .create_card(
            CreateCardInput {
                id: Some("n1".to_string()),
                title: "N1".to_string(),
                ..Default::default()
            },
            100,
        )
        .expect("n1");
    cycle_store
        .create_card(
            CreateCardInput {
                id: Some("n2".to_string()),
                title: "N2".to_string(),
                depends_on: vec!["n1".to_string()],
                ..Default::default()
            },
            101,
        )
        .expect("n2");

    let raw_conn = Connection::open(&db_path).expect("raw conn");
    raw_conn
        .execute(
            "UPDATE cards SET depends_on_json = '[\"n2\"]' WHERE id = 'n1'",
            [],
        )
        .expect("seed cycle");
    drop(raw_conn);

    let err = cycle_store.create_card(
        CreateCardInput {
            id: Some("n3".to_string()),
            title: "N3".to_string(),
            depends_on: vec!["n1".to_string()],
            ..Default::default()
        },
        102,
    );
    assert!(matches!(err, Err(KanbanError::CycleDetected(_))));
}

#[test]
fn dependency_unlocking_and_backlog_ask_auto_promotion() {
    let store = KanbanStore::open_in_memory().expect("store");
    let dep1 = create_sample_card(&store, "Dep 1", 100);
    let dep2 = create_sample_card(&store, "Dep 2", 101);

    let ready_blocked = store
        .create_card(
            CreateCardInput {
                title: "Ready but blocked".to_string(),
                column_state: Some(KanbanColumn::Ready),
                depends_on: vec![dep1.clone()],
                ..Default::default()
            },
            102,
        )
        .expect("ready_blocked");
    let auto_backlog = store
        .create_card(
            CreateCardInput {
                title: "Backlog waiting on both".to_string(),
                column_state: Some(KanbanColumn::BacklogAsk),
                depends_on: vec![dep1.clone(), dep2.clone()],
                ..Default::default()
            },
            103,
        )
        .expect("auto_backlog");
    let manual_backlog = store
        .create_card(
            CreateCardInput {
                title: "Manual exploration card".to_string(),
                column_state: Some(KanbanColumn::BacklogAsk),
                depends_on: vec![],
                ..Default::default()
            },
            104,
        )
        .expect("manual_backlog");

    assert!(!store
        .is_ready_unblocked(&ready_blocked.id)
        .expect("unblocked check"));
    let ready_list = store.list_ready(None, false, 105).expect("list_ready");
    assert_eq!(ready_list.blocked_count, 1);
    assert_eq!(ready_list.cards.len(), 2);
    assert!(ready_list.cards.iter().all(|c| c.id != ready_blocked.id));

    let ready_with_blocked = store.list_ready(None, true, 105).expect("include blocked");
    assert_eq!(ready_with_blocked.blocked_cards.len(), 1);
    assert_eq!(ready_with_blocked.blocked_cards[0].id, ready_blocked.id);

    let claim_err = store.claim_card(
        ClaimCardInput {
            card_id: ready_blocked.id.clone(),
            worktree_id: "wt-1".to_string(),
            origin_model_family: None,
            lease_ttl_ms: None,
        },
        106,
    );
    assert!(matches!(claim_err, Err(KanbanError::DependencyBlocked(_))));

    claim_and_complete_card(&store, &dep1, "wt-dep1", 200);
    assert!(store
        .is_ready_unblocked(&ready_blocked.id)
        .expect("now unblocked"));
    assert_eq!(
        store
            .get_card(&auto_backlog.id, 221)
            .expect("auto_backlog")
            .column_state,
        KanbanColumn::BacklogAsk
    );

    claim_and_complete_card(&store, &dep2, "wt-dep2", 300);
    assert_eq!(
        store
            .get_card(&auto_backlog.id, 321)
            .expect("auto_backlog")
            .column_state,
        KanbanColumn::Ready
    );
    assert_eq!(
        store
            .get_card(&manual_backlog.id, 321)
            .expect("manual_backlog")
            .column_state,
        KanbanColumn::BacklogAsk
    );
}

#[test]
fn card_lease_sha256_storage_and_ttl_bounds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("lease.db");
    let store = KanbanStore::open(&db_path).expect("open");

    let card_id = store
        .create_card(
            CreateCardInput {
                title: "Implement lease".to_string(),
                scene: WorkflowScene::Migration,
                classification: ProjectClassification::SecretL3,
                ..Default::default()
            },
            1_000,
        )
        .expect("create")
        .id;

    for bad_ttl in [0_i64, -50, MAX_LEASE_TTL_MS + 1] {
        let err = store.claim_card(
            ClaimCardInput {
                card_id: card_id.clone(),
                worktree_id: "wt-1".to_string(),
                origin_model_family: None,
                lease_ttl_ms: Some(bad_ttl),
            },
            1_000,
        );
        assert!(matches!(err, Err(KanbanError::InvalidInput(_))));
    }

    let (claimed, raw_token) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_id.clone(),
                worktree_id: "wt-m2-t1".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: None,
            },
            10_000,
        )
        .expect("claim");
    assert!(raw_token.starts_with("gw_lease_"));
    assert_eq!(raw_token.len(), "gw_lease_".len() + 64);
    assert!(claimed.has_active_lease);
    assert_eq!(
        claimed.lease_expires_at_ms,
        Some(10_000 + DEFAULT_LEASE_TTL_MS)
    );

    let serialized = serde_json::to_string(&claimed).expect("serialize");
    assert!(!serialized.contains("lease_token_hash"));
    assert!(!serialized.contains(&raw_token));

    let expected_hash = {
        let mut hasher = Sha256::new();
        hasher.update(raw_token.as_bytes());
        format!("{:x}", hasher.finalize())
    };
    let conn = Connection::open(&db_path).expect("conn");
    let stored_hash: String = conn
        .query_row(
            "SELECT lease_token_hash FROM cards WHERE id = ?1",
            [&card_id],
            |row| row.get(0),
        )
        .expect("stored hash");
    assert_eq!(stored_hash, expected_hash);

    let second_claim = store.claim_card(
        ClaimCardInput {
            card_id,
            worktree_id: "wt-other".to_string(),
            origin_model_family: None,
            lease_ttl_ms: None,
        },
        10_100,
    );
    assert!(second_claim.is_err());
}

fn move_with_token(
    store: &KanbanStore,
    card_id: &str,
    target: KanbanColumn,
    tok: &str,
    now_ms: i64,
) -> gw_workflow::CardPublicView {
    store
        .move_card(
            MoveCardInput {
                card_id: card_id.to_string(),
                target_column: target,
                lease_token: Some(tok.to_string()),
                ..Default::default()
            },
            now_ms,
        )
        .expect("move with token")
}

#[test]
fn card_lease_validation_ai_review_scene_and_done_revocation() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_id = store
        .create_card(
            CreateCardInput {
                title: "Lease validation".to_string(),
                scene: WorkflowScene::Migration,
                classification: ProjectClassification::SecretL3,
                ..Default::default()
            },
            1_000,
        )
        .expect("create")
        .id;

    let (_, raw_token) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_id.clone(),
                worktree_id: "wt-m2-t1".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: None,
            },
            10_000,
        )
        .expect("claim");

    let ctx = store.validate_lease(&raw_token, 10_500).expect("valid");
    assert_eq!(ctx.effective_scene, WorkflowScene::Migration);
    assert_eq!(ctx.classification, ProjectClassification::SecretL3);
    assert_eq!(ctx.origin_model_family.as_deref(), Some("qwen"));
    assert_eq!(
        store.validate_lease("gw_lease_bogus", 10_500),
        Err(LeaseError::Invalid)
    );
    assert_eq!(
        store.validate_lease(&raw_token, 10_000 + DEFAULT_LEASE_TTL_MS),
        Err(LeaseError::Expired)
    );

    let missing_tok = store.move_card(
        MoveCardInput {
            card_id: card_id.clone(),
            target_column: KanbanColumn::AiReview,
            ..Default::default()
        },
        11_000,
    );
    assert!(matches!(missing_tok, Err(KanbanError::LeaseRequired)));

    let in_review = move_with_token(&store, &card_id, KanbanColumn::AiReview, &raw_token, 11_000);
    assert_eq!(in_review.column_state, KanbanColumn::AiReview);
    assert_eq!(
        store
            .validate_lease(&raw_token, 11_100)
            .expect("review")
            .effective_scene,
        WorkflowScene::Review
    );

    move_with_token(
        &store,
        &card_id,
        KanbanColumn::HumanGate,
        &raw_token,
        12_000,
    );
    let done_card = store
        .complete_card(
            CompleteCardInput {
                card_id: card_id.clone(),
                lease_token: Some(raw_token.clone()),
                operator_override: false,
            },
            13_000,
        )
        .expect("complete");
    assert_eq!(done_card.column_state, KanbanColumn::Done);
    assert!(!done_card.has_active_lease);
    assert_eq!(done_card.lease_revoked_at_ms, Some(13_000));
    assert_eq!(
        store.validate_lease(&raw_token, 13_001),
        Err(LeaseError::Revoked)
    );

    let reopen_err = store.move_card(
        MoveCardInput {
            card_id,
            target_column: KanbanColumn::Ready,
            operator_override: true,
            ..Default::default()
        },
        14_000,
    );
    assert!(matches!(reopen_err, Err(KanbanError::TerminalState(_))));
}

fn reject_once_from_ai_review(
    store: &KanbanStore,
    card_id: &str,
    tok: &str,
    cycle: i64,
) -> gw_workflow::CardPublicView {
    store
        .move_card(
            MoveCardInput {
                card_id: card_id.to_string(),
                target_column: KanbanColumn::AiReview,
                lease_token: Some(tok.to_string()),
                ..Default::default()
            },
            3_000 + cycle * 100,
        )
        .expect("to ai_review");
    store
        .move_card(
            MoveCardInput {
                card_id: card_id.to_string(),
                target_column: KanbanColumn::InProgress,
                lease_token: Some(tok.to_string()),
                review_rejected: true,
                reason: Some(format!("Issue {cycle}")),
                ..Default::default()
            },
            3_050 + cycle * 100,
        )
        .expect("reject")
}

#[test]
fn review_rejection_cap_triggers_ask_blocker_and_resolve_block_resets() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_id = create_sample_card(&store, "Rejection cap card", 1_000);
    let (_, raw_token) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_id.clone(),
                worktree_id: "wt-cap".to_string(),
                origin_model_family: Some("deepseek".to_string()),
                lease_ttl_ms: None,
            },
            2_000,
        )
        .expect("claim");

    for cycle in 1..=2 {
        let after_rej = reject_once_from_ai_review(&store, &card_id, &raw_token, cycle);
        assert_eq!(after_rej.column_state, KanbanColumn::InProgress);
        assert_eq!(
            after_rej.review_rejections,
            u32::try_from(cycle).expect("u32")
        );
    }

    let capped = reject_once_from_ai_review(&store, &card_id, &raw_token, 3);
    assert_eq!(capped.column_state, KanbanColumn::BacklogAsk);
    assert_eq!(capped.review_rejections, 3);
    assert!(!capped.has_active_lease);
    assert_eq!(
        store.validate_lease(&raw_token, 3_351),
        Err(LeaseError::Revoked)
    );

    let ask_data = capped.ask_blocker.expect("ask_blocker populated");
    let choice_ids: Vec<&str> = ask_data.choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        choice_ids,
        vec!["reset_and_retry", "move_to_human_gate", "archive"]
    );

    let bypass = store.move_card(
        MoveCardInput {
            card_id: card_id.clone(),
            target_column: KanbanColumn::Ready,
            operator_override: true,
            ..Default::default()
        },
        4_200,
    );
    assert!(matches!(bypass, Err(KanbanError::ActiveBlocker(_))));

    let resolved = store
        .resolve_block(
            ResolveBlockInput {
                card_id,
                selected_choice_id: Some("reset_and_retry".to_string()),
                freeform_answer: Some("Try splitting helper".to_string()),
                target_column: None,
            },
            4_300,
        )
        .expect("resolve_block");
    assert_eq!(resolved.column_state, KanbanColumn::Ready);
    assert_eq!(resolved.review_rejections, 0);
    assert!(resolved.ask_blocker.is_none());
    assert!(resolved.ask_resolution.is_some());
}

#[test]
fn manual_block_card_requires_lease_and_revokes_on_block() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_id = create_sample_card(&store, "Manual block", 1_000);
    let (_, tok) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_id.clone(),
                worktree_id: "wt-block".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            2_000,
        )
        .expect("claim");

    let unauth_block = store.block_card(
        BlockCardInput {
            card_id: card_id.clone(),
            question: "Need clarification?".to_string(),
            choices: vec![AskChoice {
                id: "yes".to_string(),
                label: "Yes".to_string(),
                description: None,
            }],
            allow_freeform: false,
            reason: None,
            lease_token: None,
            operator_override: false,
        },
        2_100,
    );
    assert!(matches!(unauth_block, Err(KanbanError::LeaseRequired)));

    let card_in_ask = store
        .block_card(
            BlockCardInput {
                card_id,
                question: "Need clarification?".to_string(),
                choices: vec![AskChoice {
                    id: "approve".to_string(),
                    label: "Approve".to_string(),
                    description: None,
                }],
                allow_freeform: false,
                reason: Some("Ambiguous spec".to_string()),
                lease_token: Some(tok.clone()),
                operator_override: false,
            },
            2_200,
        )
        .expect("block");
    assert_eq!(card_in_ask.column_state, KanbanColumn::BacklogAsk);
    assert!(!card_in_ask.has_active_lease);
    assert_eq!(store.validate_lease(&tok, 2_201), Err(LeaseError::Revoked));
}

#[test]
fn expired_lease_fails_closed_on_block_card_when_token_omitted() {
    let store = KanbanStore::open_in_memory().expect("store");
    let expired_at = 2_000 + 5_000;

    let card_in_progress = create_sample_card(&store, "Expired InProgress", 1_000);
    let (_, tok_prog) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_in_progress.clone(),
                worktree_id: "wt-exp-1".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: Some(5_000),
            },
            2_000,
        )
        .expect("claim");

    let block_missing = store.block_card(
        BlockCardInput {
            card_id: card_in_progress.clone(),
            question: "Clarify?".to_string(),
            choices: vec![],
            allow_freeform: true,
            reason: None,
            lease_token: None,
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(block_missing, Err(KanbanError::LeaseRequired)));

    let block_expired = store.block_card(
        BlockCardInput {
            card_id: card_in_progress.clone(),
            question: "Clarify?".to_string(),
            choices: vec![],
            allow_freeform: true,
            reason: None,
            lease_token: Some(tok_prog.clone()),
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(
        block_expired,
        Err(KanbanError::Lease(LeaseError::Expired))
    ));

    let blocked_override = store
        .block_card(
            BlockCardInput {
                card_id: card_in_progress,
                question: "Clarify?".to_string(),
                choices: vec![],
                allow_freeform: true,
                reason: None,
                lease_token: None,
                operator_override: true,
            },
            expired_at + 1,
        )
        .expect("operator override block");
    assert_eq!(blocked_override.column_state, KanbanColumn::BacklogAsk);
    assert_eq!(
        store.validate_lease(&tok_prog, expired_at + 2),
        Err(LeaseError::Revoked)
    );
}

#[test]
fn expired_lease_in_ai_review_fails_closed_on_complete_card() {
    let store = KanbanStore::open_in_memory().expect("store");
    let expired_at = 2_000 + 5_000;

    let card_ai_review = create_sample_card(&store, "Expired AiReview", 1_001);
    let (_, tok_review) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_ai_review.clone(),
                worktree_id: "wt-exp-2".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: Some(5_000),
            },
            2_000,
        )
        .expect("claim");
    move_with_token(
        &store,
        &card_ai_review,
        KanbanColumn::AiReview,
        &tok_review,
        3_000,
    );

    let complete_ai_missing = store.complete_card(
        CompleteCardInput {
            card_id: card_ai_review.clone(),
            lease_token: None,
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(
        complete_ai_missing,
        Err(KanbanError::LeaseRequired)
    ));

    let complete_ai_expired = store.complete_card(
        CompleteCardInput {
            card_id: card_ai_review,
            lease_token: Some(tok_review),
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(
        complete_ai_expired,
        Err(KanbanError::Lease(LeaseError::Expired))
    ));
}

#[test]
fn expired_lease_in_human_gate_fails_closed_on_block_and_complete() {
    let store = KanbanStore::open_in_memory().expect("store");
    let expired_at = 2_000 + 5_000;

    let card_human_gate = create_sample_card(&store, "Expired HumanGate", 1_002);
    let (_, tok_gate) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_human_gate.clone(),
                worktree_id: "wt-exp-3".to_string(),
                origin_model_family: Some("qwen".to_string()),
                lease_ttl_ms: Some(5_000),
            },
            2_000,
        )
        .expect("claim");
    move_with_token(
        &store,
        &card_human_gate,
        KanbanColumn::AiReview,
        &tok_gate,
        3_000,
    );
    move_with_token(
        &store,
        &card_human_gate,
        KanbanColumn::HumanGate,
        &tok_gate,
        3_500,
    );

    let block_hg_missing = store.block_card(
        BlockCardInput {
            card_id: card_human_gate.clone(),
            question: "Still blocked?".to_string(),
            choices: vec![],
            allow_freeform: true,
            reason: None,
            lease_token: None,
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(block_hg_missing, Err(KanbanError::LeaseRequired)));

    let complete_hg_missing = store.complete_card(
        CompleteCardInput {
            card_id: card_human_gate.clone(),
            lease_token: None,
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(
        complete_hg_missing,
        Err(KanbanError::LeaseRequired)
    ));

    let complete_hg_expired = store.complete_card(
        CompleteCardInput {
            card_id: card_human_gate.clone(),
            lease_token: Some(tok_gate.clone()),
            operator_override: false,
        },
        expired_at,
    );
    assert!(matches!(
        complete_hg_expired,
        Err(KanbanError::Lease(LeaseError::Expired))
    ));

    let done_override = store
        .complete_card(
            CompleteCardInput {
                card_id: card_human_gate,
                lease_token: None,
                operator_override: true,
            },
            expired_at + 1,
        )
        .expect("operator override complete");
    assert_eq!(done_override.column_state, KanbanColumn::Done);
    assert_eq!(
        store.validate_lease(&tok_gate, expired_at + 2),
        Err(LeaseError::Revoked)
    );
}

#[test]
fn resolved_human_gate_without_unrevoked_lease_completes_without_token() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_resolved = create_sample_card(&store, "Resolved to HumanGate", 1_003);
    let (_, tok_claimed) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_resolved.clone(),
                worktree_id: "wt-exp-4".to_string(),
                origin_model_family: None,
                lease_ttl_ms: Some(5_000),
            },
            2_000,
        )
        .expect("claim");
    store
        .block_card(
            BlockCardInput {
                card_id: card_resolved.clone(),
                question: "Move to human gate?".to_string(),
                choices: vec![],
                allow_freeform: true,
                reason: None,
                lease_token: Some(tok_claimed),
                operator_override: false,
            },
            2_500,
        )
        .expect("block");
    store
        .resolve_block(
            ResolveBlockInput {
                card_id: card_resolved.clone(),
                selected_choice_id: None,
                freeform_answer: Some("Approve via human gate".to_string()),
                target_column: Some(KanbanColumn::HumanGate),
            },
            3_000,
        )
        .expect("resolve to human_gate");

    let done_resolved = store
        .complete_card(
            CompleteCardInput {
                card_id: card_resolved,
                lease_token: None,
                operator_override: false,
            },
            3_500,
        )
        .expect("complete revoked human_gate card without token");
    assert_eq!(done_resolved.column_state, KanbanColumn::Done);
}

#[test]
fn heterogeneous_model_family_extraction_and_selection() {
    let cases = [
        ("qwen/qwen4-35b-a3b", "qwen"),
        ("nvidia_nim/qwen/qwen4-35b-a3b", "qwen"),
        ("deepseek-ai/deepseek-v4.1-flash", "deepseek"),
        ("openrouter/deepseek/deepseek-v4-flash", "deepseek"),
        ("mistralai/mistral-large-4-1t-a52b", "mistral"),
        ("mistralai/mixtral-8x22b-instruct-v0.1", "mistral"),
        ("mistralai/codestral-25.01", "mistral"),
        ("nvidia/nemotron-4-340b-instruct", "nemotron"),
        ("nvidia/nemotron-3.5-super-vl-120b-a12b", "nemotron"),
        ("thinkingmachines/inkling-2-mini", "inkling"),
        ("nvidia_nim/thinkingmachines/inkling-2-mini", "inkling"),
        ("nvidia/llama-3.1-nemotron-70b-instruct", "llama"),
        ("meta/llama-3.3-70b-instruct", "llama"),
        ("anthropic/claude-sonnet-4-5", "claude"),
        ("google/gemini-2.5-pro", "gemini"),
        ("google/gemma-3-27b-it", "gemma"),
        ("openai/gpt-4.1", "gpt"),
        ("moonshotai/kimi-k2-instruct", "kimi"),
        ("minimaxai/minimax-m2", "minimax"),
        ("z-ai/glm-4.5", "glm"),
        ("stepfun-ai/step-3", "step"),
        ("openrouter/anthropic/claude-3.5-sonnet:beta", "claude"),
    ];
    for (model_id, expected) in cases {
        assert_eq!(
            extract_model_family(model_id),
            expected,
            "failed for {model_id}"
        );
    }

    let candidates = vec![
        HeterogeneousCandidate {
            model_id: "qwen/qwen4-35b-a3b".to_string(),
            family: "qwen".to_string(),
            track_id: "nvidia_nim".to_string(),
            priority: 1,
        },
        HeterogeneousCandidate {
            model_id: "mistralai/mistral-large-4-1t-a52b".to_string(),
            family: "mistral".to_string(),
            track_id: "nvidia_nim".to_string(),
            priority: 2,
        },
        HeterogeneousCandidate {
            model_id: "deepseek-ai/deepseek-v4.1-flash".to_string(),
            family: "deepseek".to_string(),
            track_id: "openrouter".to_string(),
            priority: 5,
        },
    ];

    let chosen = select_heterogeneous_candidate("qwen", &candidates).expect("select heterogeneous");
    assert_eq!(chosen.model_id, "mistralai/mistral-large-4-1t-a52b");
    assert_eq!(chosen.family, "mistral");

    let same_only = vec![HeterogeneousCandidate {
        model_id: "qwen/qwen3-coder".to_string(),
        family: "qwen".to_string(),
        track_id: "nvidia_nim".to_string(),
        priority: 1,
    }];
    let err = select_heterogeneous_candidate("qwen", &same_only);
    assert!(matches!(
        err,
        Err(KanbanError::HeterogeneousReviewUnavailable { .. })
    ));

    assert_eq!(extract_model_family("openai/o3-mini"), "o3");
    assert_eq!(extract_model_family(""), "unknown");
    let model_pick = select_heterogeneous_model("nvidia_nim/qwen/qwen4-35b-a3b", &candidates)
        .expect("select via full model id");
    assert_eq!(model_pick.family, "mistral");
}

#[test]
fn select_heterogeneous_model_normalizes_single_segment_aliases() {
    let mistral_only = vec![HeterogeneousCandidate::from_model(
        "mistralai/mistral-large-4-1t-a52b",
        "nvidia_nim",
        1,
    )];
    for alias in ["mixtral", "codestral", "Mixtral"] {
        let err = select_heterogeneous_model(alias, &mistral_only);
        assert!(
            matches!(err, Err(KanbanError::HeterogeneousReviewUnavailable { ref origin_family }) if origin_family == "mistral"),
            "alias '{alias}' should normalize to 'mistral', got {err:?}"
        );
    }

    let qwen_only = vec![HeterogeneousCandidate::from_model(
        "qwen/qwen4-35b-a3b",
        "nvidia_nim",
        1,
    )];
    let qwen_err = select_heterogeneous_model("qwen4", &qwen_only);
    assert!(
        matches!(qwen_err, Err(KanbanError::HeterogeneousReviewUnavailable { ref origin_family }) if origin_family == "qwen"),
        "expected 'qwen4' to normalize to 'qwen', got {qwen_err:?}"
    );

    let mixed = vec![
        HeterogeneousCandidate::from_model("mistralai/mistral-large-4-1t-a52b", "nvidia_nim", 1),
        HeterogeneousCandidate::from_model("qwen/qwen4-35b-a3b", "nvidia_nim", 2),
        HeterogeneousCandidate::from_model("openai/gpt-4.1", "openrouter", 3),
        HeterogeneousCandidate::from_model("deepseek-ai/deepseek-v4.1-flash", "openrouter", 4),
    ];

    assert_eq!(
        select_heterogeneous_model("mixtral", &mixed)
            .expect("mixtral should skip mistral candidate")
            .family,
        "qwen"
    );
    assert_eq!(
        select_heterogeneous_model("qwen4", &mixed)
            .expect("qwen4 should skip qwen candidate")
            .family,
        "mistral"
    );

    let gpt_deepseek = vec![
        HeterogeneousCandidate::from_model("openai/gpt-4.1", "openrouter", 1),
        HeterogeneousCandidate::from_model("deepseek-ai/deepseek-v4.1-flash", "openrouter", 2),
    ];
    assert_eq!(
        select_heterogeneous_model("gpt4o", &gpt_deepseek)
            .expect("gpt4o should normalize to gpt")
            .family,
        "deepseek"
    );
    assert_eq!(
        select_heterogeneous_model("deepseekv4", &gpt_deepseek)
            .expect("deepseekv4 should normalize to deepseek")
            .family,
        "gpt"
    );
}

#[test]
fn card_mismatch_unclaim_and_operator_override_completion() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_a = create_sample_card(&store, "Card A dummy-secret-token-123", 100);
    let card_b = create_sample_card(&store, "Card B", 101);
    let dependent = store
        .create_card(
            CreateCardInput {
                title: "Blocked on A".to_string(),
                column_state: Some(KanbanColumn::BacklogAsk),
                depends_on: vec![card_a.clone()],
                ..Default::default()
            },
            102,
        )
        .expect("dependent");

    let (_, tok_a) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_a.clone(),
                worktree_id: "wt-a".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            200,
        )
        .expect("claim a");
    let (_, tok_b) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_b,
                worktree_id: "wt-b".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            201,
        )
        .expect("claim b");

    let mismatch = store.move_card(
        MoveCardInput {
            card_id: card_a.clone(),
            target_column: KanbanColumn::AiReview,
            lease_token: Some(tok_b),
            ..Default::default()
        },
        210,
    );
    assert!(matches!(
        mismatch,
        Err(KanbanError::Lease(LeaseError::CardMismatch { .. }))
    ));

    let unclaimed = store
        .move_card(
            MoveCardInput {
                card_id: card_a.clone(),
                target_column: KanbanColumn::Ready,
                lease_token: Some(tok_a.clone()),
                ..Default::default()
            },
            220,
        )
        .expect("unclaim");
    assert_eq!(unclaimed.column_state, KanbanColumn::Ready);
    assert!(!unclaimed.has_active_lease);
    assert_eq!(store.validate_lease(&tok_a, 221), Err(LeaseError::Revoked));

    let (_, tok_a2) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_a.clone(),
                worktree_id: "wt-a2".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            230,
        )
        .expect("reclaim a");

    for col in [
        KanbanColumn::AiReview,
        KanbanColumn::HumanGate,
        KanbanColumn::Done,
    ] {
        store
            .move_card(
                MoveCardInput {
                    card_id: card_a.clone(),
                    target_column: col,
                    operator_override: true,
                    ..Default::default()
                },
                240,
            )
            .expect("override move");
    }
    assert_eq!(store.validate_lease(&tok_a2, 261), Err(LeaseError::Revoked));
    assert_eq!(
        store
            .get_card(&dependent.id, 261)
            .expect("dep")
            .column_state,
        KanbanColumn::Ready
    );
}

#[test]
fn resolve_block_validation_archive_and_redactor_scrubbing() {
    let store = KanbanStore::open_in_memory().expect("store");
    let card_a = create_sample_card(&store, "Card A dummy-secret-token-123", 100);
    let card_b = create_sample_card(&store, "Card B", 101);
    let (_, tok_b) = store
        .claim_card(
            ClaimCardInput {
                card_id: card_b.clone(),
                worktree_id: "wt-b".to_string(),
                origin_model_family: None,
                lease_ttl_ms: None,
            },
            201,
        )
        .expect("claim b");

    store
        .block_card(
            BlockCardInput {
                card_id: card_b.clone(),
                question: "Archive or human gate?".to_string(),
                choices: vec![
                    AskChoice {
                        id: "move_to_human_gate".to_string(),
                        label: "Human Gate".to_string(),
                        description: None,
                    },
                    AskChoice {
                        id: "archive".to_string(),
                        label: "Archive".to_string(),
                        description: None,
                    },
                ],
                allow_freeform: false,
                reason: None,
                lease_token: Some(tok_b),
                operator_override: false,
            },
            300,
        )
        .expect("block b");

    let bad_choice = store.resolve_block(
        ResolveBlockInput {
            card_id: card_b.clone(),
            selected_choice_id: Some("not_a_choice".to_string()),
            freeform_answer: None,
            target_column: None,
        },
        310,
    );
    assert!(matches!(bad_choice, Err(KanbanError::InvalidInput(_))));

    let disabled_freeform = store.resolve_block(
        ResolveBlockInput {
            card_id: card_b.clone(),
            selected_choice_id: None,
            freeform_answer: Some("freeform".to_string()),
            target_column: None,
        },
        311,
    );
    assert!(matches!(
        disabled_freeform,
        Err(KanbanError::InvalidInput(_))
    ));

    let archived = store
        .resolve_block(
            ResolveBlockInput {
                card_id: card_b,
                selected_choice_id: Some("archive".to_string()),
                freeform_answer: None,
                target_column: Some(KanbanColumn::Done),
            },
            320,
        )
        .expect("archive b");
    assert_eq!(archived.column_state, KanbanColumn::Done);
    assert_ne!(card_a, "");

    let redactor = SecretRedactor::new();
    redactor
        .register_secret("dummy-secret-token-123")
        .expect("register secret");
    let scrubbed = store.board_snapshot(330).expect("snap").scrubbed(&redactor);
    let json = serde_json::to_string(&scrubbed).expect("json");
    assert!(!json.contains("dummy-secret-token-123"));
    assert!(json.contains(REDACTION_MARKER));
}
