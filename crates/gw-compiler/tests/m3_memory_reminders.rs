use std::collections::BTreeMap;

use gw_compiler::{AdaptiveCompiler, CompileInput};
use gw_core::{ActiveTier, ChatMessageIr, ChatRequestIr, WorkflowScene};
use serde_json::{json, Value};

fn make_request(messages: Vec<ChatMessageIr>, tools: Option<Vec<Value>>) -> ChatRequestIr {
    ChatRequestIr {
        model: "flash-default".to_string(),
        messages,
        tools,
        tool_choice: None,
        stream: true,
        temperature: None,
        top_p: None,
        max_tokens: None,
        max_completion_tokens: None,
        logprobs: None,
        top_logprobs: None,
        stream_options: None,
        workflow_scene: None,
        project_classification: None,
        workflow_run_id: None,
        extra: BTreeMap::new(),
    }
}

fn msg(role: &str, content: &str) -> ChatMessageIr {
    ChatMessageIr {
        role: role.to_string(),
        content: Value::String(content.to_string()),
        name: None,
        tool_calls: None,
        tool_call_id: None,
        reasoning_content: None,
    }
}

#[test]
fn memory_reminders_append_to_single_trailing_system_reminder_with_byte_identical_prefix() {
    let compiler = AdaptiveCompiler::new();
    let native_tools = vec![json!({
        "type": "function",
        "function": { "name": "bash", "parameters": { "type": "object" } }
    })];

    let mut req_without = make_request(
        vec![
            msg("system", "Base repo rules."),
            msg("user", "Earlier user turn."),
            msg("assistant", "Earlier reply."),
            msg("user", "Fix sqlite busy_timeout ordering."),
        ],
        Some(native_tools),
    );
    let mut req_with = req_without.clone();

    let redact = |raw: &str| raw.replace("dummy-mem-secret-1234", "[GATEWAY_REDACTED_SECRET]");
    let mem_reminders = vec![
        "[Cognitive Memory — Pitfall]\nSet PRAGMA busy_timeout = 5000 before WAL (token=dummy-mem-secret-1234)."
            .to_string(),
        "   ".to_string(),
        "[Parallel Blackboard]\nwt_peer updated crates/gw-core/src/config.rs.".to_string(),
    ];

    let compiled_without = compiler
        .compile(
            &mut req_without,
            &CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Refactor)
                .with_redactor(&redact),
        )
        .expect("compile without memory reminders");
    let compiled_with = compiler
        .compile(
            &mut req_with,
            &CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Refactor)
                .with_memory_reminders(&mem_reminders)
                .with_redactor(&redact),
        )
        .expect("compile with memory reminders");

    assert_eq!(
        compiled_without.static_prefix_bytes,
        compiled_with.static_prefix_bytes
    );
    assert_eq!(req_without.messages[0], req_with.messages[0]);
    assert_eq!(req_without.messages[1], req_with.messages[1]);
    assert_eq!(req_without.messages[2], req_with.messages[2]);
    assert_eq!(req_without.tools, req_with.tools);

    let latest_user_text = req_with.messages[3]
        .content
        .as_str()
        .expect("latest user string");
    assert_eq!(latest_user_text.matches("<system-reminder>").count(), 1);
    assert_eq!(latest_user_text.matches("</system-reminder>").count(), 1);
    assert!(latest_user_text.contains("[Cognitive Memory — Pitfall]"));
    assert!(latest_user_text.contains("[Parallel Blackboard]"));
    assert!(!latest_user_text.contains("dummy-mem-secret-1234"));
    assert!(latest_user_text.contains("[GATEWAY_REDACTED_SECRET]"));
}
