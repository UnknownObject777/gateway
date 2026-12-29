use serde_json::{json, Value};

use crate::shell::TargetShell;

use super::VirtualToolKind;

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
