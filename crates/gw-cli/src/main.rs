//! Single-binary CLI entry point (`gw`) for Agentic AI Gateway.

mod attach;
mod bot;
mod cli;
mod error;
mod m3_bot_adapters;
mod m3_wiring;
mod report;
mod secret;
mod serve;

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
                serve::broker_options_from_config(&config),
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
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::PathBuf;

    use crate::cli::{BotAction, SecretAction};

    use super::*;

    #[test]
    fn cli_parses_all_m1_subcommands() {
        let serve = Cli::try_parse_from(["gw", "serve"]).expect("parse serve");
        assert!(matches!(
            serve.command,
            Command::Serve(ref a) if a.bind.is_none() && a.config.is_none()
        ));

        let serve_bind = Cli::try_parse_from([
            "gw",
            "serve",
            "--bind",
            "127.0.0.1:9999",
            "--config",
            "configs/gateway.example.yaml",
        ])
        .expect("parse serve with flags");
        match serve_bind.command {
            Command::Serve(a) => {
                assert_eq!(
                    a.bind,
                    Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9999))
                );
                assert_eq!(
                    a.config,
                    Some(PathBuf::from("configs/gateway.example.yaml"))
                );
            }
            _ => panic!("expected Serve"),
        }

        let mcp = Cli::try_parse_from(["gw", "mcp-stdio"]).expect("parse mcp-stdio");
        assert!(matches!(
            mcp.command,
            Command::McpStdio(ref a) if a.url == "http://127.0.0.1:8787/mcp"
        ));

        let attach =
            Cli::try_parse_from(["gw", "attach", "--detect", "--dry-run"]).expect("parse attach");
        assert!(matches!(
            attach.command,
            Command::Attach(ref a) if a.detect && a.dry_run && !a.apply
        ));

        let report = Cli::try_parse_from(["gw", "report", "--json"]).expect("parse report");
        assert!(matches!(report.command, Command::Report(ref a) if a.json));

        let secret_default =
            Cli::try_parse_from(["gw", "secret", "check", "nvidia_nim"]).expect("parse secret");
        assert!(matches!(
            secret_default.command,
            Command::Secret(ref a)
                if a.config.is_none()
                    && matches!(a.action, SecretAction::Check { ref name } if name == "nvidia_nim")
        ));

        let secret_pre = Cli::try_parse_from([
            "gw",
            "secret",
            "--config",
            "configs/gateway.example.yaml",
            "check",
            "nvidia_nim",
        ])
        .expect("parse secret --config before subcommand");
        assert!(matches!(
            secret_pre.command,
            Command::Secret(ref a)
                if a.config == Some(PathBuf::from("configs/gateway.example.yaml"))
                    && matches!(a.action, SecretAction::Check { ref name } if name == "nvidia_nim")
        ));

        let secret_post = Cli::try_parse_from([
            "gw",
            "secret",
            "check",
            "nvidia_nim",
            "--config",
            "configs/gateway.example.yaml",
        ])
        .expect("parse secret --config after subcommand");
        assert!(matches!(
            secret_post.command,
            Command::Secret(ref a)
                if a.config == Some(PathBuf::from("configs/gateway.example.yaml"))
                    && matches!(a.action, SecretAction::Check { ref name } if name == "nvidia_nim")
        ));
    }

    #[test]
    fn cli_parses_all_m3_bot_subcommands() {
        let list = Cli::try_parse_from([
            "gw",
            "bot",
            "list",
            "--status",
            "pending",
            "--db",
            "data/test.db",
            "--json",
        ])
        .expect("parse gw bot list");
        assert!(matches!(
            list.command,
            Command::Bot(ref a)
                if a.json
                    && a.db == Some(PathBuf::from("data/test.db"))
                    && matches!(a.action, BotAction::List { status: Some(ref s) } if s == "pending")
        ));

        let inspect =
            Cli::try_parse_from(["gw", "bot", "inspect", "prop_123"]).expect("parse inspect");
        assert!(matches!(
            inspect.command,
            Command::Bot(ref a)
                if matches!(a.action, BotAction::Inspect { ref proposal_id } if proposal_id == "prop_123")
        ));

        let approve = Cli::try_parse_from(["gw", "bot", "approve", "prop_123", "--json"])
            .expect("parse approve");
        assert!(matches!(
            approve.command,
            Command::Bot(ref a)
                if a.json
                    && matches!(a.action, BotAction::Approve { ref proposal_id } if proposal_id == "prop_123")
        ));

        let reject = Cli::try_parse_from([
            "gw",
            "bot",
            "reject",
            "prop_123",
            "--reason",
            "out of scope",
        ])
        .expect("parse reject");
        assert!(matches!(
            reject.command,
            Command::Bot(ref a)
                if matches!(
                    a.action,
                    BotAction::Reject { ref proposal_id, reason: Some(ref r) }
                    if proposal_id == "prop_123" && r == "out of scope"
                )
        ));

        let run = Cli::try_parse_from([
            "gw",
            "bot",
            "run",
            "--bot",
            "memory_gardener",
            "--force",
            "--config",
            "configs/gateway.example.yaml",
        ])
        .expect("parse run");
        assert!(matches!(
            run.command,
            Command::Bot(ref a)
                if a.config == Some(PathBuf::from("configs/gateway.example.yaml"))
                    && matches!(
                        a.action,
                        BotAction::Run { bot: Some(ref b), force: true } if b == "memory_gardener"
                    )
        ));
    }
}
