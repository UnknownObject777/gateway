use std::fmt::Write as _;
use std::io::Write;
use std::sync::Arc;

use gw_bots::{
    BotCycleReport, BotEventBus, BotKind, BotProposal, ForegroundActivityTracker, ProposalStatus,
    ProposalStore,
};
use gw_core::TrackHealthRegistry;
use gw_vault::{CredentialBroker, SecretRedactor};
use serde_json::json;

use crate::cli::{BotAction, BotArgs};
use crate::error::CliError;
use crate::m3_wiring::{
    build_memory_backend, build_pseudonymizer_and_proposal_store, build_scavenger_runtime,
    ScavengerWiringDeps,
};
use crate::serve::{broker_options_from_config, load_gateway_config};

pub(crate) async fn run_bot(args: &BotArgs, out: &mut (dyn Write + Send)) -> Result<(), CliError> {
    let config = load_gateway_config(args.config.as_deref())?;
    let sqlite_path = args
        .db
        .clone()
        .unwrap_or_else(|| config.storage.sqlite_path.clone());

    let redactor = Arc::new(SecretRedactor::new());
    let broker =
        CredentialBroker::with_keyring(Arc::clone(&redactor), broker_options_from_config(&config));
    let health_registry = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    let track_refs: Vec<(&str, &str)> = config
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.api_key_ref.as_str()))
        .collect();
    for (track_id, outcome) in broker.register_tracks(track_refs) {
        health_registry.set_configured(&track_id, outcome.is_ok());
    }

    let memory = build_memory_backend(
        &config,
        &sqlite_path,
        &broker,
        &redactor,
        reqwest::Client::new(),
    )
    .await?;
    let (_pseudonymizer, proposal_store) = build_pseudonymizer_and_proposal_store(
        &config,
        &sqlite_path,
        &redactor,
        Arc::clone(&memory),
        Arc::clone(&health_registry),
    )?;

    match &args.action {
        BotAction::List { status } => {
            let parsed_status = match status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(raw) => Some(ProposalStatus::parse_str(raw)?),
            };
            let store = proposal_store;
            let proposals = run_store_blocking(move || store.list_proposals(parsed_status)).await?;
            write_proposals_output(out, args.json, &proposals, &redactor)
        }
        BotAction::Inspect { proposal_id } => {
            let id = proposal_id.clone();
            let store = proposal_store;
            let proposal = run_store_blocking(move || store.get_proposal(&id)).await?;
            write_single_proposal_output(out, args.json, &proposal, true, &redactor)
        }
        BotAction::Approve { proposal_id } => {
            let id = proposal_id.clone();
            let now_ms = ProposalStore::current_time_ms();
            let store = proposal_store;
            let proposal = run_store_blocking(move || store.approve_proposal(&id, now_ms)).await?;
            write_single_proposal_output(out, args.json, &proposal, false, &redactor)
        }
        BotAction::Reject {
            proposal_id,
            reason,
        } => {
            let id = proposal_id.clone();
            let reason_owned = reason.clone();
            let now_ms = ProposalStore::current_time_ms();
            let store = proposal_store;
            let proposal = run_store_blocking(move || {
                store.reject_proposal(&id, reason_owned.as_deref(), now_ms)
            })
            .await?;
            write_single_proposal_output(out, args.json, &proposal, false, &redactor)
        }
        BotAction::Run { bot, force } => {
            let filter = parse_bot_filter(bot.as_deref())?;
            let event_bus = Arc::new(BotEventBus::with_capacity(config.bots.event_bus_capacity));
            let tracker = ForegroundActivityTracker::new();
            let runtime = build_scavenger_runtime(ScavengerWiringDeps {
                config: &config,
                event_bus,
                activity_tracker: tracker.clone(),
                proposal_store,
                redactor: Arc::clone(&redactor),
                health_registry,
                broker: &broker,
                memory,
            });
            let now_ms = tracker.now_ms_i64();
            let report = runtime.run_cycle(filter, *force, now_ms).await?;
            write_cycle_output(out, args.json, &report, &redactor)
        }
    }
}

async fn run_store_blocking<T, F>(op: F) -> Result<T, CliError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, gw_bots::BotError> + Send + 'static,
{
    let res = tokio::task::spawn_blocking(op)
        .await
        .map_err(|err| std::io::Error::other(format!("bot store blocking task failed: {err}")))?;
    Ok(res?)
}

fn parse_bot_filter(raw: Option<&str>) -> Result<Option<BotKind>, CliError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => Ok(None),
        Some(other) => Ok(Some(BotKind::parse_str(other)?)),
    }
}

fn write_proposals_output(
    out: &mut (dyn Write + Send),
    as_json: bool,
    proposals: &[BotProposal],
    redactor: &SecretRedactor,
) -> Result<(), CliError> {
    if as_json {
        let raw = serde_json::to_string_pretty(&json!({ "proposals": proposals }))?;
        writeln!(out, "{}", redactor.redact(&raw))?;
        return Ok(());
    }
    if proposals.is_empty() {
        writeln!(out, "No Scavenger Bot proposals found.")?;
        return Ok(());
    }
    for prop in proposals {
        let line = format!(
            "[{}] {} ({} / {} / {}): {}",
            prop.status,
            prop.id,
            prop.bot_kind,
            prop.category,
            prop.classification.as_header_value(),
            prop.title
        );
        writeln!(out, "{}", redactor.redact(&line))?;
    }
    Ok(())
}

fn write_single_proposal_output(
    out: &mut (dyn Write + Send),
    as_json: bool,
    proposal: &BotProposal,
    include_diff: bool,
    redactor: &SecretRedactor,
) -> Result<(), CliError> {
    if as_json {
        let raw = serde_json::to_string_pretty(&json!({ "proposal": proposal }))?;
        writeln!(out, "{}", redactor.redact(&raw))?;
        return Ok(());
    }
    let mut text = format!(
        "ID:             {}\nStatus:         {}\nBot:            {}\nCategory:       {}\nClassification: {}\nTitle:          {}\nSummary:        {}",
        proposal.id,
        proposal.status,
        proposal.bot_kind,
        proposal.category,
        proposal.classification.as_header_value(),
        proposal.title,
        proposal.summary
    );
    if let Some(ref target) = proposal.target_path {
        let _ = write!(text, "\nTarget Path:    {target}");
    }
    if let Some(ref reason) = proposal.decision_reason {
        let _ = write!(text, "\nReason:         {reason}");
    }
    if include_diff && !proposal.diff.is_empty() {
        let _ = write!(text, "\n--- Diff ---\n{}", proposal.diff);
    }
    writeln!(out, "{}", redactor.redact(&text))?;
    Ok(())
}

fn write_cycle_output(
    out: &mut (dyn Write + Send),
    as_json: bool,
    report: &BotCycleReport,
    redactor: &SecretRedactor,
) -> Result<(), CliError> {
    if as_json {
        let raw = serde_json::to_string_pretty(report)?;
        writeln!(out, "{}", redactor.redact(&raw))?;
        return Ok(());
    }
    writeln!(
        out,
        "Scavenger cycle finished (deferred_by_load={}):",
        report.deferred_by_load
    )?;
    for run in &report.runs {
        let line = format!(
            "  - {}: events={} proposals={} alerts={} ({})",
            run.bot_kind,
            run.events_processed,
            run.proposals_created,
            run.alerts_raised,
            run.summary
        );
        writeln!(out, "{}", redactor.redact(&line))?;
    }
    if let Some(ref brief) = report.morning_brief {
        writeln!(out, "Morning Brief: {}", redactor.redact(&brief.headline))?;
    }
    Ok(())
}
