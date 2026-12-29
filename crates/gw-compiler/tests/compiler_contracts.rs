use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gw_compiler::{
    load_matching_skill_snippets, lower_virtual_tool_call_json,
    normalize_historical_virtual_tool_calls, static_system_prompt, static_virtual_tools,
    AccumulateAction, AdaptiveCompiler, CompileInput, CompilerError, TargetShell,
    ToolLoweringError, VirtualToolAccumulator, VirtualToolKind, MAX_VIRTUAL_TOOL_ARGS_BYTES,
};
use gw_core::{ActiveTier, ChatMessageIr, ChatRequestIr, WorkflowScene};
use serde_json::{json, Value};

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gw-compiler-{prefix}-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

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

fn fn_tool(name: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": format!("{name} tool"),
            "parameters": { "type": "object", "properties": {} }
        }
    })
}

#[test]
fn static_prefix_and_virtual_tools_are_byte_identical_across_turns() {
    let tools_a = vec![
        VirtualToolKind::SafeCodeSearch,
        VirtualToolKind::RunScopedTest,
        VirtualToolKind::GitStatusOrDiff,
        VirtualToolKind::InspectArchivedLog,
    ];
    let tools_b = vec![
        VirtualToolKind::GitStatusOrDiff,
        VirtualToolKind::SafeCodeSearch,
        VirtualToolKind::InspectArchivedLog,
        VirtualToolKind::RunScopedTest,
        VirtualToolKind::SafeCodeSearch,
    ];

    let p1 = static_system_prompt(
        ActiveTier::FlashGuided,
        WorkflowScene::Refactor,
        TargetShell::Bash,
        &tools_a,
    );
    let p2 = static_system_prompt(
        ActiveTier::FlashGuided,
        WorkflowScene::Refactor,
        TargetShell::Bash,
        &tools_b,
    );
    assert_eq!(p1, p2);
    assert!(p1.contains("safe_code_search"));
    assert!(p1.contains("inspect_archived_log"));
    assert!(!p1.contains("raw `bash`"));

    let no_inspect = static_system_prompt(
        ActiveTier::FlashGuided,
        WorkflowScene::Ask,
        TargetShell::Pwsh,
        &[
            VirtualToolKind::SafeCodeSearch,
            VirtualToolKind::RunScopedTest,
            VirtualToolKind::GitStatusOrDiff,
        ],
    );
    assert!(!no_inspect.contains("inspect_archived_log"));

    let v1 = static_virtual_tools(TargetShell::Pwsh, true, true);
    let v2 = static_virtual_tools(TargetShell::Pwsh, true, true);
    assert_eq!(
        serde_json::to_string(&v1).unwrap(),
        serde_json::to_string(&v2).unwrap()
    );
    assert_eq!(v1.len(), 4);
    for tool in &v1 {
        assert_eq!(
            tool["function"]["parameters"]["additionalProperties"],
            false
        );
    }

    let v_no_inspect = static_virtual_tools(TargetShell::Bash, false, false);
    assert_eq!(v_no_inspect.len(), 3);
}

#[test]
fn single_leading_system_merge_and_trailing_system_reminder_preserve_prefix() {
    let compiler = AdaptiveCompiler::new();
    let base_tools = vec![fn_tool("bash"), fn_tool("edit"), fn_tool("gateway_health")];

    let mut req_turn1 = make_request(
        vec![
            msg("developer", "Client policy: concise answers."),
            msg("user", "Search for TokenBucket in crates/gw-core"),
            msg("assistant", "Checking..."),
            msg("user", "Also check error handling"),
        ],
        Some(base_tools.clone()),
    );
    let mut req_turn2 = req_turn1.clone();

    let hints1 = vec!["Archived blob_abc12345 available".to_string()];
    let input1 = CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Tutor)
        .with_folded_log_hints(&hints1);
    let res1 = compiler
        .compile(&mut req_turn1, &input1)
        .expect("compile 1");

    let esc2 = vec!["[Spot Escalation Stage 1] Re-read stderr carefully.".to_string()];
    let input2 = CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Tutor)
        .with_spot_escalation_reminders(&esc2);
    let res2 = compiler
        .compile(&mut req_turn2, &input2)
        .expect("compile 2");

    // Prefix system message and tools remain byte-identical across dynamic reminders.
    assert_eq!(req_turn1.messages[0], req_turn2.messages[0]);
    assert_eq!(req_turn1.tools, req_turn2.tools);
    assert_eq!(res1.static_prefix_bytes, res2.static_prefix_bytes);

    // Only one leading system/developer message; never inserts a second consecutive system message.
    assert_eq!(req_turn1.messages[0].role, "developer");
    let sys_text = req_turn1.messages[0].content.as_str().unwrap();
    assert!(sys_text.contains("\n\nClient policy: concise answers."));
    assert_ne!(req_turn1.messages[1].role, "system");

    // Earlier user message untouched!
    assert_eq!(
        req_turn1.messages[1].content.as_str().unwrap(),
        "Search for TokenBucket in crates/gw-core"
    );

    // Latest user message has exactly one <system-reminder> block with tutor + SOP + hint.
    let latest_user = req_turn1.messages[3].content.as_str().unwrap();
    assert_eq!(latest_user.matches("<system-reminder>").count(), 1);
    assert_eq!(latest_user.matches("</system-reminder>").count(), 1);
    assert!(latest_user.contains("Socratic"));
    assert!(latest_user.contains("Archived blob_abc12345 available"));
}

#[test]
fn target_shell_detection_and_tier_tool_filtering() {
    let pwsh_tools = vec![
        fn_tool("pwsh"),
        fn_tool("edit"),
        fn_tool("write"),
        fn_tool("apply_patch"),
        fn_tool("inspect_archived_log"),
    ];
    assert_eq!(
        TargetShell::detect(Some(&pwsh_tools), None),
        TargetShell::Pwsh
    );
    let both_tools = vec![fn_tool("pwsh"), fn_tool("bash")];
    assert_eq!(
        TargetShell::detect(Some(&both_tools), None),
        TargetShell::Bash
    );
    assert_eq!(TargetShell::detect(None, Some("pwsh")), TargetShell::Pwsh);
    assert_eq!(TargetShell::detect(None, None), TargetShell::Bash);

    let compiler = AdaptiveCompiler::new();
    let mut flash_req = make_request(vec![msg("user", "Inspect files")], Some(pwsh_tools.clone()));
    let flash_out = compiler
        .compile(
            &mut flash_req,
            &CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Ask),
        )
        .expect("flash compile");
    assert_eq!(flash_out.target_shell, TargetShell::Pwsh);

    let tool_names: Vec<&str> = flash_req
        .tools
        .as_ref()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(!tool_names.contains(&"pwsh"));
    assert!(!tool_names.contains(&"edit"));
    assert!(!tool_names.contains(&"write"));
    assert!(!tool_names.contains(&"apply_patch"));
    // Already declared via MCP, so NOT duplicated:
    assert_eq!(
        tool_names
            .iter()
            .filter(|&&n| n == "inspect_archived_log")
            .count(),
        1
    );
    assert!(tool_names.contains(&"safe_code_search"));
    assert!(tool_names.contains(&"run_scoped_test"));
    assert!(tool_names.contains(&"git_status_or_diff"));

    // FlagshipMinimal passes native tools through untouched.
    let mut flagship_req = make_request(vec![msg("user", "Refactor")], Some(pwsh_tools.clone()));
    let flagship_out = compiler
        .compile(
            &mut flagship_req,
            &CompileInput::new(ActiveTier::FlagshipMinimal, WorkflowScene::Refactor),
        )
        .expect("flagship compile");
    assert_eq!(flagship_req.tools.as_ref().unwrap(), &pwsh_tools);
    assert_eq!(flagship_out.exposed_virtual_tools, Vec::new());
}

#[test]
fn skills_dirs_matching_is_bounded_and_scrubbed() {
    let dir = TempTestDir::new("skills");
    let skill_a = dir.path.join("rust-testing");
    let skill_b = dir.path.join("unrelated-css");
    std::fs::create_dir_all(&skill_a).unwrap();
    std::fs::create_dir_all(&skill_b).unwrap();
    std::fs::write(
        skill_a.join("SKILL.md"),
        "---\ndescription: Run scoped cargo tests safely during refactor\n---\nAlways run `cargo test` with secret=dummy-secret-token.\n",
    )
    .unwrap();
    std::fs::write(
        skill_b.join("SKILL.md"),
        "---\ndescription: CSS spacing guide\n---\nUse OKLCH tokens.\n",
    )
    .unwrap();

    let redactor = |s: &str| s.replace("dummy-secret-token", "[GATEWAY_REDACTED_SECRET]");
    let dirs = vec![dir.path.clone()];
    let matched = load_matching_skill_snippets(
        &dirs,
        WorkflowScene::Refactor,
        "Please run cargo tests for gw-compiler",
        2,
        400,
        Some(&redactor),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].name, "rust-testing");
    assert!(!matched[0].excerpt.contains("dummy-secret-token"));
    assert!(matched[0].excerpt.contains("[GATEWAY_REDACTED_SECRET]"));
}

#[test]
fn tool_lowering_rejects_injection_vectors() {
    // Pre-escaping rejections
    for bad in [
        "foo\0bar",
        "foo\rbar",
        "foo\nbar",
        "foo\u{0085}bar",
        "foo\u{2028}bar",
        "foo\u{2029}bar",
        "foo\u{2018}bar",
        "foo\u{2019}bar",
        "foo\u{201A}bar",
        "foo\u{201B}bar",
        "foo\u{201C}bar",
        "foo\u{201D}bar",
        "foo\u{201E}bar",
        "foo\u{201F}bar",
        "foo\u{2039}bar",
        "foo\u{203A}bar",
    ] {
        let args = serde_json::to_string(&json!({ "pattern": bad })).unwrap();
        assert!(
            matches!(
                lower_virtual_tool_call_json(
                    "safe_code_search",
                    &args,
                    TargetShell::Pwsh,
                    "127.0.0.1:8787"
                ),
                Err(ToolLoweringError::UnsafeCharacters(_))
            ),
            "expected rejection for {bad:?}"
        );
    }

    // Leading '-' and path traversal rejections
    for bad_path in [
        "-rf",
        "--exec",
        "/etc/passwd",
        "\\\\server\\share",
        "C:\\win",
        "../secret",
        "a/../b",
    ] {
        let args = serde_json::to_string(&json!({ "pattern": "hello", "path": bad_path })).unwrap();
        assert!(lower_virtual_tool_call_json(
            "safe_code_search",
            &args,
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .is_err());
    }
    assert!(lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({"pattern": "x", "glob": "--pre"}).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "run_scoped_test",
        &json!({"runner": "cargo_test", "filter": "--nocapture"}).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "run_scoped_test",
        &json!({"runner": "cargo_test", "package": "-p"}).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "inspect_archived_log",
        &json!({ "blob_id": "blob_deadbeef1234", "start_line": 1, "end_line": 401 }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
}

#[test]
fn tool_lowering_lowers_safe_code_search() {
    // Exact escaping & commands: safe_code_search
    let bash_search = lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({ "pattern": "it's $(rm)", "path": "crates/gw-core", "glob": "*.rs", "max_results": 999 }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787",
    )
    .expect("bash search");
    assert_eq!(bash_search.target_tool_name, "bash");
    assert_eq!(
        bash_search.command,
        "rg -n --fixed-strings --max-count 100 --glob '*.rs' -- 'it'\\''s $(rm)' 'crates/gw-core'"
    );

    let pwsh_search = lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({ "pattern": "it's `$(rm)`" }).to_string(),
        TargetShell::Pwsh,
        "127.0.0.1:8787",
    )
    .expect("pwsh search");
    assert_eq!(pwsh_search.target_tool_name, "pwsh");
    assert_eq!(
        pwsh_search.command,
        "rg -n --fixed-strings --max-count 50 -- 'it''s `$(rm)`' '.'"
    );
}

#[test]
fn tool_lowering_lowers_run_scoped_test() {
    // Exact commands: run_scoped_test (all 5 runners)
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "cargo_test", "package": "gw-core", "filter": "pricing::tests" })
                .to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "cargo test --package 'gw-core' 'pricing::tests'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "cargo_check", "package": "gw-compiler" }).to_string(),
            TargetShell::Pwsh,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "cargo check --package 'gw-compiler'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "npm_test", "filter": "lock-guard" }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "npm test -- 'lock-guard'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "npm_test", "filter": "lock-guard" }).to_string(),
            TargetShell::Pwsh,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "npm test '--' 'lock-guard'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "pnpm_test", "filter": "ui/button" }).to_string(),
            TargetShell::Pwsh,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "pnpm test '--' 'ui/button'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "pytest",
            &json!({ "runner": "pytest", "filter": "test_smoke" }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .err()
        .map(|_| ()),
        Some(())
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "pytest", "filter": "test_smoke" }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "pytest -k 'test_smoke'"
    );
}

#[test]
fn tool_lowering_lowers_git_and_archived_logs() {
    // Exact commands: git_status_or_diff
    assert_eq!(
        lower_virtual_tool_call_json(
            "git_status_or_diff",
            &json!({ "mode": "status", "path": "crates/gw-compiler", "max_lines": 500 })
                .to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "git status --short -- 'crates/gw-compiler' | head -n 200"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "git_status_or_diff",
            &json!({ "mode": "diff_stat" }).to_string(),
            TargetShell::Pwsh,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "git diff --stat | Select-Object -First 120"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "git_status_or_diff",
            &json!({ "mode": "log_oneline", "max_lines": 0 }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "git log --oneline -n 1"
    );

    // Exact commands: inspect_archived_log
    assert_eq!(
        lower_virtual_tool_call_json(
            "inspect_archived_log",
            &json!({ "blob_id": "blob_deadbeef1234", "start_line": 1, "end_line": 200 })
                .to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "curl -fsS 'http://127.0.0.1:8787/api/blobs/blob_deadbeef1234?start_line=1&end_line=200'"
    );
    assert_eq!(
        lower_virtual_tool_call_json(
            "inspect_archived_log",
            &json!({ "blob_id": "blob_deadbeef1234", "start_line": 10, "end_line": 50 }).to_string(),
            TargetShell::Pwsh,
            "127.0.0.1:8787"
        )
        .unwrap()
        .command,
        "Invoke-RestMethod -Uri 'http://127.0.0.1:8787/api/blobs/blob_deadbeef1234?start_line=10&end_line=50'"
    );
}

#[test]
fn virtual_tool_accumulator_enforces_64kib_cap_and_historical_normalization() {
    let mut acc = VirtualToolAccumulator::new(TargetShell::Pwsh, "127.0.0.1:8787");
    let big = "a".repeat(MAX_VIRTUAL_TOOL_ARGS_BYTES + 1);
    acc.push_delta(
        0,
        0,
        Some("call_1"),
        Some("function"),
        Some("safe_code_search"),
        Some("{\"pattern\":\""),
    )
    .expect("start");
    let err = acc
        .push_delta(0, 0, None, None, None, Some(&big))
        .expect_err("overflow must fail closed");
    assert!(matches!(err, ToolLoweringError::ArgumentsTooLarge { .. }));

    // Valid multi-chunk accumulation
    let mut acc2 = VirtualToolAccumulator::new(TargetShell::Bash, "127.0.0.1:8787");
    acc2.push_delta(
        0,
        1,
        Some("call_2"),
        Some("function"),
        Some("git_status_or_diff"),
        Some("{\"mode\":"),
    )
    .unwrap();
    acc2.push_delta(0, 1, None, None, None, Some("\"status\"}"))
        .unwrap();
    let completed = acc2.finish_all().expect("finish");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].lowered.target_tool_name, "bash");
    assert_eq!(
        completed[0].lowered.command,
        "git status --short | head -n 120"
    );

    // Historical virtual tool call normalization on FlagshipMinimal
    let mut messages = vec![
        ChatMessageIr {
            role: "assistant".to_string(),
            content: Value::Null,
            name: None,
            tool_calls: Some(vec![
                json!({
                    "id": "call_ok",
                    "type": "function",
                    "function": {
                        "name": "safe_code_search",
                        "arguments": "{\"pattern\":\"foo\"}"
                    }
                }),
                json!({
                    "id": "call_bad",
                    "type": "function",
                    "function": {
                        "name": "safe_code_search",
                        "arguments": "{\"pattern\":\"bad\\nline\"}"
                    }
                }),
            ]),
            tool_call_id: None,
            reasoning_content: None,
        },
        msg("user", "continue"),
    ];
    let rewritten =
        normalize_historical_virtual_tool_calls(&mut messages, TargetShell::Pwsh, "127.0.0.1:8787");
    assert_eq!(rewritten, 2);
    let calls = messages[0].tool_calls.as_ref().unwrap();
    assert_eq!(calls[0]["function"]["name"], "pwsh");
    let parsed_ok: Value =
        serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(
        parsed_ok["command"],
        "rg -n --fixed-strings --max-count 50 -- 'foo' '.'"
    );

    // Invalid legacy call is also normalized to native shell name and safely annotated without raw unsafe input
    assert_eq!(calls[1]["function"]["name"], "pwsh");
    let bad_args = calls[1]["function"]["arguments"].as_str().unwrap();
    assert!(!bad_args.contains("bad\nline"));
    assert!(messages[0]
        .content
        .as_str()
        .unwrap()
        .contains("safe_code_search"));
}

#[test]
fn system_merge_handles_absent_system_array_content_and_all_workflow_scenes() {
    let compiler = AdaptiveCompiler::new();

    // No leading system message -> inserts a single leading system message.
    let mut no_sys = make_request(vec![msg("user", "Explain this")], None);
    compiler
        .compile(
            &mut no_sys,
            &CompileInput::new(ActiveTier::FlagshipMinimal, WorkflowScene::Tutor),
        )
        .expect("compile");
    assert_eq!(no_sys.messages.len(), 2);
    assert_eq!(no_sys.messages[0].role, "system");
    assert!(no_sys.messages[1]
        .content
        .as_str()
        .unwrap()
        .contains("<system-reminder>"));
    assert!(no_sys.messages[1]
        .content
        .as_str()
        .unwrap()
        .contains("Socratic"));

    // Array content in leading system and latest user message.
    let mut array_req = make_request(
        vec![
            ChatMessageIr {
                role: "system".to_string(),
                content: json!([{ "type": "text", "text": "Base rules." }]),
                name: None,
                tool_calls: None,
                tool_call_id: None,
                reasoning_content: None,
            },
            ChatMessageIr {
                role: "user".to_string(),
                content: json!([{ "type": "text", "text": "Review diff" }]),
                name: None,
                tool_calls: None,
                tool_call_id: None,
                reasoning_content: None,
            },
        ],
        Some(vec![fn_tool("bash"), fn_tool("edit"), fn_tool("write")]),
    );
    compiler
        .compile(
            &mut array_req,
            &CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Review),
        )
        .expect("array compile");
    assert_eq!(array_req.messages.len(), 2);
    assert!(array_req.messages[0].content[0]["text"]
        .as_str()
        .unwrap()
        .contains("Base rules."));
    assert!(array_req.messages[1].content[0]["text"]
        .as_str()
        .unwrap()
        .contains("<system-reminder>"));

    // In AllowScopedWrite scenes (Refactor/Migration), edit/write/apply_patch stay available in FlashGuided,
    // while raw bash/pwsh remain hidden.
    let mut refactor_req = make_request(
        vec![msg("user", "Refactor module")],
        Some(vec![
            fn_tool("bash"),
            fn_tool("edit"),
            fn_tool("apply_patch"),
        ]),
    );
    compiler
        .compile(
            &mut refactor_req,
            &CompileInput::new(ActiveTier::FlashGuided, WorkflowScene::Migration),
        )
        .expect("migration compile");
    let names: Vec<&str> = refactor_req
        .tools
        .as_ref()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(!names.contains(&"bash"));
    assert!(names.contains(&"edit"));
    assert!(names.contains(&"apply_patch"));
    assert!(names.contains(&"safe_code_search"));
    assert!(names.contains(&"inspect_archived_log"));
}

#[test]
fn target_shell_header_parsing_and_validation_edge_cases() {
    assert_eq!(
        TargetShell::parse_header("bash").unwrap(),
        TargetShell::Bash
    );
    assert_eq!(
        TargetShell::parse_header(" PWSH ").unwrap(),
        TargetShell::Pwsh
    );
    assert!(matches!(
        TargetShell::parse_header("fish"),
        Err(CompilerError::InvalidTargetShell(_))
    ));

    // Unknown tool & unknown JSON fields (additionalProperties: false)
    assert!(matches!(
        lower_virtual_tool_call_json("rm_rf", "{}", TargetShell::Bash, "127.0.0.1:8787"),
        Err(ToolLoweringError::UnknownVirtualTool(_))
    ));
    assert!(matches!(
        lower_virtual_tool_call_json(
            "safe_code_search",
            &json!({ "pattern": "foo", "extra": 1 }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        ),
        Err(ToolLoweringError::InvalidJson(_))
    ));
    assert!(matches!(
        lower_virtual_tool_call_json(
            "run_scoped_test",
            &json!({ "runner": "cargo_fmt" }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        ),
        Err(ToolLoweringError::UnsupportedRunner(_))
    ));
    assert!(matches!(
        lower_virtual_tool_call_json(
            "git_status_or_diff",
            &json!({ "mode": "commit" }).to_string(),
            TargetShell::Bash,
            "127.0.0.1:8787"
        ),
        Err(ToolLoweringError::UnsupportedGitMode(_))
    ));

    // inspect_archived_log range and blob_id bounds + 0.0.0.0 loopback normalization
    assert!(lower_virtual_tool_call_json(
        "inspect_archived_log",
        &json!({ "blob_id": "bad_12345678", "start_line": 1, "end_line": 10 }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "inspect_archived_log",
        &json!({ "blob_id": "blob_12345678", "start_line": 0, "end_line": 10 }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "inspect_archived_log",
        &json!({ "blob_id": "blob_12345678", "start_line": 20, "end_line": 10 }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    let max_span_ok = lower_virtual_tool_call_json(
        "inspect_archived_log",
        &json!({ "blob_id": "blob_12345678", "start_line": 1, "end_line": 400 }).to_string(),
        TargetShell::Pwsh,
        "0.0.0.0:8787",
    )
    .expect("400 lines (1..=400) should succeed");
    assert_eq!(
        max_span_ok.command,
        "Invoke-RestMethod -Uri 'http://127.0.0.1:8787/api/blobs/blob_12345678?start_line=1&end_line=400'"
    );

    // Path/pattern bounds
    assert!(lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({ "pattern": "" }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({ "pattern": "a".repeat(257) }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_err());
    assert!(lower_virtual_tool_call_json(
        "safe_code_search",
        &json!({ "pattern": "a".repeat(256), "path": "foo..bar.rs" }).to_string(),
        TargetShell::Bash,
        "127.0.0.1:8787"
    )
    .is_ok());
}

#[test]
fn accumulator_handles_passthrough_rotation_and_exact_cap() {
    let mut acc = VirtualToolAccumulator::new(TargetShell::Bash, "127.0.0.1:8787");

    // Native tool passes through immediately
    assert_eq!(
        acc.push_delta(
            0,
            0,
            Some("c_native"),
            Some("function"),
            Some("gateway_health"),
            Some("{}")
        )
        .unwrap(),
        AccumulateAction::Passthrough
    );
    assert!(!acc.has_buffered_slot(0, 0));

    // Exact 65_536 byte payload fits, then 1 more byte overflows and clears slot
    let prefix = "{\"pattern\":\"abc\"";
    let suffix = "}";
    let padding = " ".repeat(MAX_VIRTUAL_TOOL_ARGS_BYTES - prefix.len() - suffix.len());
    acc.push_delta(
        0,
        1,
        Some("c_exact"),
        Some("function"),
        Some("safe_code_search"),
        Some(prefix),
    )
    .unwrap();
    acc.push_delta(0, 1, None, None, None, Some(&padding))
        .unwrap();
    acc.push_delta(0, 1, None, None, None, Some(suffix))
        .unwrap();
    assert_eq!(acc.buffered_bytes(0, 1), MAX_VIRTUAL_TOOL_ARGS_BYTES);

    // 1 byte over 65_536 fails closed and clears the slot
    acc.push_delta(
        0,
        2,
        Some("c_over"),
        Some("function"),
        Some("safe_code_search"),
        Some(prefix),
    )
    .unwrap();
    acc.push_delta(0, 2, None, None, None, Some(&padding))
        .unwrap();
    let overflow_err = acc
        .push_delta(0, 2, None, None, None, Some(" }"))
        .expect_err("65_537 bytes must fail");
    assert!(matches!(
        overflow_err,
        ToolLoweringError::ArgumentsTooLarge { .. }
    ));
    assert!(!acc.has_buffered_slot(0, 2));

    // Rotating to a new id flushes the previous virtual tool slot cleanly
    let action = acc
        .push_delta(
            0,
            1,
            Some("c_next"),
            Some("function"),
            Some("gateway_health"),
            Some("{}"),
        )
        .expect("rotation flush");
    match action {
        AccumulateAction::FlushedThenPassthrough(slot) => {
            assert_eq!(slot.id.as_deref(), Some("c_exact"));
            assert_eq!(slot.lowered.target_tool_name, "bash");
        }
        other => panic!("unexpected rotation action: {other:?}"),
    }
    assert!(!acc.has_buffered_slot(0, 1));
}

#[test]
fn accumulator_rotates_virtual_tools_at_same_slot_when_id_is_omitted() {
    let mut acc = VirtualToolAccumulator::new(TargetShell::Bash, "127.0.0.1:8787");

    // Start first virtual tool without an `id`
    assert_eq!(
        acc.push_delta(
            0,
            0,
            None,
            Some("function"),
            Some("safe_code_search"),
            Some("{\"pattern\":"),
        )
        .unwrap(),
        AccumulateAction::Buffered
    );
    // Repeated same virtual tool name with `id: None` stays in the same slot
    assert_eq!(
        acc.push_delta(0, 0, None, None, Some("safe_code_search"), Some("\"foo\"}"),)
            .unwrap(),
        AccumulateAction::Buffered
    );
    assert!(acc.has_buffered_slot(0, 0));

    // Rotating to a different virtual tool at the same `(choice_index, tool_index)` with `id: None`
    // flushes the previous slot and begins buffering the new virtual tool.
    let action = acc
        .push_delta(
            0,
            0,
            None,
            Some("function"),
            Some("git_status_or_diff"),
            Some("{\"mode\":\"status\"}"),
        )
        .expect("virtual kind rotation should flush previous slot");
    match action {
        AccumulateAction::FlushedVirtual(flushed) => {
            assert_eq!(flushed.choice_index, 0);
            assert_eq!(flushed.tool_index, 0);
            assert_eq!(flushed.id, None);
            assert_eq!(flushed.lowered.source_tool, VirtualToolKind::SafeCodeSearch);
            assert_eq!(flushed.lowered.target_tool_name, "bash");
            assert_eq!(
                flushed.lowered.command,
                "rg -n --fixed-strings --max-count 50 -- 'foo' '.'"
            );
        }
        other => panic!("unexpected rotation action: {other:?}"),
    }
    assert!(acc.has_buffered_slot(0, 0));

    let completed = acc.finish_all().expect("finish second virtual slot");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].choice_index, 0);
    assert_eq!(completed[0].tool_index, 0);
    assert_eq!(completed[0].id, None);
    assert_eq!(
        completed[0].lowered.source_tool,
        VirtualToolKind::GitStatusOrDiff
    );
    assert_eq!(
        completed[0].lowered.command,
        "git status --short | head -n 120"
    );
    assert!(!acc.has_buffered_slot(0, 0));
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
        Some(native_tools.clone()),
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

    // Static system message, static_prefix_bytes, tools array, and earlier turns are 100% byte-identical!
    assert_eq!(
        compiled_without.static_prefix_bytes,
        compiled_with.static_prefix_bytes
    );
    assert_eq!(req_without.messages[0], req_with.messages[0]);
    assert_eq!(req_without.messages[1], req_with.messages[1]);
    assert_eq!(req_without.messages[2], req_with.messages[2]);
    assert_eq!(req_without.tools, req_with.tools);

    // Latest user message has exactly ONE trailing <system-reminder> block with scrubbed memory reminders.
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
