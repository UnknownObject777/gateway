use gw_core::ChatMessageIr;
use gw_enterprise::{EnterpriseError, PseudonymRuleKind, ReversiblePseudonymizer};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde_json::{json, Value};

fn msg(role: &str, content: Value) -> ChatMessageIr {
    ChatMessageIr {
        role: role.to_string(),
        content,
        name: None,
        tool_calls: None,
        tool_call_id: None,
        reasoning_content: None,
    }
}

fn build_sample_turn(system_full: &str, managed_secret: &str) -> Vec<ChatMessageIr> {
    vec![
        msg("system", Value::String(system_full.to_string())),
        msg(
            "user",
            json!([
                {"type": "text", "text": format!("Query tbl_payroll_v2 on db.corp.internal for Project_Apollo using {managed_secret}")}
            ]),
        ),
        ChatMessageIr {
            role: "assistant".to_string(),
            content: Value::String("Checking git.corp.internal".to_string()),
            name: None,
            tool_calls: Some(vec![json!({
                "id": "call_1",
                "type": "function",
                "function": {
                    "name": "safe_code_search",
                    "arguments": "{\"pattern\":\"Project_Apollo\",\"host\":\"db.corp.internal\"}"
                }
            })]),
            tool_call_id: None,
            reasoning_content: None,
        },
    ]
}

#[test]
fn rejects_empty_and_control_char_rules_fail_closed_and_tracks_dynamic_counts() {
    assert!(matches!(
        ReversiblePseudonymizer::new([""], Vec::<String>::new()),
        Err(EnterpriseError::PseudonymRuleRejected(_))
    ));
    assert!(matches!(
        ReversiblePseudonymizer::new(Vec::<String>::new(), ["corp.internal\nattack"]),
        Err(EnterpriseError::PseudonymRuleRejected(_))
    ));

    let p = ReversiblePseudonymizer::new(["Project_Apollo"], ["git.corp.internal"])
        .expect("valid initial dictionary");
    assert_eq!(p.pattern_count(), 2);
    assert_eq!(p.approved_dynamic_rules_count(), 0);

    for bad in ["", "line1\rline2", "tab\there", "nul\0byte", "bell\x07char"] {
        assert!(
            matches!(
                p.register_rule(PseudonymRuleKind::Literal, bad),
                Err(EnterpriseError::PseudonymRuleRejected(_))
            ),
            "expected rejection for {bad:?}"
        );
    }

    assert_eq!(
        PseudonymRuleKind::parse_str("identifier").expect("identifier alias"),
        PseudonymRuleKind::Literal
    );
    p.register_rule(PseudonymRuleKind::Literal, "tbl_payroll_v2")
        .expect("register dynamic rule");
    assert_eq!(p.pattern_count(), 3);
    assert_eq!(p.approved_dynamic_rules_count(), 1);

    p.register_rule(PseudonymRuleKind::Literal, "tbl_payroll_v2")
        .expect("duplicate idempotent");
    assert_eq!(p.pattern_count(), 3);
    assert_eq!(p.approved_dynamic_rules_count(), 1);
}

#[test]
fn scrubs_managed_secrets_before_pseudonymizing_and_preserves_static_prefix_and_turn_cache() {
    let managed_secret = "dummy-managed-secret-key-9999";
    let redactor = SecretRedactor::new();
    redactor
        .register_secret(managed_secret)
        .expect("register managed secret");

    let p = ReversiblePseudonymizer::new(
        ["Project_Apollo", "tbl_payroll_v2", managed_secret],
        ["git.corp.internal", "db.corp.internal"],
    )
    .expect("init pseudonymizer");

    let static_prefix =
        "[Gateway Capability Profile: flagship_minimal]\nMentioning Project_Apollo in static doc.";
    let system_full =
        format!("{static_prefix}\n\nCaller context on git.corp.internal with {managed_secret}");

    let mut turn1 = build_sample_turn(&system_full, managed_secret);
    let session1 = p.pseudonymize_messages(&mut turn1, static_prefix.len(), &redactor);

    let sys_after = turn1[0].content.as_str().expect("system str");
    assert!(sys_after.starts_with(static_prefix));
    assert!(!sys_after.contains(managed_secret));
    assert!(sys_after.contains(REDACTION_MARKER));
    assert!(sys_after.contains("gw_dom_0001.example"));

    let user_text = turn1[1].content[0]["text"].as_str().expect("user part str");
    assert!(!user_text.contains(managed_secret));
    assert!(user_text.contains(REDACTION_MARKER));
    assert!(user_text.contains("gw_ident_0001"));
    assert!(user_text.contains("gw_dom_0002.example"));
    assert!(user_text.contains("gw_ident_0002"));

    let args_after = turn1[2].tool_calls.as_ref().expect("tool_calls")[0]["function"]["arguments"]
        .as_str()
        .expect("args str");
    assert_eq!(
        args_after,
        "{\"pattern\":\"gw_ident_0002\",\"host\":\"gw_dom_0002.example\"}"
    );

    assert_eq!(session1.mapping_count(), 4);
    let (probe_restored, _) = session1.restore_text(&format!(
        "{REDACTION_MARKER} gw_dom_0001.example gw_ident_0001 gw_ident_0002"
    ));
    assert!(!probe_restored.contains(managed_secret));
    assert_eq!(
        probe_restored,
        format!("{REDACTION_MARKER} git.corp.internal tbl_payroll_v2 Project_Apollo")
    );

    let mut turn2 = build_sample_turn(&system_full, managed_secret);
    turn2.push(msg(
        "user",
        Value::String("Follow-up on Project_Apollo and git.corp.internal".to_string()),
    ));
    let _session2 = p.pseudonymize_messages(&mut turn2, static_prefix.len(), &redactor);
    assert_eq!(turn1[0], turn2[0]);
    assert_eq!(turn1[1], turn2[1]);
    assert_eq!(turn1[2], turn2[2]);
}

#[test]
fn streaming_restorer_is_lossless_across_every_2chunk_split_and_1char_multibyte_utf8() {
    let redactor = SecretRedactor::new();
    let p = ReversiblePseudonymizer::new(
        ["Project_Apollo_Core", "tbl_payroll_v2"],
        ["git.corp.internal"],
    )
    .expect("init");

    let mut messages = vec![msg(
        "user",
        Value::String(
            "Inspect git.corp.internal for Project_Apollo_Core and tbl_payroll_v2".to_string(),
        ),
    )];
    let session = p.pseudonymize_messages(&mut messages, 0, &redactor);

    let upstream_stream =
        "前缀🚀 host=gw_dom_0001.example 边界界gw_ident_0001与gw_ident_0002后缀✅!";
    let expected = "前缀🚀 host=git.corp.internal 边界界Project_Apollo_Core与tbl_payroll_v2后缀✅!";

    let (single, single_count) = session.restore_text(upstream_stream);
    assert_eq!(single, expected);
    assert_eq!(single_count, 3);

    for split in 0..=upstream_stream.len() {
        if !upstream_stream.is_char_boundary(split) {
            continue;
        }
        let mut restorer = session.new_stream_restorer(false);
        let c1 = restorer.push_str(&upstream_stream[..split]);
        let c2 = restorer.push_str(&upstream_stream[split..]);
        let (tail, count) = restorer.finish();
        assert_eq!(format!("{c1}{c2}{tail}"), expected, "split={split}");
        assert_eq!(count, 3, "split={split}");
    }

    let mut restorer = session.new_stream_restorer(false);
    let mut char_streamed = String::new();
    for ch in upstream_stream.chars() {
        let mut buf = [0_u8; 4];
        char_streamed.push_str(&restorer.push_str(ch.encode_utf8(&mut buf)));
    }
    let (tail, count) = restorer.finish();
    char_streamed.push_str(&tail);
    assert_eq!(char_streamed, expected);
    assert_eq!(count, 3);
}

#[test]
fn streaming_json_mode_escapes_quotes_and_backslashes_and_flushes_multi_slot_tool_calls() {
    let redactor = SecretRedactor::new();
    let tricky_ident = r#"billing\"v2"\path\shard"#;
    let tricky_domain = "db.corp.internal";
    let p = ReversiblePseudonymizer::new([tricky_ident], [tricky_domain]).expect("init");

    let mut messages = vec![msg(
        "user",
        Value::String(format!("Search {tricky_ident} on {tricky_domain}")),
    )];
    let session = p.pseudonymize_messages(&mut messages, 0, &redactor);

    let raw_slot0_args = r#"{"pattern":"gw_ident_0001","host":"gw_dom_0001.example"}"#;
    let raw_slot1_args = r#"{"path":"src/gw_ident_0001/mod.rs"}"#;

    let (restored_single, single_count) = session.restore_json_string_content(raw_slot0_args);
    assert_eq!(single_count, 2);
    let parsed_single: Value =
        serde_json::from_str(&restored_single).expect("must remain valid JSON");
    assert_eq!(parsed_single["pattern"].as_str(), Some(tricky_ident));
    assert_eq!(parsed_single["host"].as_str(), Some(tricky_domain));

    let mut slot0_restorer = session.new_stream_restorer(true);
    let mut slot0_acc = String::new();
    for ch in raw_slot0_args.chars() {
        let mut buf = [0_u8; 4];
        slot0_acc.push_str(&slot0_restorer.push_str(ch.encode_utf8(&mut buf)));
    }
    let (slot0_tail, slot0_count) = slot0_restorer.finish();
    slot0_acc.push_str(&slot0_tail);
    assert_eq!(slot0_count, 2);

    let mut slot1_restorer = session.new_stream_restorer(true);
    let mut slot1_acc = String::new();
    for split_chunk in [&raw_slot1_args[..17], &raw_slot1_args[17..]] {
        slot1_acc.push_str(&slot1_restorer.push_str(split_chunk));
    }
    let (slot1_tail, slot1_count) = slot1_restorer.finish();
    slot1_acc.push_str(&slot1_tail);
    assert_eq!(slot1_count, 1);

    let parsed0: Value = serde_json::from_str(&slot0_acc).expect("slot0 valid JSON");
    assert_eq!(parsed0["pattern"].as_str(), Some(tricky_ident));
    assert_eq!(parsed0["host"].as_str(), Some(tricky_domain));

    let parsed1: Value = serde_json::from_str(&slot1_acc).expect("slot1 valid JSON");
    assert_eq!(
        parsed1["path"].as_str(),
        Some(format!("src/{tricky_ident}/mod.rs").as_str())
    );
}

#[test]
fn overlapping_longest_match_and_array_system_prefix_preserve_invariants() {
    let redactor = SecretRedactor::new();
    let p = ReversiblePseudonymizer::new(
        ["Project_A", "Project_Apollo"],
        ["corp.internal", "db.corp.internal"],
    )
    .expect("init overlapping");

    let static_prefix = "[Static Prefix Mentions Project_Apollo]";
    let mut messages = vec![
        msg(
            "developer",
            json!([
                {"type": "text", "text": format!("{static_prefix}\n\nDynamic db.corp.internal & Project_Apollo")}
            ]),
        ),
        msg(
            "user",
            Value::String("Also corp.internal and Project_A".to_string()),
        ),
    ];

    let session = p.pseudonymize_messages(&mut messages, static_prefix.len(), &redactor);
    let dev_part = messages[0].content[0]["text"].as_str().expect("dev part");
    assert!(dev_part.starts_with(static_prefix));
    assert!(!dev_part[static_prefix.len()..].contains("pollo"));
    assert!(!dev_part[static_prefix.len()..].contains("corp.internal"));
    assert_eq!(session.mapping_count(), 4);
}

#[test]
fn multi_turn_tool_call_arguments_with_quotes_and_backslashes_repseudonymize_without_leak_or_broken_json(
) {
    let managed_secret = "dummy-multiturn-tool-secret-4242";
    let redactor = SecretRedactor::new();
    redactor
        .register_secret(managed_secret)
        .expect("register secret");

    let tricky_ident = r#"shard\"alpha"\v2"#;
    let tricky_domain = "db.corp.internal";
    let p = ReversiblePseudonymizer::new([tricky_ident], [tricky_domain]).expect("init");

    // Turn 1 outbound user request
    let mut turn1 = vec![msg(
        "user",
        Value::String(format!("Inspect {tricky_ident} on {tricky_domain}")),
    )];
    let session1 = p.pseudonymize_messages(&mut turn1, 0, &redactor);
    assert_eq!(
        turn1[0].content.as_str(),
        Some("Inspect gw_ident_0001 on gw_dom_0001.example")
    );

    // Turn 1 upstream returns tool_calls[*].function.arguments referencing placeholders
    let upstream_tool_args =
        r#"{"shard":"gw_ident_0001","host":"gw_dom_0001.example","note":"ok"}"#;
    let (restored_turn1_args, restored_count) =
        session1.restore_json_string_content(upstream_tool_args);
    assert_eq!(restored_count, 2);
    let parsed_restored: Value =
        serde_json::from_str(&restored_turn1_args).expect("restored Turn 1 args must be JSON");
    assert_eq!(parsed_restored["shard"].as_str(), Some(tricky_ident));
    assert_eq!(parsed_restored["host"].as_str(), Some(tricky_domain));

    // Turn 2 outbound: Thin Harness replays Turn 1 history including the JSON-escaped restored
    // tool_calls[*].function.arguments plus a secret inside a JSON string value.
    let replayed_args_with_secret = format!(
        "{{\"shard\":{},\"host\":{},\"auth\":{}}}",
        serde_json::to_string(tricky_ident).expect("json encode ident"),
        serde_json::to_string(tricky_domain).expect("json encode domain"),
        serde_json::to_string(&format!("token={managed_secret}")).expect("json encode secret"),
    );
    let mut turn2 = vec![
        msg(
            "user",
            Value::String(format!("Inspect {tricky_ident} on {tricky_domain}")),
        ),
        ChatMessageIr {
            role: "assistant".to_string(),
            content: Value::Null,
            name: None,
            tool_calls: Some(vec![json!({
                "id": "call_turn1",
                "type": "function",
                "function": {
                    "name": "query_shard",
                    "arguments": replayed_args_with_secret
                }
            })]),
            tool_call_id: None,
            reasoning_content: None,
        },
        ChatMessageIr {
            role: "tool".to_string(),
            content: Value::String(format!("Found {tricky_ident} healthy on {tricky_domain}")),
            name: None,
            tool_calls: None,
            tool_call_id: Some("call_turn1".to_string()),
            reasoning_content: None,
        },
        msg("user", Value::String("Summarize shard status".to_string())),
    ];

    let session2 = p.pseudonymize_messages(&mut turn2, 0, &redactor);
    assert_eq!(session2.mapping_count(), 2);

    let sanitized_args = turn2[1].tool_calls.as_ref().expect("tool_calls")[0]["function"]
        ["arguments"]
        .as_str()
        .expect("sanitized arguments string");
    assert!(!sanitized_args.contains("alpha"));
    assert!(!sanitized_args.contains("shard\\"));
    assert!(!sanitized_args.contains(tricky_domain));
    assert!(!sanitized_args.contains(managed_secret));
    assert_eq!(
        sanitized_args,
        format!(
            "{{\"shard\":\"gw_ident_0001\",\"host\":\"gw_dom_0001.example\",\"auth\":\"token={REDACTION_MARKER}\"}}"
        )
    );
    let reparsed_turn2: Value =
        serde_json::from_str(sanitized_args).expect("Turn 2 sanitized args must be valid JSON");
    assert_eq!(reparsed_turn2["shard"].as_str(), Some("gw_ident_0001"));
    assert_eq!(reparsed_turn2["host"].as_str(), Some("gw_dom_0001.example"));
}

#[test]
fn malformed_tool_call_arguments_fallback_still_scrubs_secrets_and_direct_domains() {
    let managed_secret = "dummy-malformed-tool-secret-8888";
    let redactor = SecretRedactor::new();
    redactor
        .register_secret(managed_secret)
        .expect("register secret");

    let tricky_domain = "db.corp.internal";
    let p = ReversiblePseudonymizer::new(["Project_Apollo"], [tricky_domain]).expect("init");

    let mut malformed_turn = vec![ChatMessageIr {
        role: "assistant".to_string(),
        content: Value::Null,
        name: None,
        tool_calls: Some(vec![json!({
            "id": "call_bad",
            "type": "function",
            "function": {
                "name": "query_shard",
                "arguments": format!("{{\"unclosed\":\"{tricky_domain} {managed_secret}")
            }
        })]),
        tool_call_id: None,
        reasoning_content: None,
    }];
    let _ = p.pseudonymize_messages(&mut malformed_turn, 0, &redactor);
    let fallback_args = malformed_turn[0].tool_calls.as_ref().expect("calls")[0]["function"]
        ["arguments"]
        .as_str()
        .expect("fallback str");
    assert!(!fallback_args.contains(tricky_domain));
    assert!(!fallback_args.contains(managed_secret));
    assert!(fallback_args.contains("gw_dom_0001.example"));
    assert!(fallback_args.contains(REDACTION_MARKER));
}
