use gw_core::{ProjectClassification, PseudonymRuleKind};
use gw_vault::SecretRedactor;
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::BotError;
use crate::model::{
    format_utc_iso8601_ms, ApprovedPseudonymRule, ApprovedRouteOverride, BotKind, BotProposal,
    BotRunRecord, ProposalCategory, ProposalStatus,
};

/// Exact SQLite schema from `scavenger-bots-and-flywheel.md` §3.1.
pub(crate) const BOTS_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS bot_proposals (
    id               TEXT PRIMARY KEY,
    bot_kind         TEXT NOT NULL CHECK (bot_kind IN (
                         'flywheel_eval', 'sre_finops', 'skill_smith', 'secops_auditor', 'memory_gardener'
                     )),
    category         TEXT NOT NULL CHECK (category IN (
                         'skill_patch', 'route_policy', 'pseudonym_rule', 'dicl_promotion'
                     )),
    title            TEXT NOT NULL,
    summary          TEXT NOT NULL,
    classification   TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    target_path      TEXT,
    proposed_content TEXT,
    diff             TEXT NOT NULL,
    status           TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected')),
    decision_reason  TEXT,
    created_at_ms    INTEGER NOT NULL,
    decided_at_ms    INTEGER
);

CREATE INDEX IF NOT EXISTS idx_bot_proposals_status
    ON bot_proposals (status, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_runs (
    id                 TEXT PRIMARY KEY,
    bot_kind           TEXT NOT NULL CHECK (bot_kind IN (
                           'flywheel_eval', 'sre_finops', 'skill_smith', 'secops_auditor', 'memory_gardener'
                       )),
    started_at_ms      INTEGER NOT NULL,
    completed_at_ms    INTEGER NOT NULL,
    deferred_by_load   INTEGER NOT NULL DEFAULT 0,
    events_processed   INTEGER NOT NULL DEFAULT 0,
    proposals_created  INTEGER NOT NULL DEFAULT 0,
    alerts_raised      INTEGER NOT NULL DEFAULT 0,
    morning_brief_json TEXT,
    summary            TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_runs_kind_started
    ON bot_runs (bot_kind, started_at_ms DESC);

CREATE TABLE IF NOT EXISTS approved_pseudonym_rules (
    id             TEXT PRIMARY KEY,
    proposal_id    TEXT NOT NULL UNIQUE,
    rule_kind      TEXT NOT NULL CHECK (rule_kind IN ('literal', 'domain')),
    pattern        TEXT NOT NULL,
    classification TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    approved_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS approved_route_overrides (
    track_id          TEXT PRIMARY KEY,
    proposal_id       TEXT NOT NULL,
    priority_override INTEGER,
    demoted           INTEGER NOT NULL DEFAULT 0,
    reason            TEXT NOT NULL,
    approved_at_ms    INTEGER NOT NULL
);
";

pub(super) const SELECT_PROPOSAL_COLS: &str =
    "id, bot_kind, category, title, summary, classification, \
     target_path, proposed_content, diff, status, decision_reason, created_at_ms, decided_at_ms";

pub(super) fn fetch_proposal_required(
    conn: &Connection,
    id: &str,
    redactor: &SecretRedactor,
) -> Result<BotProposal, BotError> {
    if id.is_empty() {
        return Err(BotError::ProposalNotFound(String::new()));
    }
    let sql = format!("SELECT {SELECT_PROPOSAL_COLS} FROM bot_proposals WHERE id = ?1");
    conn.query_row(&sql, params![id], |row| row_to_proposal(row, redactor))
        .optional()
        .map_err(|err| BotError::Storage(err.to_string()))?
        .ok_or_else(|| BotError::ProposalNotFound(id.to_string()))?
}

pub(super) fn row_to_proposal(
    row: &Row<'_>,
    redactor: &SecretRedactor,
) -> rusqlite::Result<Result<BotProposal, BotError>> {
    let id: String = row.get(0)?;
    let bot_kind_raw: String = row.get(1)?;
    let category_raw: String = row.get(2)?;
    let title: String = row.get(3)?;
    let summary: String = row.get(4)?;
    let class_raw: String = row.get(5)?;
    let target_path: Option<String> = row.get(6)?;
    let proposed_content: Option<String> = row.get(7)?;
    let diff: String = row.get(8)?;
    let status_raw: String = row.get(9)?;
    let decision_reason: Option<String> = row.get(10)?;
    let created_at_ms: i64 = row.get(11)?;
    let decided_at_ms: Option<i64> = row.get(12)?;

    Ok((|| {
        let bot_kind = BotKind::parse_str(&bot_kind_raw)?;
        let category = ProposalCategory::parse_str(&category_raw)?;
        let classification = ProjectClassification::parse_header(&class_raw)
            .map_err(|err| BotError::Storage(err.to_string()))?;
        let status = ProposalStatus::parse_str(&status_raw)?;
        Ok(BotProposal {
            id,
            bot_kind,
            category,
            title: redactor.redact(&title),
            summary: redactor.redact(&summary),
            classification,
            target_path: target_path.map(|p| redactor.redact(&p)),
            proposed_content: proposed_content.map(|c| redactor.redact(&c)),
            diff: redactor.redact(&diff),
            status,
            decision_reason: decision_reason.map(|r| redactor.redact(&r)),
            created_at_ms,
            decided_at_ms,
            created_at: format_utc_iso8601_ms(created_at_ms),
        })
    })())
}

pub(super) fn row_to_bot_run(
    row: &Row<'_>,
    redactor: &SecretRedactor,
) -> rusqlite::Result<Result<BotRunRecord, BotError>> {
    let id: String = row.get(0)?;
    let bot_kind_raw: String = row.get(1)?;
    let started_at_ms: i64 = row.get(2)?;
    let completed_at_ms: i64 = row.get(3)?;
    let deferred_raw: i64 = row.get(4)?;
    let events_raw: i64 = row.get(5)?;
    let proposals_raw: i64 = row.get(6)?;
    let alerts_raw: i64 = row.get(7)?;
    let brief_raw: Option<String> = row.get(8)?;
    let summary_raw: String = row.get(9)?;

    Ok((|| {
        let bot_kind = BotKind::parse_str(&bot_kind_raw)?;
        Ok(BotRunRecord {
            id,
            bot_kind,
            started_at_ms,
            completed_at_ms,
            deferred_by_load: deferred_raw != 0,
            events_processed: u64::try_from(events_raw.max(0)).unwrap_or(0),
            proposals_created: u64::try_from(proposals_raw.max(0)).unwrap_or(0),
            alerts_raised: u64::try_from(alerts_raw.max(0)).unwrap_or(0),
            morning_brief_json: brief_raw.map(|b| redactor.redact(&b)),
            summary: redactor.redact(&summary_raw),
        })
    })())
}

pub(super) const SELECT_BOT_RUN_COLS: &str =
    "id, bot_kind, started_at_ms, completed_at_ms, deferred_by_load, \
     events_processed, proposals_created, alerts_raised, morning_brief_json, summary";

fn collect_mapped_rows<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut mapper: F,
) -> Result<Vec<T>, BotError>
where
    P: rusqlite::Params,
    F: FnMut(&Row<'_>) -> rusqlite::Result<Result<T, BotError>>,
{
    let mut stmt = conn
        .prepare(sql)
        .map_err(|err| BotError::Storage(err.to_string()))?;
    let rows = stmt
        .query_map(params, |row| mapper(row))
        .map_err(|err| BotError::Storage(err.to_string()))?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(|err| BotError::Storage(err.to_string()))??);
    }
    Ok(out)
}

pub(super) fn query_approved_pseudonym_rules(
    conn: &Connection,
    redactor: &SecretRedactor,
) -> Result<Vec<ApprovedPseudonymRule>, BotError> {
    collect_mapped_rows(
        conn,
        "SELECT id, proposal_id, rule_kind, pattern, classification, approved_at_ms
         FROM approved_pseudonym_rules
         ORDER BY approved_at_ms ASC, id ASC",
        [],
        |row| {
            let id: String = row.get(0)?;
            let proposal_id: String = row.get(1)?;
            let kind_raw: String = row.get(2)?;
            let pattern: String = row.get(3)?;
            let class_raw: String = row.get(4)?;
            let approved_at_ms: i64 = row.get(5)?;
            Ok((|| {
                let rule_kind = PseudonymRuleKind::parse_str(&kind_raw)
                    .map_err(|err| BotError::InvalidInput(err.to_string()))?;
                let classification = ProjectClassification::parse_header(&class_raw)
                    .map_err(|err| BotError::Storage(err.to_string()))?;
                Ok(ApprovedPseudonymRule {
                    id,
                    proposal_id,
                    rule_kind,
                    pattern: redactor.redact(&pattern),
                    classification,
                    approved_at_ms,
                })
            })())
        },
    )
}

pub(super) fn query_approved_route_overrides(
    conn: &Connection,
    redactor: &SecretRedactor,
) -> Result<Vec<ApprovedRouteOverride>, BotError> {
    collect_mapped_rows(
        conn,
        "SELECT track_id, proposal_id, priority_override, demoted, reason, approved_at_ms
         FROM approved_route_overrides
         ORDER BY track_id ASC",
        [],
        |row| {
            let track_id: String = row.get(0)?;
            let proposal_id: String = row.get(1)?;
            let priority_raw: Option<i64> = row.get(2)?;
            let demoted_raw: i64 = row.get(3)?;
            let reason: String = row.get(4)?;
            let approved_at_ms: i64 = row.get(5)?;
            Ok(Ok(ApprovedRouteOverride {
                track_id,
                proposal_id,
                priority_override: priority_raw.and_then(|v| u32::try_from(v.max(0)).ok()),
                demoted: demoted_raw != 0,
                reason: redactor.redact(&reason),
                approved_at_ms,
            }))
        },
    )
}

pub(super) fn query_proposals(
    conn: &Connection,
    status: Option<ProposalStatus>,
    redactor: &SecretRedactor,
) -> Result<Vec<BotProposal>, BotError> {
    if let Some(filter) = status {
        let sql = format!(
            "SELECT {SELECT_PROPOSAL_COLS} FROM bot_proposals \
             WHERE status = ?1 ORDER BY created_at_ms DESC, id ASC"
        );
        collect_mapped_rows(conn, &sql, params![filter.as_str()], |row| {
            row_to_proposal(row, redactor)
        })
    } else {
        let sql = format!(
            "SELECT {SELECT_PROPOSAL_COLS} FROM bot_proposals \
             ORDER BY created_at_ms DESC, id ASC"
        );
        collect_mapped_rows(conn, &sql, [], |row| row_to_proposal(row, redactor))
    }
}

pub(super) fn query_bot_runs(
    conn: &Connection,
    bot_kind: Option<BotKind>,
    limit: usize,
    redactor: &SecretRedactor,
) -> Result<Vec<BotRunRecord>, BotError> {
    let capped = i64::try_from(limit.clamp(1, 500)).unwrap_or(50);
    if let Some(kind) = bot_kind {
        let sql = format!(
            "SELECT {SELECT_BOT_RUN_COLS} FROM bot_runs \
             WHERE bot_kind = ?1 ORDER BY started_at_ms DESC, id ASC LIMIT ?2"
        );
        collect_mapped_rows(conn, &sql, params![kind.as_str(), capped], |row| {
            row_to_bot_run(row, redactor)
        })
    } else {
        let sql = format!(
            "SELECT {SELECT_BOT_RUN_COLS} FROM bot_runs \
             ORDER BY started_at_ms DESC, id ASC LIMIT ?1"
        );
        collect_mapped_rows(conn, &sql, params![capped], |row| {
            row_to_bot_run(row, redactor)
        })
    }
}
