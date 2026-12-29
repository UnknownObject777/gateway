use thiserror::Error;

/// Error returned when validating a `Card Lease` token.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LeaseError {
    /// No card matched the SHA-256 hash of the supplied lease token.
    #[error("card lease token is invalid")]
    Invalid,
    /// The lease was explicitly revoked or its card already reached `done`.
    #[error("card lease has been revoked")]
    Revoked,
    /// The lease TTL elapsed at or before the validation timestamp.
    #[error("card lease has expired")]
    Expired,
    /// The lease token belongs to a different card than requested.
    #[error("card lease belongs to card '{actual_card_id}', expected '{expected_card_id}'")]
    CardMismatch {
        expected_card_id: String,
        actual_card_id: String,
    },
    /// Storage failure while looking up the lease.
    #[error("card lease storage error: {0}")]
    Storage(String),
}

/// Errors produced by `Thin Kanban` persistence, state transitions, and heterogeneous routing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KanbanError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("card not found: '{0}'")]
    NotFound(String),
    #[error("card '{0}' already exists")]
    DuplicateCard(String),
    #[error("card '{0}' is in terminal state 'done' and cannot be modified")]
    TerminalState(String),
    #[error("illegal kanban transition from '{from}' to '{to}'")]
    IllegalTransition { from: String, to: String },
    #[error("card '{0}' has an unresolved ask blocker and must go through resolve_block")]
    ActiveBlocker(String),
    #[error("card '{0}' is blocked on incomplete dependencies")]
    DependencyBlocked(String),
    #[error("card cannot depend on itself: '{0}'")]
    SelfDependency(String),
    #[error("unknown dependency card id: '{0}'")]
    UnknownDependency(String),
    #[error("dependency cycle detected involving card '{0}'")]
    CycleDetected(String),
    #[error("card '{0}' already holds an active lease")]
    ActiveLeaseExists(String),
    #[error("lease_token is required for this transition")]
    LeaseRequired,
    #[error(transparent)]
    Lease(#[from] LeaseError),
    #[error(
        "heterogeneous_review_unavailable: no healthy candidate differs from origin family '{origin_family}'"
    )]
    HeterogeneousReviewUnavailable { origin_family: String },
    #[error("kanban storage error: {0}")]
    Storage(String),
    #[error("kanban serialization error: {0}")]
    Serialization(String),
}
