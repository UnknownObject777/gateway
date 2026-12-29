use thiserror::Error;

/// Unified error type for `gw-cli` subcommands.
#[derive(Debug, Error)]
pub(crate) enum CliError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Core(#[from] gw_core::CoreError),

    #[error(transparent)]
    Vault(#[from] gw_vault::VaultError),

    #[error(transparent)]
    Proxy(#[from] gw_proxy::ProxyError),

    #[error(transparent)]
    Mcp(#[from] gw_mcp::McpError),

    #[error(transparent)]
    Workflow(#[from] gw_workflow::KanbanError),

    #[error(transparent)]
    Guards(#[from] gw_guards::GuardError),

    #[error(transparent)]
    Memory(#[from] gw_memory::MemoryError),

    #[error(transparent)]
    Bots(#[from] gw_bots::BotError),

    #[error(transparent)]
    Enterprise(#[from] gw_enterprise::EnterpriseError),

    #[error(transparent)]
    Bench(#[from] gw_bench::BenchError),

    #[error("benchmark acceptance gate failed: {0}")]
    BenchGateFailed(String),

    #[error("YAML parse/serialize error: {0}")]
    Yaml(#[from] serde_yaml::Error),

    #[error("JSON parse/serialize error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TOML parse error: {0}")]
    Toml(#[from] toml_edit::TomlError),

    #[error("HTTP client error: {0}")]
    HttpClient(#[from] reqwest::Error),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("attach error: {0}")]
    Attach(String),

    #[error("missing secret: {0}")]
    MissingSecret(String),
}
