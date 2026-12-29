use thiserror::Error;

/// Errors raised by `Capability-Adaptive Compiler` request compilation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CompilerError {
    #[error("invalid X-Target-Shell header value: {0}")]
    InvalidTargetShell(String),
}

/// Errors raised during fail-closed `Tool Lowering` validation, buffering, or escaping.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ToolLoweringError {
    #[error("unknown virtual tool: {0}")]
    UnknownVirtualTool(String),
    #[error("virtual tool arguments exceeded {max_bytes} byte cap (got {actual_bytes} bytes)")]
    ArgumentsTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    #[error("malformed virtual tool arguments JSON: {0}")]
    InvalidJson(String),
    #[error("missing or invalid argument '{field}': {reason}")]
    InvalidArgument { field: &'static str, reason: String },
    #[error("rejected unsafe characters in '{0}'")]
    UnsafeCharacters(&'static str),
    #[error("unsupported run_scoped_test runner: {0}")]
    UnsupportedRunner(String),
    #[error("unsupported git_status_or_diff mode: {0}")]
    UnsupportedGitMode(String),
}
