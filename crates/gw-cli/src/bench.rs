use std::fmt::Write as _;
use std::io::Write;
use std::sync::Arc;

use gw_bench::{run_bench, BenchConfig, BenchReport, BenchSuite, TriageReplayReport};
use gw_vault::{CredentialBroker, SecretRedactor};

use crate::cli::BenchArgs;
use crate::error::CliError;
use crate::serve::{broker_options_from_config, load_gateway_config};

/// Builds a `SecretRedactor` pre-seeded on a best-effort basis with any locally configured
/// `vault://` / `.env` / process-env track credentials so `gw bench --dataset ...` scrubs
/// accidental local secrets from outputs and error messages while remaining infallible on clean CI hosts.
#[must_use]
pub(crate) fn build_cli_bench_redactor() -> Arc<SecretRedactor> {
    let redactor = Arc::new(SecretRedactor::new());
    let config = load_gateway_config(None).unwrap_or_default();
    let broker =
        CredentialBroker::with_keyring(Arc::clone(&redactor), broker_options_from_config(&config));
    let track_refs: Vec<(&str, &str)> = config
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.api_key_ref.as_str()))
        .collect();
    let _ = broker.register_tracks(track_refs);
    redactor
}

/// Executes `gw bench`, writes optional `--output` JSON via async I/O, prints terminal or `--json`
/// output, scrubs any errors through `redactor`, and fails closed with [`CliError::BenchGateFailed`]
/// whenever `!report.passed`.
pub(crate) async fn run_bench_command(
    args: &BenchArgs,
    redactor: &Arc<SecretRedactor>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let suite = BenchSuite::parse_str(&args.suite)
        .map_err(|err| CliError::InvalidArgument(redactor.redact(&err.to_string())))?;
    let cfg = BenchConfig {
        suite,
        concurrency: args.concurrency,
        triage_timeout_ms: args.triage_timeout_ms,
        simulated_triage_delay_ms: 0,
        dataset_path: args.dataset.clone(),
        l2_baseline_path: None,
    };

    let report = run_bench(&cfg, redactor)
        .await
        .map_err(|err| CliError::InvalidArgument(redactor.redact(&err.to_string())))?;
    let raw_json = serde_json::to_string_pretty(&report)?;
    let scrubbed_json = redactor.redact(&raw_json);

    if let Some(ref output_path) = args.output {
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        tokio::fs::write(output_path, format!("{scrubbed_json}\n")).await?;
    }

    if args.json {
        writeln!(out, "{scrubbed_json}")?;
    } else {
        let formatted = redactor.redact(&format_bench_terminal_report(&report));
        write!(out, "{formatted}")?;
    }

    if !report.passed {
        return Err(CliError::BenchGateFailed(
            redactor.redact(&report.failures.join("; ")),
        ));
    }
    Ok(())
}

fn format_bench_terminal_report(report: &BenchReport) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "=== {} ===", report.headline);
    let _ = writeln!(
        s,
        "suite: {} | passed: {} | generated_at_ms: {}",
        report.suite, report.passed, report.generated_at_ms
    );

    if let Some(ref tr) = report.triage_replay {
        append_triage_section(&mut s, tr);
    }
    append_experiments_section(&mut s, report);

    if !report.failures.is_empty() {
        let _ = writeln!(s, "\n[FAILURES]");
        for failure in &report.failures {
            let _ = writeln!(s, "  - {failure}");
        }
    }

    s
}

fn append_triage_section(s: &mut String, tr: &TriageReplayReport) {
    let _ = writeln!(s, "\n[L3 Shadow Replay — triage_replay]");
    let _ = writeln!(
        s,
        "  dataset_source                 : {}",
        tr.dataset_source
    );
    let _ = writeln!(s, "  total_samples                  : {}", tr.total_samples);
    let _ = writeln!(
        s,
        "  structured_success_rate        : {:.2}%",
        tr.structured_success_rate * 100.0
    );
    let _ = writeln!(
        s,
        "  fail_open_count                : {}",
        tr.fail_open_count
    );
    let _ = writeln!(
        s,
        "  scene_agreement_rate           : {:.2}% (min 90.00%)",
        tr.scene_agreement_rate * 100.0
    );
    let _ = writeln!(
        s,
        "  tier_agreement_rate            : {:.2}% (min 90.00%)",
        tr.tier_agreement_rate * 100.0
    );
    let _ = writeln!(
        s,
        "  foldable_log_ratio             : {:.2}%",
        tr.foldable_log_ratio * 100.0
    );
    let _ = writeln!(
        s,
        "  flash_offload_ratio            : {:.2}%",
        tr.flash_offload_ratio * 100.0
    );
    let _ = writeln!(
        s,
        "  prefix_cache_hit_rate          : {:.2}% (l2_present={}, delta={:+.2}%)",
        tr.prefix_cache_hit_rate * 100.0,
        tr.l2_baseline_present,
        tr.prefix_cache_hit_rate_delta_vs_l2 * 100.0
    );
}

fn append_experiments_section(s: &mut String, report: &BenchReport) {
    if let Some(ref ea) = report.experiment_a {
        let _ = writeln!(s, "\n[Experiment A — Exoskeleton Gain Control]");
        let _ = writeln!(
            s,
            "  completion_rate (direct -> gw) : {:.2}% -> {:.2}% ({} tasks)",
            ea.direct_completion_rate * 100.0,
            ea.gateway_completion_rate * 100.0,
            ea.tasks_total
        );
        let _ = writeln!(
            s,
            "  valid_tool_call_rate           : {:.2}%",
            ea.valid_tool_call_rate * 100.0
        );
        let _ = writeln!(
            s,
            "  prefix_cache_hit_rate          : {:.2}%",
            ea.prefix_cache_hit_rate * 100.0
        );
        let _ = writeln!(
            s,
            "  cost_usd (direct -> gw, delta) : ${:.6} -> ${:.6} (${:+.6})",
            ea.direct_cost_usd, ea.gateway_cost_usd, ea.total_cost_usd_delta
        );
    }

    if let Some(ref eb) = report.experiment_b {
        let _ = writeln!(s, "\n[Experiment B — Multi-Track Chaos & HIR]");
        let _ = writeln!(
            s,
            "  auto_completion (direct -> gw) : {:.2}% -> {:.2}% ({} tasks)",
            eb.direct_auto_completion_rate * 100.0,
            eb.gateway_auto_completion_rate * 100.0,
            eb.tasks_total
        );
        let _ = writeln!(
            s,
            "  HIR per 10 tasks (direct -> gw): {:.2} -> {:.2}",
            eb.direct_hir_per_10_tasks, eb.gateway_hir_per_10_tasks
        );
        let _ = writeln!(
            s,
            "  recoveries (sse/failover/spot) : {} / {} / {}",
            eb.malformed_sse_recovered_count, eb.failover_recoveries, eb.spot_escalation_recoveries
        );
    }

    if let Some(ref ec) = report.experiment_c {
        let _ = writeln!(
            s,
            "\n[Experiment C — Concurrent Classification & Pseudonymization]"
        );
        let _ = writeln!(
            s,
            "  concurrency / total_requests   : {} / {} ({:.1} req/s)",
            ec.concurrency, ec.total_requests, ec.requests_per_sec
        );
        let _ = writeln!(
            s,
            "  gateway overhead (p50/p95/p99) : {:.2} ms / {:.2} ms / {:.2} ms",
            ec.p50_overhead_ms, ec.p95_overhead_ms, ec.p99_overhead_ms
        );
        let _ = writeln!(
            s,
            "  untrusted_relay interception   : {:.2}% (required 100.00%)",
            ec.untrusted_relay_interception_accuracy * 100.0
        );
        let _ = writeln!(
            s,
            "  pseudonym restoration accuracy : {:.2}% (required 100.00%)",
            ec.pseudonym_restoration_accuracy * 100.0
        );
    }
}
