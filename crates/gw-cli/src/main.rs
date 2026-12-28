//! Single-binary CLI entry point (`gw`) for Agentic AI Gateway.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "gw", version, about = "Agentic AI Gateway dual-plane CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the Compute Plane and Control Plane server.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

fn validate_config_path(config: Option<&Path>) -> Result<(), String> {
    let Some(path) = config else {
        return Ok(());
    };
    if !path.exists() {
        return Err(format!("config file not found: {}", path.display()));
    }
    tracing::warn!(
        config = %path.display(),
        "config parsing is deferred to M1; starting with default M0 settings"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Serve { bind, config } => {
            if let Err(err) = validate_config_path(config.as_deref()) {
                eprintln!("gw serve error: {err}");
                return ExitCode::FAILURE;
            }
            let redactor = Arc::new(gw_vault::SecretRedactor::new());
            let mcp_plane = gw_mcp::ControlPlane::new(&bind, Arc::clone(&redactor));
            if let Ok(health) = mcp_plane.gateway_health() {
                tracing::info!(mcp_health = %health, "control plane initialized");
            }
            if let Err(err) = gw_proxy::serve(&bind, Arc::clone(&redactor)).await {
                eprintln!("gw serve error: {err}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_serve_subcommand_with_default_bind() {
        let parsed = Cli::try_parse_from(["gw", "serve"]).expect("parse serve");
        match parsed.command {
            Command::Serve { bind, config } => {
                assert_eq!(bind, "127.0.0.1:8787");
                assert!(config.is_none());
            }
        }
    }

    #[test]
    fn validate_config_path_rejects_missing_file_and_accepts_existing_or_none() {
        assert!(validate_config_path(None).is_ok());

        let missing = PathBuf::from("nonexistent-gateway-config-test.yaml");
        assert!(validate_config_path(Some(&missing)).is_err());

        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(validate_config_path(Some(&manifest)).is_ok());
    }
}
