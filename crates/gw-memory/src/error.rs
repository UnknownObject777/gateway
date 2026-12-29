use thiserror::Error;

/// Unified error type across `gw-memory` storage backends, embedders, and distillation workers.
#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("invalid memory input: {0}")]
    Validation(String),

    #[error("embedding provider failure: {0}")]
    Embedding(String),

    #[error("sqlite storage failure: {0}")]
    Sqlite(String),

    #[error("postgres storage failure: {0}")]
    Postgres(String),

    #[error("redis cache failure: {0}")]
    Redis(String),

    #[error("serialization failure: {0}")]
    Serialization(String),

    #[error("background task execution failure: {0}")]
    BackgroundTask(String),
}
