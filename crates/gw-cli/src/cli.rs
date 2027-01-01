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
    /// Manage `Scavenger Bot` proposals (`list`, `inspect`, `approve`, `reject`) and manual cycles (`run`).
    Bot(BotArgs),
    /// Run `Agentic-Gateway-Bench` (`all`, `triage`, `exp-a`, `exp-b`, `exp-c`) against in-process gateway pipelines.
    Bench(BenchArgs),
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ServeArgs {
    /// Path to `gateway.yaml` configuration file.
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Override `server.bind_addr` from config (e.g. `127.0.0.1:8787`).
    #[arg(long)]
    pub(crate) bind: Option<SocketAddr>,
    /// Print redacted request summaries to stderr.
    #[arg(long, value_enum, default_value = "disabled")]
    pub(crate) trace_printer: TraceMode,
    /// Terminal report language (`en` or `zh`, overrides `GW_LANG`).
    #[arg(long, value_name = "en|zh")]
    pub(crate) lang: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum TraceMode {
    Disabled,
    Text,
    Json,
    Counter,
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

#[derive(Debug, Clone, Args)]
pub(crate) struct BotArgs {
    /// Path to `gateway.yaml` configuration file.
    #[arg(long, global = true)]
    pub(crate) config: Option<PathBuf>,
    /// Optional override for SQLite database path (defaults to `storage.sqlite_path` from config).
    #[arg(long, global = true)]
    pub(crate) db: Option<PathBuf>,
    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    #[command(subcommand)]
    pub(crate) action: BotAction,
}

#[derive(Debug, Clone, Subcommand)]
pub(crate) enum BotAction {
    /// List staged `Scavenger Bot` proposals (`pending`, `approved`, or `rejected`).
    List {
        /// Optional status filter (`pending`, `approved`, `rejected`).
        #[arg(long)]
        status: Option<String>,
    },
    /// Inspect full proposal metadata and diff for `<proposal_id>`.
    Inspect {
        /// Proposal identifier (e.g. `prop_...`).
        proposal_id: String,
    },
    /// Atomically approve a pending proposal and execute its deterministic side-effect.
    Approve {
        /// Proposal identifier (e.g. `prop_...`).
        proposal_id: String,
    },
    /// Reject a pending proposal with an optional audit reason.
    Reject {
        /// Proposal identifier (e.g. `prop_...`).
        proposal_id: String,
        /// Optional rejection rationale persisted in `bot_proposals.decision_reason`.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Execute one `Scavenger Bot` cycle (`all` or a single `BotKind`).
    Run {
        /// Target bot role (`all`, `flywheel_eval`, `sre_finops`, `skill_smith`, `secops_auditor`, `memory_gardener`).
        #[arg(long)]
        bot: Option<String>,
        /// Bypass `ScavengerPolicy` idle quiet-window backoff.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Clone, Args)]
pub(crate) struct BenchArgs {
    /// Benchmark suite to run (`all`, `triage`, `exp-a`, `exp-b`, `exp-c`).
    #[arg(long, default_value = "all")]
    pub(crate) suite: String,
    /// Concurrent SSE stream count for Experiment C (`exp-c`).
    #[arg(long, default_value_t = 64)]
    pub(crate) concurrency: usize,
    /// Per-record L3 `TriageClassifier` timeout budget in milliseconds (`Fail-Open` fallback on breach).
    #[arg(long, default_value_t = 50)]
    pub(crate) triage_timeout_ms: u64,
    /// Optional explicit JSONL triage dataset path (fails closed if missing or malformed).
    #[arg(long)]
    pub(crate) dataset: Option<PathBuf>,
    /// Optional output file path to write the scrubbed JSON benchmark report.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Emit machine-readable JSON output to stdout.
    #[arg(long)]
    pub(crate) json: bool,
}
