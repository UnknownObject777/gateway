use thiserror::Error;

/// Errors returned by `Credential Broker` operations.
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("invalid vault URI: {0}")]
    InvalidUri(String),
    #[error("missing secret: {0}")]
    MissingSecret(String),
    #[error("vault backend unavailable for '{key_name}': {reason}")]
    Unavailable { key_name: String, reason: String },
    #[error("vault backend error: {0}")]
    Backend(String),
}
