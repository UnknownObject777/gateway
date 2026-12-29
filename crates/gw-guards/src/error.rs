use thiserror::Error;

/// Errors returned by `gw-guards` storage, inspection, and policy operations.
#[derive(Debug, Error)]
pub enum GuardError {
    #[error("guard I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("guard storage error: {0}")]
    Storage(String),
    #[error("archived log blob not found: {0}")]
    NotFound(String),
    #[error("invalid archived log range [{start_line}..={end_line}]: {reason}")]
    InvalidRange {
        start_line: usize,
        end_line: usize,
        reason: String,
    },
    #[error("invalid folding policy: {0}")]
    InvalidPolicy(String),
}
