use gw_core::ChatMessageIr;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::ToolLoweringError;
use crate::shell::{
    escape_single_quoted, normalize_loopback_base_url, validate_blob_id, validate_filter,
    validate_glob, validate_package, validate_pattern, validate_relative_path, TargetShell,
};

use super::{LoweredToolCall, VirtualToolKind, MAX_VIRTUAL_TOOL_ARGS_BYTES};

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
