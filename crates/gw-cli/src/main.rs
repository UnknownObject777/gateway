//! Single-binary CLI entry point (`gw`) for Agentic AI Gateway.

mod attach;
mod bench;
mod bot;
mod cli;
mod error;
mod m3_bot_adapters;
mod m3_wiring;
mod report;
mod secret;
mod serve;
mod trace_printer;
mod vault_bootstrap;

use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use gw_vault::{CredentialBroker, SecretRedactor};

use crate::attach::AttachEnvironment;
use crate::cli::{Cli, Command};
use crate::error::CliError;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    if let Err(err) = dispatch(cli).await {
        eprintln!("gw error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn dispatch(cli: Cli) -> Result<(), CliError> {
    match cli.command {
        Command::Serve(args) => serve::run_serve(&args).await,
        Command::McpStdio(args) => {
            let client = reqwest::Client::new();
            gw_mcp::run_mcp_stdio(&args.url, tokio::io::stdin(), tokio::io::stdout(), &client)
                .await?;
            Ok(())
        }
        Command::Secret(args) => {
            let config = serve::load_gateway_config(args.config.as_deref())?;
            let redactor = Arc::new(SecretRedactor::new());
            let broker = CredentialBroker::with_keyring(
                redactor,
                vault_bootstrap::broker_options_from_config(&config),
            );
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut stdin_lock = stdin.lock();
            let mut stdout_lock = stdout.lock();
            secret::run_secret(&args.action, &broker, &mut stdin_lock, &mut stdout_lock)
        }
        Command::Attach(args) => {
            let env = AttachEnvironment::from_process(args.db.clone())?;
            let stdout = std::io::stdout();
            let mut stdout_lock = stdout.lock();
            attach::run_attach(&args, &env, &mut stdout_lock)
        }
        Command::Report(args) => {
            let stdout = std::io::stdout();
            let mut stdout_lock = stdout.lock();
            report::run_report(&args, &mut stdout_lock)
        }
        Command::Bot(args) => {
            let mut buf = Vec::new();
            bot::run_bot(&args, &mut buf).await?;
            std::io::Write::write_all(&mut std::io::stdout().lock(), &buf)?;
            Ok(())
        }
        Command::Bench(args) => {
            let cfg = serve::load_gateway_config(None).unwrap_or_default();
            let (redactor, _broker) = vault_bootstrap::bootstrap_cli_vault(&cfg, None);
            let mut buf = Vec::new();
            let res = bench::run_bench_command(&args, &redactor, &mut buf).await;
            if !buf.is_empty() {
                std::io::Write::write_all(&mut std::io::stdout().lock(), &buf)?;
            }
            res
        }
    }
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
