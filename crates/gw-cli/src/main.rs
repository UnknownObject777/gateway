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
            let redactor = bench::build_cli_bench_redactor();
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

    #[tokio::test]
    async fn cli_parses_and_executes_gw_bench_all_json_and_enforces_hard_thresholds() {
        use gw_bench::synthetic_golden_dataset;
        use tempfile::TempDir;

        let parsed = Cli::try_parse_from([
            "gw",
            "bench",
            "--suite",
            "all",
            "--concurrency",
            "16",
            "--triage-timeout-ms",
            "50",
            "--json",
        ])
        .expect("parse gw bench");
        assert!(matches!(
            parsed.command,
            Command::Bench(ref a)
                if a.suite == "all" && a.concurrency == 16 && a.triage_timeout_ms == 50 && a.json
        ));

        let temp = TempDir::new().expect("tempdir");
        let dataset_path = temp.path().join("golden.jsonl");
        let report_path = temp.path().join("out").join("bench-report.json");

        let lines: Vec<String> = synthetic_golden_dataset()
            .iter()
            .map(|(obs, gt)| {
                serde_json::json!({
                    "id": obs.id,
                    "text_excerpt": obs.text_excerpt,
                    "title": obs.title,
                    "workspace": obs.workspace,
                    "raw_char_len": obs.raw_char_len,
                    "secret_hits": obs.secret_hits,
                    "signal_type": gt.signal_type,
                    "classification": gt.classification,
                    "workflow_scene": gt.workflow_scene,
                    "harness_lock": gt.harness_lock,
                    "recommended_tier": gt.recommended_tier,
                    "guard_signals": gt.guard_signals,
                })
                .to_string()
            })
            .collect();
        std::fs::write(&dataset_path, lines.join("\n")).expect("write golden jsonl");

        let args = crate::cli::BenchArgs {
            suite: "all".to_string(),
            concurrency: 16,
            triage_timeout_ms: 50,
            dataset: Some(dataset_path.clone()),
            output: Some(report_path.clone()),
            json: true,
        };
        let redactor = Arc::new(SecretRedactor::new());
        let mut stdout_buf = Vec::new();
        bench::run_bench_command(&args, &redactor, &mut stdout_buf)
            .await
            .expect("gw bench --suite all --json should pass");

        let json_out: serde_json::Value =
            serde_json::from_slice(&stdout_buf).expect("valid stdout JSON");
        assert_eq!(json_out["passed"], serde_json::json!(true));
        assert!(json_out["triage_replay"].is_object());
        assert!(json_out["experiment_a"].is_object());
        assert!(json_out["experiment_b"].is_object());
        assert!(json_out["experiment_c"].is_object());
        assert!(report_path.is_file());

        // Breaching L3 agreement via 0ms timeout Fail-Open must return non-zero BenchGateFailed!
        let fail_args = crate::cli::BenchArgs {
            suite: "triage".to_string(),
            concurrency: 16,
            triage_timeout_ms: 0,
            dataset: Some(dataset_path),
            output: None,
            json: false,
        };
        let mut fail_buf = Vec::new();
        let err = bench::run_bench_command(&fail_args, &redactor, &mut fail_buf)
            .await
            .expect_err("must fail closed with non-zero exit when L3 < 90%");
        assert!(matches!(err, CliError::BenchGateFailed(_)));
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn cli_pre_registers_m3_vault_refs_and_env_mappings_across_report_bench_and_bot() {
        use gw_bots::{BotKind, CreateProposalInput, ProposalCategory, ProposalStore};
        use gw_core::{
            ActiveTier, GatewayConfig, ProjectClassification, RouteTrustLevel, TelemetryEvent,
            TelemetrySink, TrackHealthRegistry, WorkflowScene,
        };
        use tempfile::TempDir;

        struct MultiEnvGuard(Vec<&'static str>);
        impl Drop for MultiEnvGuard {
            fn drop(&mut self) {
                for k in &self.0 {
                    std::env::remove_var(k);
                }
            }
        }

        let env_pairs: Vec<(&'static str, &'static str)> = vec![
            ("GW_TEST_M3_PG_DSN_88", "dummy-m3-pg-dsn-secret-8801"),
            ("GW_TEST_M3_MEM_REDIS_88", "dummy-m3-mem-redis-secret-8802"),
            ("GW_TEST_M3_EMBED_KEY_88", "dummy-m3-embed-api-secret-8803"),
            ("GW_TEST_M3_OIDC_HMAC_88", "dummy-m3-oidc-hmac-secret-8804"),
            (
                "GW_TEST_M3_CASBIN_REDIS_88",
                "dummy-m3-casbin-redis-secret-8805",
            ),
            (
                "GW_TEST_CUSTOM_MAPPED_VAR_88",
                "dummy-m3-env-mapped-secret-8806",
            ),
        ];
        let _guard = MultiEnvGuard(env_pairs.iter().map(|(k, _)| *k).collect());
        for (k, v) in &env_pairs {
            std::env::set_var(k, v);
        }

        let temp = TempDir::new().expect("tempdir");
        let db_path = temp.path().join("cli_m3_vault.db");
        let cfg_path = temp.path().join("gateway.yaml");

        let mut cfg = GatewayConfig::default();
        cfg.storage.sqlite_path = db_path.clone();
        cfg.vault.allow_env_fallback = true;
        cfg.vault.env_mappings.insert(
            "gw_test_mapped_extra_88".to_string(),
            "GW_TEST_CUSTOM_MAPPED_VAR_88".to_string(),
        );
        cfg.memory.postgres_dsn_ref = Some("vault://gw_test_m3_pg_dsn_88".to_string());
        cfg.memory.redis_url_ref = Some("vault://gw_test_m3_mem_redis_88".to_string());
        cfg.memory.embedding_api_key_ref = Some("vault://gw_test_m3_embed_key_88".to_string());
        cfg.enterprise.oidc.hmac_secret_ref = Some("vault://gw_test_m3_oidc_hmac_88".to_string());
        cfg.enterprise.casbin.redis_url_ref =
            Some("vault://gw_test_m3_casbin_redis_88".to_string());

        let yaml = serde_yaml::to_string(&cfg).expect("serialize config");
        std::fs::write(&cfg_path, yaml).expect("write config");

        let all_secrets_concat: String = env_pairs
            .iter()
            .map(|(_, v)| *v)
            .collect::<Vec<_>>()
            .join("_");

        // 1. Verify `gw report --json` redacts all M3 vault:// refs and env_mappings
        let registry = Arc::new(TrackHealthRegistry::new([all_secrets_concat.clone()]));
        let sink = TelemetrySink::open(&db_path, registry).expect("open telemetry");
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: 1_700_000_000_000,
            workflow_run_id: None,
            workflow_scene: WorkflowScene::Refactor,
            project_classification: ProjectClassification::InternalL2,
            track_id: all_secrets_concat.clone(),
            route_trust_level: RouteTrustLevel::Verified3rd,
            active_tier: ActiveTier::FlagshipMinimal,
            model: "deepseek-ai/deepseek-v3.2".to_string(),
            status_code: 200,
            prompt_tokens: 10,
            completion_tokens: 5,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0001,
            estimated_savings_usd: 0.0,
            redactions_count: 0,
            latency_ms: 5,
            error_code: None,
        });
        sink.flush().await.expect("flush");
        drop(sink);

        let mut report_buf = Vec::new();
        report::run_report_with_config(
            &crate::cli::ReportArgs {
                db: db_path.clone(),
                json: true,
                lang: Some("en".to_string()),
            },
            &cfg,
            &mut report_buf,
        )
        .expect("run report");
        let report_out = String::from_utf8(report_buf).expect("utf8");
        for (_, secret) in &env_pairs {
            assert!(
                !report_out.contains(secret),
                "gw report leaked M3/mapped secret '{secret}': {report_out}"
            );
        }

        // 2. Verify `gw bench` redactor scrubs all M3 vault:// refs and env_mappings
        let bench_redactor = bench::build_cli_bench_redactor_for_config(&cfg);
        let missing_dataset = temp
            .path()
            .join(format!("missing_{all_secrets_concat}.jsonl"));
        let bench_args = crate::cli::BenchArgs {
            suite: "triage".to_string(),
            concurrency: 4,
            triage_timeout_ms: 50,
            dataset: Some(missing_dataset),
            output: None,
            json: true,
        };
        let mut bench_buf = Vec::new();
        let bench_err = bench::run_bench_command(&bench_args, &bench_redactor, &mut bench_buf)
            .await
            .expect_err("missing dataset fails closed")
            .to_string();
        for (_, secret) in &env_pairs {
            assert!(
                !bench_err.contains(secret),
                "gw bench error leaked M3/mapped secret '{secret}': {bench_err}"
            );
        }

        // 3. Verify `gw bot list --json` scrubs all M3 vault:// refs and env_mappings
        let unseeded_store =
            ProposalStore::open(&db_path, Arc::new(SecretRedactor::new())).expect("open store");
        unseeded_store
            .create_proposal(
                CreateProposalInput {
                    id: Some("prop_m3_vault_test".to_string()),
                    bot_kind: BotKind::SecOpsAuditor,
                    category: ProposalCategory::PseudonymRule,
                    title: "M3 Vault Scrub Test".to_string(),
                    summary: format!("summary with {all_secrets_concat}"),
                    classification: ProjectClassification::InternalL2,
                    target_path: None,
                    proposed_content: None,
                    diff: "--- a\n+++ b".to_string(),
                },
                1000,
            )
            .expect("seed proposal");
        drop(unseeded_store);

        let mut bot_buf = Vec::new();
        bot::run_bot(
            &crate::cli::BotArgs {
                config: Some(cfg_path),
                db: Some(db_path),
                json: true,
                action: BotAction::List { status: None },
            },
            &mut bot_buf,
        )
        .await
        .expect("gw bot list");
        let bot_out = String::from_utf8(bot_buf).expect("utf8");
        for (_, secret) in &env_pairs {
            assert!(
                !bot_out.contains(secret),
                "gw bot leaked M3/mapped secret '{secret}': {bot_out}"
            );
        }
        assert!(bot_out.contains("[GATEWAY_REDACTED_SECRET]"));
    }
}
