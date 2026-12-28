use gw_vault::SecretRedactor;
use thiserror::Error;

/// Errors returned by the `Control Plane` MCP server, tools, and `stdio` bridge.
#[derive(Debug, Error)]
pub enum McpError {
    #[error("mcp serialization error: {0}")]
    Serialization(String),
    #[error("invalid mcp input: {0}")]
    InvalidInput(String),
    #[error("skill not found: {0}")]
    NotFound(String),
    #[error("skill path traversal rejected: {0}")]
    PathTraversal(String),
    #[error("mcp io error: {0}")]
    Io(String),
    #[error("mcp transport error: {0}")]
    Transport(String),
}

impl McpError {
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Serialization(_) => "serialization_error",
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::PathTraversal(_) => "path_traversal",
            Self::Io(_) => "io_error",
            Self::Transport(_) => "transport_error",
        }
    }

    #[must_use]
    pub fn scrubbed(&self, redactor: &SecretRedactor) -> Self {
        self.map_message(|msg| redactor.redact(msg))
    }

    pub(crate) fn map_message(&self, f: impl FnOnce(&str) -> String) -> Self {
        match self {
            Self::Serialization(msg) => Self::Serialization(f(msg)),
            Self::InvalidInput(msg) => Self::InvalidInput(f(msg)),
            Self::NotFound(msg) => Self::NotFound(f(msg)),
            Self::PathTraversal(msg) => Self::PathTraversal(f(msg)),
            Self::Io(msg) => Self::Io(f(msg)),
            Self::Transport(msg) => Self::Transport(f(msg)),
        }
    }
}
