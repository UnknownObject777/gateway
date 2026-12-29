use std::collections::BTreeMap;

use gw_core::ChatMessageIr;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::ToolLoweringError;
use crate::shell::{
    escape_single_quoted, normalize_loopback_base_url, validate_blob_id, validate_filter,
    validate_glob, validate_package, validate_pattern, validate_relative_path, TargetShell,
};

/// Maximum buffered virtual tool-call arguments size per slot (`64 KiB`).
pub const MAX_VIRTUAL_TOOL_ARGS_BYTES: usize = 65_536;

/// Strict virtual tools exposed to `FlashGuided` models and lowered to native `bash`/`pwsh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualToolKind {
    SafeCodeSearch,
    RunScopedTest,
    GitStatusOrDiff,
    InspectArchivedLog,
}

impl VirtualToolKind {
    /// Returns the canonical `OpenAI` function tool name.
    #[must_use]
    pub const fn as_tool_name(self) -> &'static str {
        match self {
            Self::SafeCodeSearch => "safe_code_search",
            Self::RunScopedTest => "run_scoped_test",
            Self::GitStatusOrDiff => "git_status_or_diff",
            Self::InspectArchivedLog => "inspect_archived_log",
        }
    }

    /// Resolves a function tool name to a [`VirtualToolKind`] if it is a gateway virtual tool.
    #[must_use]
    pub fn from_tool_name(name: &str) -> Option<Self> {
        match name {
            "safe_code_search" => Some(Self::SafeCodeSearch),
            "run_scoped_test" => Some(Self::RunScopedTest),
            "git_status_or_diff" => Some(Self::GitStatusOrDiff),
            "inspect_archived_log" => Some(Self::InspectArchivedLog),
            _ => None,
        }
    }

    #[must_use]
    pub(crate) fn canonical_set(tools: &[Self]) -> Vec<Self> {
        let mut out = tools.to_vec();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Output of lowering a validated virtual tool call into a native `bash`/`pwsh` invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoweredToolCall {
    pub source_tool: VirtualToolKind,
    pub target_tool_name: &'static str,
    pub command: String,
    pub description: String,
    pub arguments_json: String,
}

/// Completed virtual tool call emitted by [`VirtualToolAccumulator`] upon slot completion/flush.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedVirtualSlot {
    pub choice_index: usize,
    pub tool_index: usize,
    pub id: Option<String>,
    pub call_type: Option<String>,
    pub lowered: LoweredToolCall,
}

/// Outcome of feeding an incremental SSE tool-call delta into [`VirtualToolAccumulator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccumulateAction {
    /// Non-virtual native tool delta; caller should forward immediately.
    Passthrough,
    /// Virtual tool delta buffered within the `64 KiB` slot limit.
    Buffered,
    /// Slot rotated to a new virtual tool `id`; previous slot was lowered and flushed.
    FlushedVirtual(CompletedVirtualSlot),
    /// Slot rotated to a native tool `id`; previous virtual slot was lowered and flushed,
    /// and the current delta should pass through.
    FlushedThenPassthrough(CompletedVirtualSlot),
}

#[derive(Debug, Clone)]
struct BufferedVirtualSlot {
    id: Option<String>,
    call_type: Option<String>,
    kind: VirtualToolKind,
    arguments: String,
}

/// Bounded per-slot accumulator (`64 KiB` cap) for SSE virtual tool calls prior to lowering.
#[derive(Debug, Clone)]
pub struct VirtualToolAccumulator {
    target_shell: TargetShell,
    bind_addr: String,
    slots: BTreeMap<(usize, usize), BufferedVirtualSlot>,
}

impl VirtualToolAccumulator {
    /// Creates a new accumulator targeting `target_shell` and loopback `bind_addr`.
    #[must_use]
    pub fn new(target_shell: TargetShell, bind_addr: impl Into<String>) -> Self {
        Self {
            target_shell,
            bind_addr: bind_addr.into(),
            slots: BTreeMap::new(),
        }
    }

    /// Returns `true` if `name` matches one of the gateway's virtual tools.
    #[must_use]
    pub fn is_virtual_tool_name(name: &str) -> bool {
        VirtualToolKind::from_tool_name(name).is_some()
    }

    /// Returns `true` if `(choice_index, tool_index)` currently holds a buffered virtual tool call.
    #[must_use]
    pub fn has_buffered_slot(&self, choice_index: usize, tool_index: usize) -> bool {
        self.slots.contains_key(&(choice_index, tool_index))
    }

    /// Returns the number of argument bytes currently buffered for `(choice_index, tool_index)`.
    #[must_use]
    pub fn buffered_bytes(&self, choice_index: usize, tool_index: usize) -> usize {
        self.slots
            .get(&(choice_index, tool_index))
            .map_or(0, |slot| slot.arguments.len())
    }

    /// Processes a single SSE tool-call delta, withholding virtual tool calls up to `64 KiB`.
    pub fn push_delta(
        &mut self,
        choice_index: usize,
        tool_index: usize,
        id: Option<&str>,
        call_type: Option<&str>,
        name: Option<&str>,
        arguments_fragment: Option<&str>,
    ) -> Result<AccumulateAction, ToolLoweringError> {
        let key = (choice_index, tool_index);
        let incoming_id = id.map(str::trim).filter(|s| !s.is_empty());
        let incoming_name = name.map(str::trim).filter(|s| !s.is_empty());
        let incoming_virtual = incoming_name.and_then(VirtualToolKind::from_tool_name);

        if let Some(slot) = self.slots.get_mut(&key) {
            let rotated_id = matches!(
                (slot.id.as_deref(), incoming_id),
                (Some(prev_id), Some(new_id)) if prev_id != new_id
            );
            let rotated_to_native = incoming_name.is_some() && incoming_virtual.is_none();
            let rotated_virtual_kind = incoming_virtual.is_some_and(|k| k != slot.kind);

            if rotated_id || rotated_to_native || rotated_virtual_kind {
                if let Some(flushed) = self.finish_slot(choice_index, tool_index)? {
                    if let Some(new_kind) = incoming_virtual {
                        let mut new_slot = BufferedVirtualSlot {
                            id: incoming_id.map(str::to_string),
                            call_type: call_type.map(str::to_string),
                            kind: new_kind,
                            arguments: String::new(),
                        };
                        append_bounded_fragment(&mut new_slot.arguments, arguments_fragment)?;
                        self.slots.insert(key, new_slot);
                        return Ok(AccumulateAction::FlushedVirtual(flushed));
                    }
                    return Ok(AccumulateAction::FlushedThenPassthrough(flushed));
                }
            } else {
                if slot.id.is_none() {
                    if let Some(new_id) = incoming_id {
                        slot.id = Some(new_id.to_string());
                    }
                }
                if slot.call_type.is_none() {
                    if let Some(ct) = call_type {
                        slot.call_type = Some(ct.to_string());
                    }
                }
                if let Err(err) = append_bounded_fragment(&mut slot.arguments, arguments_fragment) {
                    self.slots.remove(&key);
                    return Err(err);
                }
                return Ok(AccumulateAction::Buffered);
            }
        }

        let Some(kind) = incoming_virtual else {
            return Ok(AccumulateAction::Passthrough);
        };

        let mut new_slot = BufferedVirtualSlot {
            id: incoming_id.map(str::to_string),
            call_type: call_type.map(str::to_string),
            kind,
            arguments: String::new(),
        };
        append_bounded_fragment(&mut new_slot.arguments, arguments_fragment)?;
        self.slots.insert(key, new_slot);
        Ok(AccumulateAction::Buffered)
    }

    /// Finalizes, validates, and lowers a single buffered slot.
    pub fn finish_slot(
        &mut self,
        choice_index: usize,
        tool_index: usize,
    ) -> Result<Option<CompletedVirtualSlot>, ToolLoweringError> {
        let Some(slot) = self.slots.remove(&(choice_index, tool_index)) else {
            return Ok(None);
        };
        let lowered = lower_virtual_tool_call_json(
            slot.kind.as_tool_name(),
            &slot.arguments,
            self.target_shell,
            &self.bind_addr,
        )?;
        Ok(Some(CompletedVirtualSlot {
            choice_index,
            tool_index,
            id: slot.id,
            call_type: slot.call_type,
            lowered,
        }))
    }

    /// Finalizes, validates, and lowers all buffered virtual tool slots in deterministic order.
    pub fn finish_all(&mut self) -> Result<Vec<CompletedVirtualSlot>, ToolLoweringError> {
        let keys: Vec<(usize, usize)> = self.slots.keys().copied().collect();
        let mut out = Vec::with_capacity(keys.len());
        for (choice_index, tool_index) in keys {
            if let Some(completed) = self.finish_slot(choice_index, tool_index)? {
                out.push(completed);
            }
        }
        Ok(out)
    }

    /// Drops any buffered state for `(choice_index, tool_index)` without lowering.
    pub fn clear_slot(&mut self, choice_index: usize, tool_index: usize) {
        self.slots.remove(&(choice_index, tool_index));
    }
}

fn append_bounded_fragment(
    buf: &mut String,
    fragment: Option<&str>,
) -> Result<(), ToolLoweringError> {
    let Some(frag) = fragment else {
        return Ok(());
    };
    let actual_bytes = buf.len().saturating_add(frag.len());
    if actual_bytes > MAX_VIRTUAL_TOOL_ARGS_BYTES {
        return Err(ToolLoweringError::ArgumentsTooLarge {
            max_bytes: MAX_VIRTUAL_TOOL_ARGS_BYTES,
            actual_bytes,
        });
    }
    buf.push_str(frag);
    Ok(())
}

/// Builds the deterministic static virtual JSON-Schema tool declarations for `FlashGuided`.
#[must_use]
pub fn static_virtual_tools(
    target_shell: TargetShell,
    include_inspect_archived_log: bool,
    lock_file_edit: bool,
) -> Vec<Value> {
    let mode_suffix = if lock_file_edit {
        format!(
            " Read-only workspace policy active (lowered to `{}`).",
            target_shell.as_tool_name()
        )
    } else {
        format!(
            " Scoped workspace mode (lowered to `{}`).",
            target_shell.as_tool_name()
        )
    };

    let mut tools = vec![
        safe_code_search_schema(&mode_suffix),
        run_scoped_test_schema(&mode_suffix),
        git_status_or_diff_schema(&mode_suffix),
    ];

    if include_inspect_archived_log {
        tools.push(inspect_archived_log_schema(&mode_suffix));
    }

    tools
}

fn safe_code_search_schema(mode_suffix: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": VirtualToolKind::SafeCodeSearch.as_tool_name(),
            "description": format!(
                "Search workspace source files using fixed-string ripgrep without shell expansion.{mode_suffix}"
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 256,
                        "description": "Exact fixed-string pattern to search for."
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional relative file or directory path within the workspace."
                    },
                    "glob": {
                        "type": "string",
                        "description": "Optional file glob filter such as '*.rs' or 'crates/**/*.rs'."
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "Maximum matches to return (1..=100, default 50)."
                    }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }
        }
    })
}

fn run_scoped_test_schema(mode_suffix: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": VirtualToolKind::RunScopedTest.as_tool_name(),
            "description": format!(
                "Run a scoped project test or check runner.{mode_suffix}"
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "runner": {
                        "type": "string",
                        "enum": ["cargo_test", "cargo_check", "npm_test", "pnpm_test", "pytest"],
                        "description": "Allowed test or typecheck runner."
                    },
                    "filter": {
                        "type": "string",
                        "description": "Optional test name filter."
                    },
                    "package": {
                        "type": "string",
                        "description": "Optional Cargo package name."
                    }
                },
                "required": ["runner"],
                "additionalProperties": false
            }
        }
    })
}

fn git_status_or_diff_schema(mode_suffix: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": VirtualToolKind::GitStatusOrDiff.as_tool_name(),
            "description": format!(
                "Inspect read-only git repository status, diff, diff stat, or compact commit log.{mode_suffix}"
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["status", "diff", "diff_stat", "log_oneline"],
                        "description": "Read-only git inspection mode."
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional relative path scope."
                    },
                    "max_lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum output lines (1..=200, default 120)."
                    }
                },
                "required": ["mode"],
                "additionalProperties": false
            }
        }
    })
}

fn inspect_archived_log_schema(mode_suffix: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": VirtualToolKind::InspectArchivedLog.as_tool_name(),
            "description": format!(
                "Inspect paged line ranges from a folded archived tool log blob.{mode_suffix}"
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "blob_id": {
                        "type": "string",
                        "pattern": "^blob_[A-Za-z0-9_-]{8,64}$",
                        "description": "Archived log blob identifier."
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based inclusive start line."
                    },
                    "end_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based inclusive end line (at most 400 lines per request)."
                    }
                },
                "required": ["blob_id", "start_line", "end_line"],
                "additionalProperties": false
            }
        }
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SafeCodeSearchArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    max_results: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunScopedTestArgs {
    runner: String,
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    package: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GitStatusOrDiffArgs {
    mode: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    max_lines: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectArchivedLogArgs {
    blob_id: String,
    start_line: u64,
    end_line: u64,
}

/// Validates and lowers a virtual tool call's raw JSON arguments string into a safe native shell command.
pub fn lower_virtual_tool_call_json(
    tool_name: &str,
    arguments_json: &str,
    target_shell: TargetShell,
    bind_addr: &str,
) -> Result<LoweredToolCall, ToolLoweringError> {
    let kind = VirtualToolKind::from_tool_name(tool_name)
        .ok_or_else(|| ToolLoweringError::UnknownVirtualTool(tool_name.to_string()))?;
    if arguments_json.len() > MAX_VIRTUAL_TOOL_ARGS_BYTES {
        return Err(ToolLoweringError::ArgumentsTooLarge {
            max_bytes: MAX_VIRTUAL_TOOL_ARGS_BYTES,
            actual_bytes: arguments_json.len(),
        });
    }
    let parsed: Value = serde_json::from_str(arguments_json)
        .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;
    lower_virtual_tool_call(kind, &parsed, target_shell, bind_addr)
}

/// Validates and lowers a parsed JSON value for `kind` into a safe native shell command.
pub fn lower_virtual_tool_call(
    kind: VirtualToolKind,
    arguments: &Value,
    target_shell: TargetShell,
    bind_addr: &str,
) -> Result<LoweredToolCall, ToolLoweringError> {
    let (command, description) = match kind {
        VirtualToolKind::SafeCodeSearch => lower_safe_code_search(arguments, target_shell)?,
        VirtualToolKind::RunScopedTest => lower_run_scoped_test(arguments, target_shell)?,
        VirtualToolKind::GitStatusOrDiff => lower_git_status_or_diff(arguments, target_shell)?,
        VirtualToolKind::InspectArchivedLog => {
            lower_inspect_archived_log(arguments, target_shell, bind_addr)?
        }
    };

    let arguments_json = serde_json::to_string(&json!({
        "command": command,
        "description": description,
    }))
    .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;

    Ok(LoweredToolCall {
        source_tool: kind,
        target_tool_name: target_shell.as_tool_name(),
        command,
        description,
        arguments_json,
    })
}

fn lower_safe_code_search(
    arguments: &Value,
    target_shell: TargetShell,
) -> Result<(String, String), ToolLoweringError> {
    let args: SafeCodeSearchArgs = serde_json::from_value(arguments.clone())
        .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;

    let pattern = validate_pattern(&args.pattern)?;
    let max_results = args.max_results.unwrap_or(50).clamp(1, 100);
    let path_or_dot = match args.path.as_deref() {
        Some(path) => validate_relative_path(path)?,
        None => ".",
    };
    let glob_flag = match args.glob.as_deref() {
        Some(glob) => {
            let valid_glob = validate_glob(glob)?;
            format!(" --glob {}", escape_single_quoted(target_shell, valid_glob))
        }
        None => String::new(),
    };

    let q_pattern = escape_single_quoted(target_shell, pattern);
    let q_path = escape_single_quoted(target_shell, path_or_dot);
    let command = format!(
        "rg -n --fixed-strings --max-count {max_results}{glob_flag} -- {q_pattern} {q_path}"
    );
    let description = format!("Lowered safe_code_search in '{path_or_dot}'");
    Ok((command, description))
}

fn lower_run_scoped_test(
    arguments: &Value,
    target_shell: TargetShell,
) -> Result<(String, String), ToolLoweringError> {
    let args: RunScopedTestArgs = serde_json::from_value(arguments.clone())
        .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;

    let package = match args.package.as_deref() {
        Some(pkg) => Some(validate_package(pkg)?),
        None => None,
    };
    let filter = match args.filter.as_deref() {
        Some(flt) => Some(validate_filter(flt)?),
        None => None,
    };

    let command = match args.runner.as_str() {
        "cargo_test" => {
            let mut cmd = "cargo test".to_string();
            if let Some(pkg) = package {
                cmd.push_str(" --package ");
                cmd.push_str(&escape_single_quoted(target_shell, pkg));
            }
            if let Some(flt) = filter {
                cmd.push(' ');
                cmd.push_str(&escape_single_quoted(target_shell, flt));
            }
            cmd
        }
        "cargo_check" => {
            let mut cmd = "cargo check".to_string();
            if let Some(pkg) = package {
                cmd.push_str(" --package ");
                cmd.push_str(&escape_single_quoted(target_shell, pkg));
            }
            cmd
        }
        "npm_test" => match filter {
            Some(flt) => {
                let q_flt = escape_single_quoted(target_shell, flt);
                match target_shell {
                    TargetShell::Bash => format!("npm test -- {q_flt}"),
                    TargetShell::Pwsh => format!("npm test '--' {q_flt}"),
                }
            }
            None => "npm test".to_string(),
        },
        "pnpm_test" => match filter {
            Some(flt) => {
                let q_flt = escape_single_quoted(target_shell, flt);
                match target_shell {
                    TargetShell::Bash => format!("pnpm test -- {q_flt}"),
                    TargetShell::Pwsh => format!("pnpm test '--' {q_flt}"),
                }
            }
            None => "pnpm test".to_string(),
        },
        "pytest" => match filter {
            Some(flt) => format!("pytest -k {}", escape_single_quoted(target_shell, flt)),
            None => "pytest".to_string(),
        },
        other => return Err(ToolLoweringError::UnsupportedRunner(other.to_string())),
    };

    let description = format!("Lowered run_scoped_test ({})", args.runner);
    Ok((command, description))
}

fn lower_git_status_or_diff(
    arguments: &Value,
    target_shell: TargetShell,
) -> Result<(String, String), ToolLoweringError> {
    let args: GitStatusOrDiffArgs = serde_json::from_value(arguments.clone())
        .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;

    let max_lines = args.max_lines.unwrap_or(120).clamp(1, 200);
    let path_suffix = match args.path.as_deref() {
        Some(path) => {
            let valid_path = validate_relative_path(path)?;
            format!(" -- {}", escape_single_quoted(target_shell, valid_path))
        }
        None => String::new(),
    };

    let pipe_limiter = match target_shell {
        TargetShell::Bash => format!(" | head -n {max_lines}"),
        TargetShell::Pwsh => format!(" | Select-Object -First {max_lines}"),
    };

    let command = match args.mode.as_str() {
        "status" => format!("git status --short{path_suffix}{pipe_limiter}"),
        "diff" => format!("git diff{path_suffix}{pipe_limiter}"),
        "diff_stat" => format!("git diff --stat{path_suffix}{pipe_limiter}"),
        "log_oneline" => format!("git log --oneline -n {max_lines}{path_suffix}"),
        other => return Err(ToolLoweringError::UnsupportedGitMode(other.to_string())),
    };

    let description = format!("Lowered git_status_or_diff ({})", args.mode);
    Ok((command, description))
}

fn lower_inspect_archived_log(
    arguments: &Value,
    target_shell: TargetShell,
    bind_addr: &str,
) -> Result<(String, String), ToolLoweringError> {
    let args: InspectArchivedLogArgs = serde_json::from_value(arguments.clone())
        .map_err(|err| ToolLoweringError::InvalidJson(err.to_string()))?;

    let blob_id = validate_blob_id(&args.blob_id)?;
    if args.start_line < 1 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "start_line",
            reason: "start_line must be >= 1".to_string(),
        });
    }
    if args.end_line < args.start_line {
        return Err(ToolLoweringError::InvalidArgument {
            field: "end_line",
            reason: "end_line must be >= start_line".to_string(),
        });
    }
    if args.end_line - args.start_line >= 400 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "end_line",
            reason: "line range must be < 400 lines per request".to_string(),
        });
    }

    let base_url = normalize_loopback_base_url(bind_addr)?;
    let url = format!(
        "{base_url}/api/blobs/{blob_id}?start_line={}&end_line={}",
        args.start_line, args.end_line
    );
    let q_url = escape_single_quoted(target_shell, &url);

    let command = match target_shell {
        TargetShell::Bash => format!("curl -fsS {q_url}"),
        TargetShell::Pwsh => format!("Invoke-RestMethod -Uri {q_url}"),
    };
    let description = format!(
        "Lowered inspect_archived_log for {blob_id} ({}..={})",
        args.start_line, args.end_line
    );
    Ok((command, description))
}

/// Rewrites historical virtual tool calls inside `assistant.tool_calls` to the detected native
/// shell (`"bash"` or `"pwsh"`) so upstream models running `FlagshipMinimal` never reject unknown
/// historical tool names.
pub fn normalize_historical_virtual_tool_calls(
    messages: &mut [ChatMessageIr],
    target_shell: TargetShell,
    bind_addr: &str,
) -> usize {
    let mut normalized_count = 0usize;

    for msg in messages.iter_mut() {
        if msg.role != "assistant" {
            continue;
        }
        let Some(ref mut tool_calls) = msg.tool_calls else {
            continue;
        };

        let mut notes: Vec<String> = Vec::new();
        for tc in tool_calls.iter_mut() {
            let Some(tc_obj) = tc.as_object_mut() else {
                continue;
            };
            let Some(func_obj) = tc_obj.get_mut("function").and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(raw_name) = func_obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                continue;
            };
            if VirtualToolKind::from_tool_name(&raw_name).is_none() {
                continue;
            }

            let raw_args = func_obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("");

            match lower_virtual_tool_call_json(&raw_name, raw_args, target_shell, bind_addr) {
                Ok(lowered) => {
                    func_obj.insert(
                        "name".to_string(),
                        Value::String(lowered.target_tool_name.to_string()),
                    );
                    func_obj.insert(
                        "arguments".to_string(),
                        Value::String(lowered.arguments_json),
                    );
                }
                Err(err) => {
                    let safe_desc =
                        format!("Annotated invalid legacy virtual tool call '{raw_name}': {err}");
                    let safe_args = serde_json::to_string(&json!({
                        "command": ": # invalid legacy virtual tool call omitted",
                        "description": safe_desc,
                    }))
                    .unwrap_or_else(|_| {
                        "{\"command\":\": # invalid legacy virtual tool call omitted\"}".to_string()
                    });
                    func_obj.insert(
                        "name".to_string(),
                        Value::String(target_shell.as_tool_name().to_string()),
                    );
                    func_obj.insert("arguments".to_string(), Value::String(safe_args));
                    notes.push(format!(
                        "[gateway note: historical virtual tool call '{raw_name}' had invalid arguments and was safely annotated ({err})]"
                    ));
                }
            }
            normalized_count += 1;
        }

        if !notes.is_empty() {
            append_assistant_note(&mut msg.content, &notes.join("\n"));
        }
    }

    normalized_count
}

fn append_assistant_note(content: &mut Value, note: &str) {
    match content {
        Value::String(ref mut existing) => {
            if existing.is_empty() {
                *existing = note.to_string();
            } else {
                existing.push_str("\n\n");
                existing.push_str(note);
            }
        }
        Value::Array(ref mut parts) => {
            parts.push(json!({
                "type": "text",
                "text": note,
            }));
        }
        _ => {
            *content = Value::String(note.to_string());
        }
    }
}
