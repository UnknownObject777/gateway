use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CompilerError, ToolLoweringError};

/// Target native shell tool registered by the connected `Thin Harness`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetShell {
    Bash,
    Pwsh,
}

impl TargetShell {
    /// Returns the canonical tool name expected by `Thin Harness` (`"bash"` or `"pwsh"`).
    #[must_use]
    pub const fn as_tool_name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Pwsh => "pwsh",
        }
    }

    /// Returns the canonical `X-Target-Shell` header value (`"bash"` or `"pwsh"`).
    #[must_use]
    pub const fn as_header_value(self) -> &'static str {
        self.as_tool_name()
    }

    /// Parses an explicit `X-Target-Shell` header value (`"bash"` or `"pwsh"`).
    pub fn parse_header(raw: &str) -> Result<Self, CompilerError> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("bash") {
            Ok(Self::Bash)
        } else if trimmed.eq_ignore_ascii_case("pwsh") {
            Ok(Self::Pwsh)
        } else {
            Err(CompilerError::InvalidTargetShell(trimmed.to_string()))
        }
    }

    /// Detects the target shell from inbound `tools`, falling back to `X-Target-Shell` and then `Bash`.
    ///
    /// Precedence:
    /// 1. `"pwsh"` present and `"bash"` absent -> `TargetShell::Pwsh`
    /// 2. `"bash"` present -> `TargetShell::Bash`
    /// 3. `header_hint` (`"pwsh"` / `"bash"`) -> parsed shell
    /// 4. Default -> `TargetShell::Bash`
    #[must_use]
    pub fn detect(tools: Option<&[Value]>, header_hint: Option<&str>) -> Self {
        let mut has_pwsh = false;
        let mut has_bash = false;

        if let Some(tool_list) = tools {
            for tool in tool_list {
                if let Some(name) = extract_tool_name(tool) {
                    if name == "pwsh" {
                        has_pwsh = true;
                    } else if name == "bash" {
                        has_bash = true;
                    }
                }
            }
        }

        if has_pwsh && !has_bash {
            return Self::Pwsh;
        }
        if has_bash {
            return Self::Bash;
        }

        if let Some(hint) = header_hint {
            if let Ok(parsed) = Self::parse_header(hint) {
                return parsed;
            }
        }

        Self::Bash
    }
}

pub(crate) fn extract_tool_name(tool: &Value) -> Option<&str> {
    tool.get("function")
        .and_then(|func| func.get("name"))
        .and_then(Value::as_str)
        .or_else(|| tool.get("name").and_then(Value::as_str))
}

/// Rejects NUL, CR, LF, Unicode line/paragraph separators, and Unicode smart/curly quotes
/// before any shell escaping runs.
pub(crate) fn reject_unsafe_chars(
    field: &'static str,
    value: &str,
) -> Result<(), ToolLoweringError> {
    for ch in value.chars() {
        if matches!(
            ch,
            '\0' | '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}' | '\u{2018}'
                ..='\u{201F}' | '\u{2039}' | '\u{203A}'
        ) {
            return Err(ToolLoweringError::UnsafeCharacters(field));
        }
    }
    Ok(())
}

/// Escapes a validated literal as a single-quoted argument for the target shell.
#[must_use]
pub(crate) fn escape_single_quoted(shell: TargetShell, raw: &str) -> String {
    match shell {
        TargetShell::Bash => format!("'{}'", raw.replace('\'', "'\\''")),
        TargetShell::Pwsh => format!("'{}'", raw.replace('\'', "''")),
    }
}

pub(crate) fn validate_relative_path(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("path", raw)?;
    if raw.is_empty() || raw.len() > 256 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "path",
            reason: "path must be between 1 and 256 characters".to_string(),
        });
    }
    if raw.starts_with('-') || raw.starts_with('/') || raw.starts_with('\\') {
        return Err(ToolLoweringError::InvalidArgument {
            field: "path",
            reason: "path must be relative and must not start with '-', '/', or '\\'".to_string(),
        });
    }
    if raw.split('/').any(|segment| segment == "..") {
        return Err(ToolLoweringError::InvalidArgument {
            field: "path",
            reason: "path must not contain '..' traversal segments".to_string(),
        });
    }
    let mut chars = raw.chars();
    let first = chars
        .next()
        .ok_or_else(|| ToolLoweringError::InvalidArgument {
            field: "path",
            reason: "path must not be empty".to_string(),
        })?;
    if !is_path_head(first) || !chars.all(is_path_tail) {
        return Err(ToolLoweringError::InvalidArgument {
            field: "path",
            reason: "path contains disallowed characters".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn validate_glob(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("glob", raw)?;
    if raw.is_empty() || raw.len() > 128 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "glob",
            reason: "glob must be between 1 and 128 characters".to_string(),
        });
    }
    if raw.starts_with('-') {
        return Err(ToolLoweringError::InvalidArgument {
            field: "glob",
            reason: "glob must not start with '-'".to_string(),
        });
    }
    if raw.contains("..") {
        return Err(ToolLoweringError::InvalidArgument {
            field: "glob",
            reason: "glob must not contain '..'".to_string(),
        });
    }
    let mut chars = raw.chars();
    let first = chars
        .next()
        .ok_or_else(|| ToolLoweringError::InvalidArgument {
            field: "glob",
            reason: "glob must not be empty".to_string(),
        })?;
    if !is_glob_head(first) || !chars.all(is_glob_tail) {
        return Err(ToolLoweringError::InvalidArgument {
            field: "glob",
            reason: "glob contains disallowed characters".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn validate_filter(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("filter", raw)?;
    if raw.is_empty() || raw.len() > 128 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "filter",
            reason: "filter must be between 1 and 128 characters".to_string(),
        });
    }
    if raw.starts_with('-') {
        return Err(ToolLoweringError::InvalidArgument {
            field: "filter",
            reason: "filter must not start with '-'".to_string(),
        });
    }
    let mut chars = raw.chars();
    let first = chars
        .next()
        .ok_or_else(|| ToolLoweringError::InvalidArgument {
            field: "filter",
            reason: "filter must not be empty".to_string(),
        })?;
    if !is_filter_head(first) || !chars.all(is_filter_tail) {
        return Err(ToolLoweringError::InvalidArgument {
            field: "filter",
            reason: "filter contains disallowed characters".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn validate_package(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("package", raw)?;
    if raw.is_empty() || raw.len() > 64 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "package",
            reason: "package must be between 1 and 64 characters".to_string(),
        });
    }
    if raw.starts_with('-') {
        return Err(ToolLoweringError::InvalidArgument {
            field: "package",
            reason: "package must not start with '-'".to_string(),
        });
    }
    let mut chars = raw.chars();
    let first = chars
        .next()
        .ok_or_else(|| ToolLoweringError::InvalidArgument {
            field: "package",
            reason: "package must not be empty".to_string(),
        })?;
    if !is_package_head(first) || !chars.all(is_package_tail) {
        return Err(ToolLoweringError::InvalidArgument {
            field: "package",
            reason: "package contains disallowed characters".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn validate_pattern(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("pattern", raw)?;
    let char_len = raw.chars().count();
    if char_len == 0 || char_len > 256 {
        return Err(ToolLoweringError::InvalidArgument {
            field: "pattern",
            reason: "pattern must be between 1 and 256 characters".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn validate_blob_id(raw: &str) -> Result<&str, ToolLoweringError> {
    reject_unsafe_chars("blob_id", raw)?;
    let Some(suffix) = raw.strip_prefix("blob_") else {
        return Err(ToolLoweringError::InvalidArgument {
            field: "blob_id",
            reason: "blob_id must match ^blob_[A-Za-z0-9_-]{8,64}$".to_string(),
        });
    };
    if !(8..=64).contains(&suffix.len())
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ToolLoweringError::InvalidArgument {
            field: "blob_id",
            reason: "blob_id must match ^blob_[A-Za-z0-9_-]{8,64}$".to_string(),
        });
    }
    Ok(raw)
}

pub(crate) fn normalize_loopback_base_url(bind_addr: &str) -> Result<String, ToolLoweringError> {
    reject_unsafe_chars("bind_addr", bind_addr)?;
    let trimmed = bind_addr.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok("http://127.0.0.1:8787".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(ToolLoweringError::InvalidArgument {
            field: "bind_addr",
            reason: "bind_addr must not contain whitespace".to_string(),
        });
    }
    if let Some(port_rest) = trimmed.strip_prefix("0.0.0.0:") {
        return Ok(format!("http://127.0.0.1:{port_rest}"));
    }
    if let Some(port_rest) = trimmed.strip_prefix("[::]:") {
        return Ok(format!("http://[::1]:{port_rest}"));
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("http://{trimmed}"))
    }
}

const fn is_path_head(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '/' | '@' | '+')
}

const fn is_path_tail(ch: char) -> bool {
    is_path_head(ch) || ch == '-'
}

const fn is_glob_head(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '*' | '?' | '/' | '{' | '}')
}

const fn is_glob_tail(ch: char) -> bool {
    is_glob_head(ch) || ch == '-'
}

const fn is_filter_head(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':' | '/')
}

const fn is_filter_tail(ch: char) -> bool {
    is_filter_head(ch) || ch == '-'
}

const fn is_package_head(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.')
}

const fn is_package_tail(ch: char) -> bool {
    is_package_head(ch) || ch == '-'
}
