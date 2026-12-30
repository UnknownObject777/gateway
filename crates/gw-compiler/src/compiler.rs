use std::path::PathBuf;

use gw_core::{ActiveTier, ChatRequestIr, HarnessPolicy, WorkflowScene};
use serde_json::Value;

use crate::error::CompilerError;
use crate::prompt::{
    append_trailing_system_reminder, build_dynamic_reminder_sections, latest_user_query_text,
    merge_static_prefix, static_system_prompt,
};
use crate::shell::{extract_tool_name, TargetShell};
use crate::skills::{load_matching_skill_snippets, SkillSnippet};
use crate::virtual_tools::{
    normalize_historical_virtual_tool_calls, static_virtual_tools, VirtualToolKind,
};

const DEFAULT_MAX_SKILL_SNIPPETS: usize = 3;
const DEFAULT_MAX_SKILL_CHARS: usize = 2_000;

/// Inputs controlling a single [`AdaptiveCompiler::compile`] invocation.
pub struct CompileInput<'a> {
    pub tier: ActiveTier,
    pub scene: WorkflowScene,
    pub target_shell_hint: Option<&'a str>,
    pub bind_addr: &'a str,
    pub skills_dirs: &'a [PathBuf],
    pub skill_snippets: Option<Vec<SkillSnippet>>,
    pub folded_log_hints: &'a [String],
    pub spot_escalation_reminders: &'a [String],
    pub memory_reminders: &'a [String],
    pub redact: Option<&'a dyn Fn(&str) -> String>,
    pub max_skill_snippets: usize,
    pub max_skill_chars: usize,
}

impl<'a> CompileInput<'a> {
    /// Creates a [`CompileInput`] with safe defaults for `(tier, scene)`.
    #[must_use]
    pub const fn new(tier: ActiveTier, scene: WorkflowScene) -> Self {
        Self {
            tier,
            scene,
            target_shell_hint: None,
            bind_addr: "127.0.0.1:8787",
            skills_dirs: &[],
            skill_snippets: None,
            folded_log_hints: &[],
            spot_escalation_reminders: &[],
            memory_reminders: &[],
            redact: None,
            max_skill_snippets: DEFAULT_MAX_SKILL_SNIPPETS,
            max_skill_chars: DEFAULT_MAX_SKILL_CHARS,
        }
    }

    #[must_use]
    pub const fn with_target_shell_hint(mut self, hint: Option<&'a str>) -> Self {
        self.target_shell_hint = hint;
        self
    }

    #[must_use]
    pub const fn with_bind_addr(mut self, bind_addr: &'a str) -> Self {
        self.bind_addr = bind_addr;
        self
    }

    #[must_use]
    pub const fn with_skills_dirs(mut self, skills_dirs: &'a [PathBuf]) -> Self {
        self.skills_dirs = skills_dirs;
        self
    }

    #[must_use]
    pub fn with_skill_snippets(mut self, snippets: Vec<SkillSnippet>) -> Self {
        self.skill_snippets = Some(snippets);
        self
    }

    #[must_use]
    pub const fn with_folded_log_hints(mut self, hints: &'a [String]) -> Self {
        self.folded_log_hints = hints;
        self
    }

    #[must_use]
    pub const fn with_spot_escalation_reminders(mut self, reminders: &'a [String]) -> Self {
        self.spot_escalation_reminders = reminders;
        self
    }

    #[must_use]
    pub const fn with_memory_reminders(mut self, reminders: &'a [String]) -> Self {
        self.memory_reminders = reminders;
        self
    }

    #[must_use]
    pub const fn with_redactor(mut self, redact: &'a dyn Fn(&str) -> String) -> Self {
        self.redact = Some(redact);
        self
    }

    #[must_use]
    pub const fn with_skill_limits(mut self, max_snippets: usize, max_chars: usize) -> Self {
        self.max_skill_snippets = max_snippets;
        self.max_skill_chars = max_chars;
        self
    }
}

/// Summary metadata produced by [`AdaptiveCompiler::compile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRequest {
    pub tier: ActiveTier,
    pub scene: WorkflowScene,
    pub target_shell: TargetShell,
    pub exposed_virtual_tools: Vec<VirtualToolKind>,
    pub static_prefix_bytes: usize,
    pub normalized_historical_calls: usize,
    pub injected_skill_count: usize,
}

/// `Capability-Adaptive Compiler` shaping `ChatRequestIr` while preserving upstream prefix caching.
#[derive(Debug, Clone, Copy, Default)]
pub struct AdaptiveCompiler;

impl AdaptiveCompiler {
    /// Creates a stateless [`AdaptiveCompiler`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Compiles `ir` in place for `(input.tier, input.scene)` while preserving prefix cache
    /// stability and cross-platform shell compatibility.
    pub fn compile(
        &self,
        ir: &mut ChatRequestIr,
        input: &CompileInput<'_>,
    ) -> Result<CompiledRequest, CompilerError> {
        let target_shell = TargetShell::detect(ir.tools.as_deref(), input.target_shell_hint);

        let normalized_historical_calls = if input.tier == ActiveTier::FlagshipMinimal {
            normalize_historical_virtual_tool_calls(&mut ir.messages, target_shell, input.bind_addr)
        } else {
            0
        };

        let exposed_virtual_tools = compile_tools(ir, input.tier, input.scene, target_shell);

        let prefix = static_system_prompt(
            input.tier,
            input.scene,
            target_shell,
            &exposed_virtual_tools,
        );
        let static_prefix_bytes = prefix.len();
        merge_static_prefix(&mut ir.messages, &prefix);

        let latest_query = latest_user_query_text(&ir.messages);
        let matched_skills = match input.skill_snippets {
            Some(ref preloaded) => preloaded.clone(),
            None => load_matching_skill_snippets(
                input.skills_dirs,
                input.scene,
                &latest_query,
                input.max_skill_snippets,
                input.max_skill_chars,
                input.redact,
            ),
        };
        let injected_skill_count = matched_skills.len();

        let reminder_sections = build_dynamic_reminder_sections(
            input.tier,
            input.scene,
            &exposed_virtual_tools,
            &matched_skills,
            input.folded_log_hints,
            input.spot_escalation_reminders,
            input.memory_reminders,
            input.redact,
        );
        append_trailing_system_reminder(&mut ir.messages, &reminder_sections);

        Ok(CompiledRequest {
            tier: input.tier,
            scene: input.scene,
            target_shell,
            exposed_virtual_tools,
            static_prefix_bytes,
            normalized_historical_calls,
            injected_skill_count,
        })
    }
}

fn compile_tools(
    ir: &mut ChatRequestIr,
    tier: ActiveTier,
    scene: WorkflowScene,
    target_shell: TargetShell,
) -> Vec<VirtualToolKind> {
    if tier == ActiveTier::FlagshipMinimal {
        return Vec::new();
    }

    let Some(ref mut inbound_tools) = ir.tools else {
        return Vec::new();
    };

    let lock_file_edit = scene.harness_policy() == HarnessPolicy::LockFileEdit;
    let mut filtered: Vec<Value> = inbound_tools
        .iter()
        .filter(|tool| !should_hide_tool(tool, lock_file_edit))
        .cloned()
        .collect();

    let has_inspect_archived_log = filtered
        .iter()
        .any(|tool| extract_tool_name(tool) == Some("inspect_archived_log"));
    let include_inspect = !has_inspect_archived_log;

    let mut exposed = vec![
        VirtualToolKind::SafeCodeSearch,
        VirtualToolKind::RunScopedTest,
        VirtualToolKind::GitStatusOrDiff,
    ];
    if include_inspect {
        exposed.push(VirtualToolKind::InspectArchivedLog);
    }

    filtered.extend(static_virtual_tools(
        target_shell,
        include_inspect,
        lock_file_edit,
    ));
    *inbound_tools = filtered;

    exposed
}

fn should_hide_tool(tool: &Value, lock_file_edit: bool) -> bool {
    let Some(name) = extract_tool_name(tool) else {
        return false;
    };
    if matches!(name, "bash" | "pwsh") {
        return true;
    }
    if VirtualToolKind::from_tool_name(name).is_some()
        && name != VirtualToolKind::InspectArchivedLog.as_tool_name()
    {
        return true;
    }
    if lock_file_edit && matches!(name, "edit" | "write" | "apply_patch") {
        return true;
    }
    false
}
