use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "gw", version, about = "Agentic AI Gateway dual-plane CLI")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Start the unified Compute Plane (/v1/*, /healthz, /console) and Control Plane (/mcp) server.
    Serve(ServeArgs),
    /// Bridge newline-delimited JSON-RPC over stdin/stdout to a Streamable HTTP /mcp endpoint.
    McpStdio(McpStdioArgs),
    /// Manage `vault://` secrets in the OS keyring (`Credential Broker`).
    Secret(SecretArgs),
    /// Detect and idempotently wire Thin Harness (`dsh`) and official AI CLI configs.
    Attach(AttachArgs),
    /// Print terminal or JSON telemetry cost-savings and track health report from SQLite.
    Report(ReportArgs),
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ServeArgs {
    /// Path to `gateway.yaml` configuration file.
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Override `server.bind_addr` from config (e.g. `127.0.0.1:8787`).
    #[arg(long)]
    pub(crate) bind: Option<SocketAddr>,
    /// Terminal report language (`en` or `zh`, overrides `GW_LANG`).
    #[arg(long, value_name = "en|zh")]
    pub(crate) lang: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct McpStdioArgs {
    /// Target Streamable HTTP `/mcp` URL.
    #[arg(long, default_value = "http://127.0.0.1:8787/mcp")]
    pub(crate) url: String,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct SecretArgs {
    /// Path to `gateway.yaml` configuration file (for `vault.allow_env_fallback` and `vault.env_mappings`).
    #[arg(long, global = true)]
    pub(crate) config: Option<PathBuf>,
    #[command(subcommand)]
    pub(crate) action: SecretAction,
}

#[derive(Debug, Clone, Subcommand)]
pub(crate) enum SecretAction {
    /// Store a secret in the OS keyring (`vault://<name>`).
    Set {
        /// Secret key name or `vault://<name>` URI.
        name: String,
        /// Secret plaintext value (prefer `--stdin` in shells to avoid history leakage).
        #[arg(long)]
        value: Option<String>,
        /// Read the secret value from standard input.
        #[arg(long)]
        stdin: bool,
    },
    /// Check secret resolution source (`keyring`, `env`, `.env`, or `missing`) without printing its value.
    Check {
        /// Secret key name or `vault://<name>` URI.
        name: String,
    },
    /// Delete a secret from the OS keyring (`vault://<name>`).
    Delete {
        /// Secret key name or `vault://<name>` URI.
        name: String,
    },
}

#[derive(Debug, Clone, Args)]
pub(crate) struct AttachArgs {
    /// Detect installed harness/CLI targets (`dsh`, Claude Code, Codex CLI, Gemini CLI).
    #[arg(long)]
    pub(crate) detect: bool,
    /// Preview planned changes without modifying disk.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Apply non-clobbering atomic config updates to detected targets.
    #[arg(long)]
    pub(crate) apply: bool,
    /// Override `$DSH_HOME` / `~/.dsh` directory.
    #[arg(long)]
    pub(crate) dsh_home: Option<PathBuf>,
    /// Gateway base URL (without `/v1` or `/mcp` suffix).
    #[arg(long, default_value = "http://127.0.0.1:8787")]
    pub(crate) gateway_url: String,
    /// Override path to `companion/dsh-plugin-gateway-bridge/dist/index.js`.
    #[arg(long)]
    pub(crate) plugin_path: Option<PathBuf>,
    /// Optional SQLite telemetry DB path for displaying current snapshot in attachment summary.
    #[arg(long)]
    pub(crate) db: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ReportArgs {
    /// Path to gateway SQLite telemetry database.
    #[arg(long, default_value = "./data/gateway.db")]
    pub(crate) db: PathBuf,
    /// Emit machine-readable JSON matching `TelemetrySnapshot`.
    #[arg(long)]
    pub(crate) json: bool,
    /// Terminal report language (`en` or `zh`, overrides `GW_LANG`).
    #[arg(long, value_name = "en|zh")]
    pub(crate) lang: Option<String>,
}
