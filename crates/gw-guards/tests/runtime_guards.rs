use gw_core::ChatMessageIr;
use gw_guards::{
    fold_oversized_tool_messages, EscalationStage, FoldingPolicy, GuardError, LogArchiveStore,
    ThrashingTracker,
};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde_json::json;
use tempfile::TempDir;

fn msg(role: &str, content: serde_json::Value, tool_call_id: Option<&str>) -> ChatMessageIr {
    ChatMessageIr {
        role: role.to_string(),
        content,
        name: None,
        tool_calls: None,
        tool_call_id: tool_call_id.map(str::to_string),
        reasoning_content: None,
    }
}

#[test]
fn folds_oversized_multiline_tool_output_scrubs_secrets_and_inspects_pages() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("gateway.db");
    let store = LogArchiveStore::open(&db_path).expect("open archive store");

    let redactor = SecretRedactor::new();
    let dummy_secret = "dummy-guard-secret-token-998877";
    redactor
        .register_secret(dummy_secret)
        .expect("register secret");

    let mut lines = Vec::new();
    for i in 1..=250 {
        if i == 42 {
            lines.push(format!(
                "L42 marker: error[E0308] leaked={dummy_secret} mismatched types"
            ));
        } else if i == 120 {
            lines.push("warning: unused variable `x`".to_string());
        } else {
            lines.push(format!("line {i} normal build output"));
        }
    }
    let raw = lines.join("\n");

    let mut messages = vec![
        msg("user", json!("run cargo test"), None),
        msg("tool", json!(raw), Some("call_1")),
        msg("tool", json!("short ok output"), Some("call_2")),
    ];

    let stats = fold_oversized_tool_messages(&mut messages, Some("run_fold_1"), &store, &redactor)
        .expect("fold");

    assert_eq!(stats.messages_inspected, 2);
    assert_eq!(stats.messages_folded, 1);
    assert_eq!(stats.blob_ids.len(), 1);
    let blob_id = &stats.blob_ids[0];
    assert!(blob_id.starts_with("blob_"));

    let folded_text = messages[1].content.as_str().expect("string content");
    assert!(folded_text.starts_with(&format!(
        "[GATEWAY_FOLDED_LOG blob_id={blob_id} total_lines=250"
    )));
    assert!(folded_text.contains("--- HEAD (lines 1..=15) ---"));
    assert!(folded_text.contains("--- EXTRACTED ERRORS/WARNINGS ---"));
    assert!(folded_text.contains("L42:"));
    assert!(folded_text.contains("L120:"));
    assert!(folded_text.contains("--- TAIL (lines 226..=250) ---"));
    assert!(folded_text.contains(&format!(
        "Use inspect_archived_log(blob_id=\"{blob_id}\", start_line=1, end_line=200) or GET /api/blobs/{blob_id}?start_line=1&end_line=200."
    )));
    assert!(!folded_text.contains(dummy_secret));
    assert!(folded_text.contains(REDACTION_MARKER));

    // Short tool output untouched
    assert_eq!(messages[2].content.as_str(), Some("short ok output"));

    // Idempotent second pass skips already-folded output
    let second = fold_oversized_tool_messages(&mut messages, Some("run_fold_1"), &store, &redactor)
        .expect("idempotent fold");
    assert_eq!(second.messages_folded, 0);

    // Reopen from disk to prove SQLite persistence
    drop(store);
    let reopened = LogArchiveStore::open(&db_path).expect("reopen");
    let page = reopened
        .inspect_log(blob_id, 40, 45, &redactor)
        .expect("inspect page");
    assert_eq!(page.total_lines, 250);
    assert_eq!(page.start_line, 40);
    assert_eq!(page.end_line, 45);
    assert_eq!(page.lines.len(), 6);
    assert!(!page.lines[2].contains(dummy_secret));
    assert!(page.lines[2].contains(REDACTION_MARKER));
}

#[test]
fn folds_single_line_20kib_utf8_blob_compactly_with_char_boundary_safety() {
    let store = LogArchiveStore::open_in_memory().expect("in memory");
    let redactor = SecretRedactor::new();

    // 20 KiB single line with multi-byte UTF-8 emojis/CJK near char 512 boundary
    let prefix = "界".repeat(200);
    let filler = "🚀a".repeat(10_000);
    let huge_single_line = format!("ERROR: {prefix}{filler}");
    assert!(huge_single_line.len() > 16_384);

    let mut messages = vec![msg("tool", json!(huge_single_line), Some("call_single"))];
    let stats = fold_oversized_tool_messages(&mut messages, None, &store, &redactor).expect("fold");
    assert_eq!(stats.messages_folded, 1);

    let folded = messages[0].content.as_str().expect("folded string");
    assert!(
        folded.len() < 4096,
        "folded single-line 20KiB blob must be compact, got {} bytes",
        folded.len()
    );
    for line in folded.lines() {
        assert!(
            line.chars().count() <= 525,
            "excerpt line too long: {} chars",
            line.chars().count()
        );
    }
}

#[test]
fn folds_openai_text_part_array_content_and_preserves_non_text_parts() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 5,
        fold_max_bytes: 512,
        max_archived_blobs: 10,
        max_archived_bytes: 1024 * 1024,
    })
    .expect("open");
    let redactor = SecretRedactor::new();

    let long_log = (1..=20)
        .map(|i| format!("line {i} failed assertion"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut messages = vec![msg(
        "tool",
        json!([
            { "type": "text", "text": long_log },
            { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } }
        ]),
        Some("call_parts"),
    )];

    let stats = fold_oversized_tool_messages(&mut messages, Some("run_arr"), &store, &redactor)
        .expect("fold array");
    assert_eq!(stats.messages_folded, 1);

    let parts = messages[0].content.as_array().expect("array content");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["type"], "text");
    assert!(parts[0]["text"]
        .as_str()
        .expect("text")
        .starts_with("[GATEWAY_FOLDED_LOG blob_id="));
    assert_eq!(parts[1]["type"], "image_url");

    // Second pass skips already-folded text-part array
    let second = fold_oversized_tool_messages(&mut messages, Some("run_arr"), &store, &redactor)
        .expect("skip folded array");
    assert_eq!(second.messages_folded, 0);
}

#[test]
fn inspect_log_validates_range_and_enforces_bounded_retention() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 2,
        fold_max_bytes: 10,
        max_archived_blobs: 2,
        max_archived_bytes: 2048,
    })
    .expect("open");
    let redactor = SecretRedactor::new();

    let mut ids = Vec::new();
    for i in 1..=3 {
        let mut msgs = vec![msg(
            "tool",
            json!(format!("blob {i} line 1\nblob {i} line 2\nblob {i} line 3")),
            Some(&format!("call_{i}")),
        )];
        let stats = fold_oversized_tool_messages(&mut msgs, Some("run_ret"), &store, &redactor)
            .expect("fold");
        ids.push(stats.blob_ids[0].clone());
    }

    // Oldest blob was evicted by max_archived_blobs = 2
    assert!(matches!(
        store.inspect_log(&ids[0], 1, 3, &redactor),
        Err(GuardError::NotFound(_))
    ));
    assert!(store.inspect_log(&ids[1], 1, 3, &redactor).is_ok());
    assert!(store.inspect_log(&ids[2], 1, 3, &redactor).is_ok());

    // Range validation
    assert!(matches!(
        store.inspect_log(&ids[2], 0, 10, &redactor),
        Err(GuardError::InvalidRange { .. })
    ));
    assert!(matches!(
        store.inspect_log(&ids[2], 10, 5, &redactor),
        Err(GuardError::InvalidRange { .. })
    ));
    // 1..=401 is 401 lines (end - start == 400 >= 400) -> rejected
    assert!(matches!(
        store.inspect_log(&ids[2], 1, 401, &redactor),
        Err(GuardError::InvalidRange { .. })
    ));
    // 1..=400 is 400 lines (end - start == 399 < 400) -> allowed
    assert!(store.inspect_log(&ids[2], 1, 400, &redactor).is_ok());
}

#[test]
fn thrashing_tracker_skips_none_run_id_and_isolates_runs_with_lru_eviction() {
    let tracker = ThrashingTracker::with_capacity(2);

    // Requests without explicit workflow_run_id never share a global "default" bucket
    let err_msgs = vec![msg(
        "tool",
        json!("error[E0308]: mismatched types"),
        Some("c1"),
    )];
    for _ in 0..6 {
        let verdict = tracker.evaluate(None, &err_msgs);
        assert_eq!(verdict.stage, EscalationStage::None);
        assert_eq!(verdict.consecutive_similar_failures, 0);
        assert_eq!(tracker.tracked_runs_len(), 0);
    }

    // Track 2 runs (at capacity=2), then touch run_a and add run_c -> run_b evicted
    let _ = tracker.evaluate(Some("run_a"), &err_msgs);
    let _ = tracker.evaluate(Some("run_b"), &err_msgs);
    assert_eq!(tracker.tracked_runs_len(), 2);

    // Touch run_a with a new call so run_b becomes LRU
    let err_msgs_2 = vec![
        msg("user", json!("next"), None),
        msg("tool", json!("error[E0308]: mismatched types"), Some("c2")),
    ];
    let v_a2 = tracker.evaluate(Some("run_a"), &err_msgs_2);
    assert_eq!(v_a2.stage, EscalationStage::Stage1Reflection);

    let _ = tracker.evaluate(Some("run_c"), &err_msgs);
    assert_eq!(tracker.tracked_runs_len(), 2);

    // run_b was evicted, so its next failure starts at count 1 instead of 2
    let v_b_new = tracker.evaluate(Some("run_b"), &err_msgs_2);
    assert_eq!(v_b_new.stage, EscalationStage::None);
    assert_eq!(v_b_new.consecutive_similar_failures, 1);
}

#[test]
fn thrashing_tracker_deduplicates_retries_normalizes_errors_and_progresses_3_stages() {
    let tracker = ThrashingTracker::new();
    let run = Some("run_thrash_1");

    // Turn 1: error with timestamp + line/col + hex ptr
    let mut history = vec![
        msg("user", json!("fix build"), None),
        msg(
            "tool",
            json!("2026-12-29T11:00:01Z error[E0425] at src/lib.rs:12:5 (0x7fff0011aa22): cannot find value `foo`"),
            Some("call_1"),
        ),
    ];
    let v1 = tracker.evaluate(run, &history);
    assert_eq!(v1.stage, EscalationStage::None);
    assert_eq!(v1.consecutive_similar_failures, 1);
    assert!(!v1.deduplicated_retry);

    // HTTP retry of Turn 1 must NOT increment
    let v1_retry = tracker.evaluate(run, &history);
    assert_eq!(v1_retry.stage, EscalationStage::None);
    assert_eq!(v1_retry.consecutive_similar_failures, 1);
    assert!(v1_retry.deduplicated_retry);

    // Turn 2: same normalized error at different line/col & hex ptr -> Stage 1 Reflection
    history.push(msg("assistant", json!("retrying"), None));
    history.push(msg(
        "tool",
        json!("2026-12-29T11:00:09Z error[E0425] at src/lib.rs:88:19 (0x7fff9988bb00): cannot find value `foo`"),
        Some("call_2"),
    ));
    let v2 = tracker.evaluate(run, &history);
    assert_eq!(v2.stage, EscalationStage::Stage1Reflection);
    assert_eq!(v2.consecutive_similar_failures, 2);
    assert!(v2
        .system_reminder
        .as_deref()
        .is_some_and(|s| s.contains("[Spot Escalation Stage 1]")));
    assert!(!v2.spot_escalate_single_turn);
    assert!(!v2.suspend_thrashing);

    // Turn 3: same normalized error -> Stage 2 single-turn Spot Escalation
    history.push(msg("assistant", json!("retrying again"), None));
    history.push(msg(
        "tool",
        json!("2026-12-29T11:00:15Z error[E0425] at src/lib.rs:101:3 (0x12345678): cannot find value `foo`"),
        Some("call_3"),
    ));
    let v3 = tracker.evaluate(run, &history);
    assert_eq!(v3.stage, EscalationStage::Stage2SpotEscalation);
    assert_eq!(v3.consecutive_similar_failures, 3);
    assert!(v3.spot_escalate_single_turn);
    assert!(v3
        .system_reminder
        .as_deref()
        .is_some_and(|s| s.contains("[Spot Escalation Stage 2]")));

    // Consuming spot escalation prevents duplicate single-turn override on retry
    assert!(tracker.consume_spot_escalation(run));
    let v3_retry = tracker.evaluate(run, &history);
    assert!(v3_retry.deduplicated_retry);
    assert!(!v3_retry.spot_escalate_single_turn);
    assert_eq!(v3_retry.consecutive_similar_failures, 3);

    // Turn 4: 4th consecutive similar failure -> Stage 3 SuspendThrashing
    history.push(msg("assistant", json!("still failing"), None));
    history.push(msg(
        "tool",
        json!("error[E0425] at src/lib.rs:104:7 (0xdeadbeef): cannot find value `foo`"),
        Some("call_4"),
    ));
    let v4 = tracker.evaluate(run, &history);
    assert_eq!(v4.stage, EscalationStage::Stage3SuspendThrashing);
    assert_eq!(v4.consecutive_similar_failures, 4);
    assert!(v4.suspend_thrashing);
    assert!(!v4.spot_escalate_single_turn);
    assert!(v4.halt_message.is_some());
    assert!(v4.auto_block_reason.is_some());

    // Clean passing tool result (including "0 failed"!) resets counter to 0
    history.push(msg(
        "assistant",
        json!("fixed after human intervention"),
        None,
    ));
    history.push(msg(
        "tool",
        json!("test result: ok. 12 passed; 0 failed; 0 ignored; exit code 0"),
        Some("call_5"),
    ));
    let v_ok = tracker.evaluate(run, &history);
    assert_eq!(v_ok.stage, EscalationStage::None);
    assert_eq!(v_ok.consecutive_similar_failures, 0);
    assert!(!v_ok.suspend_thrashing);
}

#[test]
fn thrashing_tracker_recognizes_diverse_failure_markers_and_ignores_extra_non_tool_turns() {
    let tracker = ThrashingTracker::new();
    let run = Some("run_markers");

    // Lock denied marker
    let m1 = vec![msg(
        "tool",
        json!("GATEWAY_LOCK_DENIED: write blocked"),
        Some("c1"),
    )];
    assert_eq!(tracker.evaluate(run, &m1).consecutive_similar_failures, 1);

    // Non-tool trailing message leaves failure count intact without escalating
    let no_tool_tail = vec![
        msg(
            "tool",
            json!("GATEWAY_LOCK_DENIED: write blocked"),
            Some("c1"),
        ),
        msg("assistant", json!("let me ask"), None),
        msg("user", json!("continue"), None),
    ];
    let v_mid = tracker.evaluate(run, &no_tool_tail);
    assert_eq!(v_mid.stage, EscalationStage::None);
    assert!(!v_mid.suspend_thrashing);

    // Different failure resets streak to 1 instead of escalating
    let m2 = vec![
        msg(
            "tool",
            json!("GATEWAY_LOCK_DENIED: write blocked"),
            Some("c1"),
        ),
        msg("assistant", json!("next"), None),
        msg(
            "tool",
            json!({"isError": true, "content": "Traceback (most recent call last)"}),
            Some("c2"),
        ),
    ];
    let v_diff = tracker.evaluate(run, &m2);
    assert_eq!(v_diff.stage, EscalationStage::None);
    assert_eq!(v_diff.consecutive_similar_failures, 1);
}

#[test]
fn retention_prunes_oldest_by_max_archived_bytes_and_inspect_rescrubs_new_secrets() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 1,
        fold_max_bytes: 20,
        max_archived_blobs: 100,
        max_archived_bytes: 90,
    })
    .expect("open");
    let redactor = SecretRedactor::new();

    let mut msgs1 = vec![msg(
        "tool",
        json!("alpha_1234567890_line1\nline2_padding_bytes"),
        Some("c1"),
    )];
    let s1 = fold_oversized_tool_messages(&mut msgs1, Some("r1"), &store, &redactor).expect("f1");

    let mut msgs2 = vec![msg(
        "tool",
        json!("beta_secret_late_reg\nline2_padding_bytes_long_enough"),
        Some("c2"),
    )];
    let s2 = fold_oversized_tool_messages(&mut msgs2, Some("r1"), &store, &redactor).expect("f2");

    // Total bytes of s1 (~42) + s2 (~52) > 90 => s1 evicted
    assert!(matches!(
        store.inspect_log(&s1.blob_ids[0], 1, 10, &redactor),
        Err(GuardError::NotFound(_))
    ));
    assert!(store.total_archived_bytes().expect("bytes") <= 90);
    assert_eq!(store.blob_count().expect("count"), 1);

    // Register a new secret after archiving and verify inspect_log scrubs it on read
    redactor
        .register_secret("beta_secret_late_reg")
        .expect("register late secret");
    let page = store
        .inspect_log(&s2.blob_ids[0], 1, 10, &redactor)
        .expect("inspect");
    assert_eq!(page.lines[0], REDACTION_MARKER);
}

#[test]
fn thrashing_tracker_matches_folded_error_logs_and_supports_reset_run() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 5,
        fold_max_bytes: 128,
        max_archived_blobs: 50,
        max_archived_bytes: 1024 * 1024,
    })
    .expect("open");
    let redactor = SecretRedactor::new();
    let tracker = ThrashingTracker::new();
    let run = Some("run_folded_thrash");

    let big_err = |tag: usize| {
        let mut lines = vec![format!("build run #{tag} starting")];
        for i in 1..=10 {
            lines.push(format!("step {i} info"));
        }
        lines.push(format!(
            "error[E0599]: no method named `foo` found at src/lib.rs:{tag}:4"
        ));
        lines.join("\n")
    };

    let mut msgs1 = vec![msg("tool", json!(big_err(11)), Some("c1"))];
    fold_oversized_tool_messages(&mut msgs1, run, &store, &redactor).expect("fold 1");
    let v1 = tracker.evaluate(run, &msgs1);
    assert_eq!(v1.consecutive_similar_failures, 1);

    let mut msgs2 = vec![
        msgs1[0].clone(),
        msg("assistant", json!("next"), None),
        msg("tool", json!(big_err(42)), Some("c2")),
    ];
    fold_oversized_tool_messages(&mut msgs2, run, &store, &redactor).expect("fold 2");
    let v2 = tracker.evaluate(run, &msgs2);
    assert_eq!(v2.stage, EscalationStage::Stage1Reflection);
    assert_eq!(v2.consecutive_similar_failures, 2);

    assert!(tracker.reset_run(run));
    assert!(!tracker.reset_run(run));
    assert_eq!(tracker.tracked_runs_len(), 0);
}

#[test]
fn folding_policy_serde_defaults_fill_omitted_fields() {
    let parsed: FoldingPolicy = serde_json::from_str("{}").expect("deserialize defaults");
    assert_eq!(parsed, FoldingPolicy::default());
    assert_eq!(parsed.fold_max_lines, 200);
    assert_eq!(parsed.fold_max_bytes, 16_384);
    assert_eq!(parsed.max_archived_blobs, 500);
    assert_eq!(parsed.max_archived_bytes, 64 * 1024 * 1024);
}

#[test]
fn folded_oversized_http_retry_deduplicates_despite_fresh_blob_ids() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 5,
        fold_max_bytes: 128,
        max_archived_blobs: 50,
        max_archived_bytes: 1024 * 1024,
    })
    .expect("open");
    let redactor = SecretRedactor::new();
    let tracker = ThrashingTracker::new();
    let run = Some("run_folded_retry");

    let mut lines = Vec::new();
    for i in 1..=25 {
        if i == 12 {
            lines.push("error[E0308]: mismatched types in src/lib.rs:12:9".to_string());
        } else {
            lines.push(format!("step {i} normal build output line"));
        }
    }
    let raw_log = lines.join("\n");

    let unfolded_request = vec![
        msg("user", json!("run cargo check"), None),
        msg("tool", json!(raw_log), Some("call_retry_1")),
    ];

    let mut attempt_1 = unfolded_request.clone();
    let stats_1 =
        fold_oversized_tool_messages(&mut attempt_1, run, &store, &redactor).expect("fold 1");
    assert_eq!(stats_1.messages_folded, 1);
    let v1 = tracker.evaluate(run, &attempt_1);
    assert_eq!(v1.stage, EscalationStage::None);
    assert_eq!(v1.consecutive_similar_failures, 1);
    assert!(!v1.deduplicated_retry);

    // Retry of the exact same un-folded request mints a new blob_<uuid>, but must deduplicate.
    let mut attempt_2 = unfolded_request;
    let stats_2 =
        fold_oversized_tool_messages(&mut attempt_2, run, &store, &redactor).expect("fold 2");
    assert_eq!(stats_2.messages_folded, 1);
    assert_ne!(stats_1.blob_ids[0], stats_2.blob_ids[0]);

    let v2 = tracker.evaluate(run, &attempt_2);
    assert_eq!(v2.stage, EscalationStage::None);
    assert_eq!(v2.consecutive_similar_failures, 1);
    assert!(v2.deduplicated_retry);
}

#[test]
fn folded_error_line_shift_from_9_to_42_advances_thrashing_stages_cleanly() {
    let store = LogArchiveStore::open_in_memory_with_policy(FoldingPolicy {
        fold_max_lines: 20,
        fold_max_bytes: 512,
        max_archived_blobs: 50,
        max_archived_bytes: 1024 * 1024,
    })
    .expect("open");
    let redactor = SecretRedactor::new();
    let tracker = ThrashingTracker::new();
    let run = Some("run_line_shift");

    let build_log_with_error_at = |total_lines: usize, err_line: usize| {
        (1..=total_lines)
            .map(|i| {
                if i == err_line {
                    "error[E0599]: no method named `foo` on v2 sha256 http2 client".to_string()
                } else {
                    format!("step {i} normal output")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    // Turn 1: identical error at line 9 (inside HEAD 1..=15)
    let mut msgs1 = vec![msg(
        "tool",
        json!(build_log_with_error_at(60, 9)),
        Some("c1"),
    )];
    let s1 = fold_oversized_tool_messages(&mut msgs1, run, &store, &redactor).expect("fold 1");
    assert_eq!(s1.messages_folded, 1);
    assert!(msgs1[0].content.as_str().is_some_and(|s| s.contains("L9:")));
    let v1 = tracker.evaluate(run, &msgs1);
    assert_eq!(v1.stage, EscalationStage::None);
    assert_eq!(v1.consecutive_similar_failures, 1);

    // Turn 2: identical error shifts to line 42 (outside HEAD, inside TAIL) -> Stage 1
    let mut msgs2 = vec![
        msgs1[0].clone(),
        msg("assistant", json!("retrying"), None),
        msg("tool", json!(build_log_with_error_at(65, 42)), Some("c2")),
    ];
    let s2 = fold_oversized_tool_messages(&mut msgs2, run, &store, &redactor).expect("fold 2");
    assert_eq!(s2.messages_folded, 1);
    assert!(msgs2[2]
        .content
        .as_str()
        .is_some_and(|s| s.contains("L42:")));
    let v2 = tracker.evaluate(run, &msgs2);
    assert_eq!(v2.stage, EscalationStage::Stage1Reflection);
    assert_eq!(v2.consecutive_similar_failures, 2);

    // Turn 3: identical error shifts to line 30 (middle, neither HEAD nor TAIL) -> Stage 2
    let mut msgs3 = vec![
        msgs2[0].clone(),
        msgs2[1].clone(),
        msgs2[2].clone(),
        msg("assistant", json!("retrying again"), None),
        msg("tool", json!(build_log_with_error_at(70, 30)), Some("c3")),
    ];
    let s3 = fold_oversized_tool_messages(&mut msgs3, run, &store, &redactor).expect("fold 3");
    assert_eq!(s3.messages_folded, 1);
    assert!(msgs3[4]
        .content
        .as_str()
        .is_some_and(|s| s.contains("L30:")));
    let v3 = tracker.evaluate(run, &msgs3);
    assert_eq!(v3.stage, EscalationStage::Stage2SpotEscalation);
    assert_eq!(v3.consecutive_similar_failures, 3);
    assert!(v3.spot_escalate_single_turn);
}
