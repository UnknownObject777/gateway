use thiserror::Error;

/// Unified error type for `Agentic-Gateway-Bench` (`gw-bench`).
#[derive(Debug, Error)]
pub enum BenchError {
    #[error(
        "invalid benchmark suite `{0}` (expected `all`, `triage`, `exp-a`, `exp-b`, or `exp-c`)"
    )]
    InvalidSuite(String),

    #[error("invalid benchmark configuration: {0}")]
    InvalidConfig(String),

    #[error("dataset I/O error at `{path}`: {message}")]
    DatasetIo { path: String, message: String },

    #[error("dataset parse error at `{path}` line {line}: {message}")]
    DatasetParse {
        path: String,
        line: usize,
        message: String,
    },

    #[error("regex compilation failed: {0}")]
    Regex(String),

    #[error("in-process gateway setup failed: {0}")]
    ProxySetup(String),

    #[error("benchmark HTTP transport error: {0}")]
    Transport(String),

    #[error("JSON serialization error: {0}")]
    Serialization(String),
}
