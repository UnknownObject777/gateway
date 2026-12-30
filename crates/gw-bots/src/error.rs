use thiserror::Error;

/// Errors returned by `gw-bots` storage, approval confinement, and bot runtime operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BotError {
    #[error("bot sqlite storage error: {0}")]
    Storage(String),

    #[error("bot serialization error: {0}")]
    Serialization(String),

    #[error("invalid bot input: {0}")]
    InvalidInput(String),

    #[error("proposal '{0}' not found")]
    ProposalNotFound(String),

    #[error("proposal '{id}' is not pending (current status: '{status}')")]
    ProposalNotPending { id: String, status: String },

    #[error("skill_patch confinement violation: {0}")]
    ConfinementViolation(String),

    #[error("approval sink failed: {0}")]
    SinkFailed(String),

    #[error("canary probe transport error: {0}")]
    Transport(String),
}
