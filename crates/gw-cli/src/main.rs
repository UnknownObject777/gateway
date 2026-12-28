//! Single-binary CLI entry point (`gw`) for Agentic AI Gateway.

use std::path::PathBuf;
use std::process::ExitCode;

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
        Command::Serve { bind, config: _ } => {
            let redactor = std::sync::Arc::new(gw_vault::SecretRedactor::new());
            let mcp_plane = gw_mcp::ControlPlane::new(&bind, redactor);
            if let Ok(health) = mcp_plane.gateway_health() {
                tracing::info!(mcp_health = %health, "control plane initialized");
            }
            if let Err(err) = gw_proxy::serve(&bind).await {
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
}
