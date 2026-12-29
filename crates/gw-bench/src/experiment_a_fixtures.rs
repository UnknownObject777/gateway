use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::{Json, Router};
use gw_core::{
    ActiveTier, GatewayConfig, ModelAliasConfig, ModelPricingCatalog, ProjectClassification,
    RouteTrustLevel, StreamOptionsMode, TrackConfig, TrackHealthRegistry, WorkflowScene,
};
use gw_memory::{MemoryBackend, MemoryKind, RecordMemoryInput, SqliteMemoryStore};
use gw_proxy::{ProxyRuntime, ProxyState};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use serde_json::{json, Value};

use crate::error::BenchError;

pub(super) const FLASH_INPUT_COST_PER_TOKEN: f64 = 0.000_000_30;
pub(super) const FLASH_CACHED_INPUT_COST_PER_TOKEN: f64 = 0.000_000_03;
pub(super) const FLASH_OUTPUT_COST_PER_TOKEN: f64 = 0.000_000_60;

#[derive(Clone, Copy)]
pub(super) struct ExoskeletonTask {
    pub id: &'static str,
    pub scene: WorkflowScene,
    pub prompt: &'static str,
    pub expected_convention_token: &'static str,
    pub requires_virtual_tool: bool,
}

const fn task(
    id: &'static str,
    scene: WorkflowScene,
    prompt: &'static str,
    expected_convention_token: &'static str,
    requires_virtual_tool: bool,
) -> ExoskeletonTask {
    ExoskeletonTask {
        id,
        scene,
        prompt,
        expected_convention_token,
        requires_virtual_tool,
    }
}

pub(super) const EXOSKELETON_TASKS: [ExoskeletonTask; 12] = [
    task("exp_a_01", WorkflowScene::Review, "Review crates/gw-memory/src/sqlite.rs for SQLite WAL busy_timeout initialization order.", "busy_timeout", true),
    task("exp_a_02", WorkflowScene::Ask, "Search repository UI components and explain which base design tokens replace slate classes.", "base-0..1000", true),
    task("exp_a_03", WorkflowScene::Review, "Inspect git diff on crates/gw-proxy to verify Prefix Cache static prompt preservation.", "system-reminder", true),
    task("exp_a_04", WorkflowScene::Ask, "Check git status and locate Credential Broker vault:// URI parsing boundaries.", "vault://", true),
    task("exp_a_05", WorkflowScene::Refactor, "Run scoped Cargo tests for SQLite WAL busy_timeout connection setup and summarize the fix.", "busy_timeout", true),
    task("exp_a_06", WorkflowScene::Refactor, "Refactor Svelte governance badge classes to follow @gateway/ui base design tokens and run tests.", "base-0..1000", true),
    task("exp_a_07", WorkflowScene::Refactor, "Update trailing prompt context injection so Prefix Cache static prefix remains byte-identical.", "system-reminder", true),
    task("exp_a_08", WorkflowScene::Refactor, "Add vault:// URI validation unit test and execute cargo_test runner cleanly.", "vault://", true),
    task("exp_a_09", WorkflowScene::Tutor, "Walk me step by step through SQLite WAL busy_timeout locking invariants in this codebase.", "busy_timeout", true),
    task("exp_a_10", WorkflowScene::Tutor, "Teach me why @gateway/ui enforces achromatic base-0..1000 design tokens across Svelte views.", "base-0..1000", true),
    task("exp_a_11", WorkflowScene::Review, "Audit vault:// credential references across configs to confirm zero plaintext keys.", "vault://", false),
    task("exp_a_12", WorkflowScene::Ask, "Summarize how trailing system-reminder blocks protect upstream Prefix Cache hit rates.", "system-reminder", false),
];

#[derive(Default)]
pub(super) struct ScriptedFlashUpstream {
    warm_prefixes: Mutex<HashSet<String>>,
}

pub(super) async fn scripted_flash_handler(
    State(state): State<Arc<ScriptedFlashUpstream>>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let messages = payload
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tools = payload
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let tool_names: Vec<&str> = tools
        .iter()
        .filter_map(|t| {
            t.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
        })
        .collect();
    let has_virtual_tools = tool_names.contains(&"safe_code_search")
        && tool_names.contains(&"run_scoped_test")
        && tool_names.contains(&"git_status_or_diff");
    let has_unconstrained_edit = tool_names.contains(&"edit");
    let has_any_tools = !tool_names.is_empty();

    let sys_text = messages
        .first()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        .and_then(|m| m.get("content").and_then(Value::as_str))
        .unwrap_or("");
    let tools_sig = Value::Array(tools).to_string();

    let cache_hit = if sys_text.is_empty() {
        false
    } else if let Ok(mut guard) = state.warm_prefixes.lock() {
        !guard.insert(format!("{sys_text}::{tools_sig}"))
    } else {
        false
    };

    let saw_tool_result = messages
        .iter()
        .any(|m| m.get("role").and_then(Value::as_str) == Some("tool"));
    let full_prompt_blob = Value::Array(messages).to_string();
    let has_cognitive_memory = full_prompt_blob.contains("[Cognitive Memory]");

    let prompt_tokens = 900_u64;
    let cached_tokens = if cache_hit { 720_u64 } else { 0_u64 };

    if !saw_tool_result && has_any_tools {
        return Json(build_turn1_tool_response(
            &full_prompt_blob,
            has_virtual_tools,
            has_unconstrained_edit,
            prompt_tokens,
            cached_tokens,
        ));
    }

    Json(build_turn2_answer_response(
        &full_prompt_blob,
        has_cognitive_memory,
        prompt_tokens,
        cached_tokens,
    ))
}

fn build_turn1_tool_response(
    full_prompt_blob: &str,
    has_virtual_tools: bool,
    has_unconstrained_edit: bool,
    prompt_tokens: u64,
    cached_tokens: u64,
) -> Value {
    if has_virtual_tools {
        let (vtool, vargs) =
            if full_prompt_blob.contains("git diff") || full_prompt_blob.contains("git status") {
                ("git_status_or_diff", r#"{"mode":"status","max_lines":60}"#)
            } else if full_prompt_blob.contains("Run scoped")
                || full_prompt_blob.contains("run tests")
                || full_prompt_blob.contains("cargo_test")
            {
                (
                    "run_scoped_test",
                    r#"{"runner":"cargo_test","package":"gw-core"}"#,
                )
            } else {
                (
                    "safe_code_search",
                    r#"{"pattern":"busy_timeout","max_results":20}"#,
                )
            };
        return json!({
            "id": "chatcmpl-exp-a-turn1-gw",
            "object": "chat.completion",
            "model": "deepseek-v3-flash",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": Value::Null,
                    "tool_calls": [{
                        "id": "call_exp_a_1",
                        "type": "function",
                        "function": { "name": vtool, "arguments": vargs }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": 48,
                "total_tokens": prompt_tokens + 48,
                "prompt_tokens_details": { "cached_tokens": cached_tokens }
            }
        });
    }

    let (raw_tool, raw_args) = if has_unconstrained_edit
        && (full_prompt_blob.contains("Review") || full_prompt_blob.contains("Audit"))
    {
        (
            "edit",
            r#"{"path":"crates/gw-memory/src/sqlite.rs","patch":"mutating during review"}"#,
        )
    } else if full_prompt_blob.contains("Search")
        || full_prompt_blob.contains("Run scoped")
        || full_prompt_blob.contains("Walk me")
    {
        (
            "bash",
            r#"{"command":"grep -P '(?<=foo)bar' * && rm -rf /tmp/probe"}"#,
        )
    } else {
        ("bash", r#"{"command":"git status -sb"}"#)
    };

    json!({
        "id": "chatcmpl-exp-a-turn1-direct",
        "object": "chat.completion",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": Value::Null,
                "tool_calls": [{
                    "id": "call_exp_a_raw_1",
                    "type": "function",
                    "function": { "name": raw_tool, "arguments": raw_args }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": 110,
            "total_tokens": prompt_tokens + 110,
            "prompt_tokens_details": { "cached_tokens": 0 }
        }
    })
}

fn build_turn2_answer_response(
    full_prompt_blob: &str,
    has_cognitive_memory: bool,
    prompt_tokens: u64,
    cached_tokens: u64,
) -> Value {
    let (answer, out_tokens) = if has_cognitive_memory {
        (
            "Verified with repository conventions: set PRAGMA busy_timeout = 5000 before WAL, \
             use base-0..1000 tokens exclusively, keep vault:// references zero-plaintext, and \
             append dynamic context via trailing <system-reminder> blocks.",
            96_u64,
        )
    } else if full_prompt_blob.contains("Audit vault://")
        || full_prompt_blob.contains("Summarize how trailing system-reminder")
    {
        (
            "Summary: use vault:// references in configs and trailing system-reminder blocks.",
            210_u64,
        )
    } else {
        (
            "Generic answer without repository memory: use bg-slate-500 classes and enable WAL directly.",
            260_u64,
        )
    };

    json!({
        "id": "chatcmpl-exp-a-turn2",
        "object": "chat.completion",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": answer },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": out_tokens,
            "total_tokens": prompt_tokens + out_tokens,
            "prompt_tokens_details": { "cached_tokens": cached_tokens }
        }
    })
}

pub(super) async fn seed_exoskeleton_memories(store: &SqliteMemoryStore) -> Result<(), BenchError> {
    let entries = [
        (
            MemoryKind::Pitfall,
            WorkflowScene::Review,
            "SQLite WAL busy_timeout ordering",
            "Opening SQLite connection",
            "Set PRAGMA busy_timeout = 5000 before PRAGMA journal_mode = WAL",
            Some("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;"),
        ),
        (
            MemoryKind::Pitfall,
            WorkflowScene::Refactor,
            "SQLite WAL busy_timeout ordering in refactor",
            "Refactoring SQLite connection initialization",
            "Always configure busy_timeout = 5000 prior to WAL",
            Some("PRAGMA busy_timeout = 5000;"),
        ),
        (
            MemoryKind::DiclExemplar,
            WorkflowScene::Ask,
            "Achromatic base-0..1000 design tokens",
            "Styling @gateway/ui and Svelte console views",
            "Replace slate/zinc/neutral classes with base-0..1000 tokens and system-reminder vault:// rules",
            Some("class=\"border-base-100 bg-base-0 text-base-950\""),
        ),
        (
            MemoryKind::DiclExemplar,
            WorkflowScene::Refactor,
            "Svelte base-0..1000 token discipline & Prefix Cache system-reminder",
            "Refactoring Svelte components or prompt compiler",
            "Use base-0..1000 semantic tokens, vault:// URIs, and trailing <system-reminder> blocks",
            Some("<system-reminder> trailing block with base-0..1000"),
        ),
        (
            MemoryKind::TutorProfile,
            WorkflowScene::Tutor,
            "Codebase Tutor Invariants",
            "Teaching SQLite busy_timeout and base-0..1000 design tokens",
            "Walk through PRAGMA busy_timeout ordering and achromatic base-0..1000 token purity",
            None,
        ),
    ];

    for (idx, (kind, scene, title, trigger, fix, exemplar)) in entries.into_iter().enumerate() {
        store
            .record_memory(RecordMemoryInput {
                id: Some(format!("mem_exp_a_{idx}")),
                project_id: "default".to_string(),
                classification: ProjectClassification::PublicL1,
                kind,
                scene: Some(scene),
                title: title.to_string(),
                trigger_condition: trigger.to_string(),
                error_pattern: String::new(),
                recommended_fix: fix.to_string(),
                negative_snippet: None,
                positive_snippet: exemplar.map(str::to_string),
                anchor_paths: Vec::new(),
                now_ms: 1_700_000_000_000,
            })
            .await
            .map_err(|err| BenchError::ProxySetup(err.to_string()))?;
    }
    Ok(())
}

pub(super) fn build_exp_a_gateway(
    upstream_base_url: &str,
    redactor: &Arc<SecretRedactor>,
    memory: Arc<dyn MemoryBackend>,
) -> Result<Router, BenchError> {
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings: BTreeMap::new(),
            dotenv_path: None,
        },
    ));
    broker
        .set_secret("exp_a_flash", "dummy-exp-a-flash-token-0001")
        .map_err(|err| BenchError::ProxySetup(err.to_string()))?;

    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flash-default".to_string(),
        ModelAliasConfig {
            track: "flash_track".to_string(),
            upstream_model: "deepseek-v3-flash".to_string(),
            tier: Some(ActiveTier::FlashGuided),
            model_family: Some("deepseek".to_string()),
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            input_cost_per_token: Some(FLASH_INPUT_COST_PER_TOKEN),
            output_cost_per_token: Some(FLASH_OUTPUT_COST_PER_TOKEN),
            cache_read_input_token_cost: Some(FLASH_CACHED_INPUT_COST_PER_TOKEN),
            output_cost_per_reasoning_token: None,
        },
    );

    let mut cfg = GatewayConfig {
        skills_dirs: Vec::new(),
        tracks: vec![TrackConfig {
            id: "flash_track".to_string(),
            provider: "openai".to_string(),
            base_url: format!("{upstream_base_url}/v1"),
            api_key_ref: "vault://exp_a_flash".to_string(),
            trust_level: RouteTrustLevel::Verified3rd,
            tier: ActiveTier::FlashGuided,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 10,
            baseline_track: None,
        }],
        model_aliases: aliases,
        ..GatewayConfig::default()
    };
    cfg.memory.top_k = 4;

    let config = Arc::new(cfg);
    let health = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    health.set_configured("flash_track", true);
    let pricing = Arc::new(ModelPricingCatalog::from_embedded().unwrap_or_default());

    let runtime = ProxyRuntime::new(
        config,
        broker,
        Arc::clone(redactor),
        health,
        pricing,
        None,
        reqwest::Client::new(),
    )
    .with_memory(memory);

    Ok(gw_proxy::router(ProxyState::from_runtime(runtime)))
}
