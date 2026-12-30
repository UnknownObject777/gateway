use thiserror::Error;

/// Domain, configuration, pricing, middleware, and telemetry errors returned by `gw-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid X-Workflow-Scene header value: {0}")]
    InvalidWorkflowScene(String),
    #[error("invalid X-Project-Classification header value: {0}")]
    InvalidProjectClassification(String),
    #[error("invalid PseudonymRuleKind value: {0}")]
    InvalidPseudonymRuleKind(String),
    #[error("invalid gateway config: {0}")]
    InvalidConfig(String),
    #[error("failed to read config file '{path}': {source}")]
    ConfigIo {
        path: String,
        source: std::io::Error,
    },
    #[error("failed to parse YAML config: {0}")]
    ConfigParse(#[from] serde_yaml::Error),
    #[error("pricing catalog error: {0}")]
    Pricing(String),
    #[error("telemetry storage error: {0}")]
    Telemetry(String),
    #[error("middleware hook error: {0}")]
    Middleware(String),
}
