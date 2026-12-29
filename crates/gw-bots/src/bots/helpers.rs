use gw_vault::SecretRedactor;
use uuid::Uuid;

use super::{BotCycleReport, BotStepStats};
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{BotKind, BotRunRecord};
use crate::store::ProposalStore;

pub(super) async fn run_blocking_bot_op<T, F>(op: F) -> Result<T, BotError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, BotError> + Send + 'static,
{
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|err| BotError::Storage(format!("bot blocking task join error: {err}")))?
}

pub(super) fn record_deferred_runs_sync(
    store: &ProposalStore,
    selected_bots: Vec<BotKind>,
    now_ms: i64,
) -> Result<BotCycleReport, BotError> {
    let mut deferred_runs = Vec::with_capacity(selected_bots.len());
    for kind in selected_bots {
        let record = BotRunRecord {
            id: format!("run_{}", Uuid::new_v4().simple()),
            bot_kind: kind,
            started_at_ms: now_ms,
            completed_at_ms: now_ms,
            deferred_by_load: true,
            events_processed: 0,
            proposals_created: 0,
            alerts_raised: 0,
            morning_brief_json: None,
            summary: "deferred by foreground load policy".to_string(),
        };
        store.record_bot_run(&record)?;
        deferred_runs.push(record);
    }
    Ok(BotCycleReport {
        deferred_by_load: true,
        runs: deferred_runs,
        morning_brief: None,
    })
}

pub(super) const fn event_owner(event: &GatewayRuntimeEvent) -> BotKind {
    match event {
        GatewayRuntimeEvent::SpotEscalationRecovered { .. } => BotKind::FlywheelEval,
        GatewayRuntimeEvent::TelemetrySampled { .. } => BotKind::SreFinOps,
        GatewayRuntimeEvent::ToolLoweringFailed { .. }
        | GatewayRuntimeEvent::KanbanReviewRejected { .. } => BotKind::SkillSmith,
        GatewayRuntimeEvent::OutboundPromptMirrored { .. } => BotKind::SecOpsAuditor,
        GatewayRuntimeEvent::KanbanCardCompleted { .. } => BotKind::MemoryGardener,
    }
}

pub(super) fn build_run_record(
    bot_kind: BotKind,
    now_ms: i64,
    stats: BotStepStats,
    morning_brief_json: Option<String>,
) -> BotRunRecord {
    BotRunRecord {
        id: format!("run_{}", Uuid::new_v4().simple()),
        bot_kind,
        started_at_ms: now_ms,
        completed_at_ms: now_ms,
        deferred_by_load: false,
        events_processed: stats.events_processed,
        proposals_created: stats.proposals_created,
        alerts_raised: stats.alerts_raised,
        morning_brief_json,
        summary: stats.summary,
    }
}

pub(crate) fn scrub_bearer_and_secrets(
    raw: &str,
    bearer: Option<&str>,
    redactor: Option<&SecretRedactor>,
) -> String {
    let without_bearer = match bearer {
        Some(tok) if !tok.is_empty() => raw.replace(tok, gw_vault::REDACTION_MARKER),
        _ => raw.to_string(),
    };
    match redactor {
        Some(r) => r.redact(&without_bearer),
        None => without_bearer,
    }
}

pub(crate) fn flatten_single_line(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect()
}
