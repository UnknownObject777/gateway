mod schema;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gw_core::TrackHealthRegistry;
use gw_vault::SecretRedactor;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

use crate::approval::{
    apply_pseudonym_rule, apply_route_policy, apply_skill_patch, prepare_dicl_promotion,
};
use crate::error::BotError;
use crate::model::{
    ApprovedPseudonymRule, ApprovedRouteOverride, BotKind, BotProposal, BotRunRecord,
    CreateProposalInput, MorningBrief, ProposalCategory, ProposalStatus,
};
use crate::policy::system_epoch_ms;
use crate::sinks::{DiclPromotionSink, PseudonymRuleSink, RouteOverrideSink};

use self::schema::{
    fetch_proposal_required, query_approved_pseudonym_rules, query_approved_route_overrides,
    query_bot_runs, query_proposals, BOTS_SCHEMA_SQL,
};

/// SQLite-backed store for `bot_proposals`, `bot_runs`, and deterministic 4-category approvals.
#[derive(Clone)]
pub struct ProposalStore {
    conn: Arc<Mutex<Connection>>,
    redactor: Arc<SecretRedactor>,
    skills_dirs: Vec<PathBuf>,
    dicl_sink: Option<Arc<dyn DiclPromotionSink>>,
    pseudonym_sink: Option<Arc<dyn PseudonymRuleSink>>,
    route_override_sink: Option<Arc<dyn RouteOverrideSink>>,
}

impl std::fmt::Debug for ProposalStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalStore")
            .field("skills_dirs", &self.skills_dirs)
            .finish_non_exhaustive()
    }
}

impl ProposalStore {
    /// Opens or initializes `bot_proposals`, `bot_runs`, `approved_pseudonym_rules`, and
    /// `approved_route_overrides` at `sqlite_path` (`PRAGMA busy_timeout = 5000;` before `WAL`).
    pub fn open(sqlite_path: &Path, redactor: Arc<SecretRedactor>) -> Result<Self, BotError> {
        if let Some(parent) = sqlite_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    BotError::Storage(format!(
                        "failed to create sqlite directory '{}': {err}",
                        parent.display()
                    ))
                })?;
            }
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            BotError::Storage(format!(
                "failed to open sqlite db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        Self::from_connection(conn, redactor)
    }

    /// Opens an isolated in-memory SQLite `ProposalStore` for deterministic unit tests.
    pub fn open_in_memory(redactor: Arc<SecretRedactor>) -> Result<Self, BotError> {
        let conn = Connection::open_in_memory()
            .map_err(|err| BotError::Storage(format!("failed to open in-memory sqlite: {err}")))?;
        Self::from_connection(conn, redactor)
    }

    #[must_use]
    pub fn current_time_ms() -> i64 {
        i64::try_from(system_epoch_ms()).unwrap_or(i64::MAX)
    }

    fn from_connection(conn: Connection, redactor: Arc<SecretRedactor>) -> Result<Self, BotError> {
        // busy_timeout MUST precede journal_mode = WAL on shared SQLite DBs.
        conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
            .map_err(|err| BotError::Storage(format!("sqlite pragma setup failed: {err}")))?;
        conn.execute_batch(BOTS_SCHEMA_SQL)
            .map_err(|err| BotError::Storage(format!("sqlite schema setup failed: {err}")))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            redactor,
            skills_dirs: Vec::new(),
            dicl_sink: None,
            pseudonym_sink: None,
            route_override_sink: None,
        })
    }

    #[must_use]
    pub fn with_skills_dirs(mut self, skills_dirs: Vec<PathBuf>) -> Self {
        self.skills_dirs = skills_dirs;
        self
    }

    #[must_use]
    pub fn skills_dirs(&self) -> &[PathBuf] {
        &self.skills_dirs
    }

    #[must_use]
    pub fn with_dicl_sink(mut self, sink: Arc<dyn DiclPromotionSink>) -> Self {
        self.dicl_sink = Some(sink);
        self
    }

    #[must_use]
    pub fn with_pseudonym_sink(mut self, sink: Arc<dyn PseudonymRuleSink>) -> Self {
        self.pseudonym_sink = Some(sink);
        self
    }

    #[must_use]
    pub fn with_route_override_sink(mut self, sink: Arc<dyn RouteOverrideSink>) -> Self {
        self.route_override_sink = Some(sink);
        self
    }

    #[must_use]
    pub fn with_health_registry(self, registry: Arc<TrackHealthRegistry>) -> Self {
        self.with_route_override_sink(registry)
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, BotError> {
        self.conn
            .lock()
            .map_err(|_| BotError::Storage("bot sqlite connection mutex poisoned".to_string()))
    }

    /// Stages a new `pending` proposal after scrubbing all text fields with `SecretRedactor`.
    pub fn create_proposal(
        &self,
        input: CreateProposalInput,
        now_ms: i64,
    ) -> Result<BotProposal, BotError> {
        let title = self.redactor.redact(input.title.trim());
        if title.is_empty() {
            return Err(BotError::InvalidInput(
                "proposal title must not be empty".to_string(),
            ));
        }
        let id = match input.id {
            Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
            _ => format!("prop_{}", Uuid::new_v4().simple()),
        };
        let summary = self.redactor.redact(input.summary.trim());
        let target_path = input.target_path.map(|p| self.redactor.redact(&p));
        let proposed_content = input.proposed_content.map(|c| self.redactor.redact(&c));
        let diff = self.redactor.redact(&input.diff);

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| BotError::Storage(err.to_string()))?;

        tx.execute(
            "INSERT INTO bot_proposals (
                id, bot_kind, category, title, summary, classification,
                target_path, proposed_content, diff, status, decision_reason,
                created_at_ms, decided_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', NULL, ?10, NULL)",
            params![
                id,
                input.bot_kind.as_str(),
                input.category.as_str(),
                title,
                summary,
                input.classification.as_header_value(),
                target_path,
                proposed_content,
                diff,
                now_ms,
            ],
        )
        .map_err(|err| BotError::Storage(format!("failed inserting bot_proposal: {err}")))?;

        let stored = fetch_proposal_required(&tx, &id, &self.redactor)?;
        tx.commit()
            .map_err(|err| BotError::Storage(err.to_string()))?;
        Ok(stored)
    }

    pub fn get_proposal(&self, id: &str) -> Result<BotProposal, BotError> {
        let conn = self.lock_conn()?;
        fetch_proposal_required(&conn, id.trim(), &self.redactor)
    }

    pub fn list_proposals(
        &self,
        status: Option<ProposalStatus>,
    ) -> Result<Vec<BotProposal>, BotError> {
        let conn = self.lock_conn()?;
        query_proposals(&conn, status, &self.redactor)
    }

    /// Atomically validates `status == 'pending'` and executes the deterministic 4-category
    /// approval side-effect. For `dicl_promotion`, atomically claims `status = 'approved'` inside
    /// `TransactionBehavior::Immediate`, releases the SQLite file write lock so same-file
    /// `SqliteMemoryStore` will not deadlock while holding the in-process mutex, and executes an
    /// immediate compensating `status = 'pending'` rollback if `DiclPromotionSink` fails.
    pub fn approve_proposal(&self, id: &str, now_ms: i64) -> Result<BotProposal, BotError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| BotError::Storage(err.to_string()))?;

        let proposal = fetch_proposal_required(&tx, id.trim(), &self.redactor)?;
        if proposal.status != ProposalStatus::Pending {
            return Err(BotError::ProposalNotPending {
                id: proposal.id,
                status: proposal.status.as_str().to_string(),
            });
        }

        if proposal.category == ProposalCategory::DiclPromotion {
            let (sink, payload) =
                prepare_dicl_promotion(&proposal, self.dicl_sink.as_deref(), &self.redactor)?;
            let changed = tx
                .execute(
                    "UPDATE bot_proposals
                     SET status = 'approved', decided_at_ms = ?2
                     WHERE id = ?1 AND status = 'pending'",
                    params![proposal.id, now_ms],
                )
                .map_err(|err| BotError::Storage(err.to_string()))?;
            if changed != 1 {
                let latest = fetch_proposal_required(&tx, &proposal.id, &self.redactor)?;
                return Err(BotError::ProposalNotPending {
                    id: latest.id,
                    status: latest.status.as_str().to_string(),
                });
            }
            let updated = fetch_proposal_required(&tx, &proposal.id, &self.redactor)?;
            tx.commit()
                .map_err(|err| BotError::Storage(err.to_string()))?;

            if let Err(sink_err) = sink.promote_dicl(&proposal.id, &payload, now_ms) {
                if let Ok(comp_tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate)
                {
                    let _ = comp_tx.execute(
                        "UPDATE bot_proposals
                         SET status = 'pending', decided_at_ms = NULL
                         WHERE id = ?1 AND status = 'approved'",
                        params![proposal.id],
                    );
                    let _ = comp_tx.commit();
                }
                return Err(sink_err);
            }
            return Ok(updated);
        }

        match proposal.category {
            ProposalCategory::SkillPatch => {
                apply_skill_patch(&proposal, &self.skills_dirs, &self.redactor)?;
            }
            ProposalCategory::DiclPromotion => {}
            ProposalCategory::PseudonymRule => {
                apply_pseudonym_rule(
                    &tx,
                    &proposal,
                    self.pseudonym_sink.as_deref(),
                    &self.redactor,
                    now_ms,
                )?;
            }
            ProposalCategory::RoutePolicy => {
                apply_route_policy(
                    &tx,
                    &proposal,
                    self.route_override_sink.as_deref(),
                    &self.redactor,
                    now_ms,
                )?;
            }
        }

        tx.execute(
            "UPDATE bot_proposals
             SET status = 'approved', decided_at_ms = ?2
             WHERE id = ?1 AND status = 'pending'",
            params![proposal.id, now_ms],
        )
        .map_err(|err| BotError::Storage(err.to_string()))?;

        let updated = fetch_proposal_required(&tx, &proposal.id, &self.redactor)?;
        tx.commit()
            .map_err(|err| BotError::Storage(err.to_string()))?;
        Ok(updated)
    }

    /// Atomically transitions a `pending` proposal to `rejected` and persists scrubbed `decision_reason`.
    pub fn reject_proposal(
        &self,
        id: &str,
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<BotProposal, BotError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| BotError::Storage(err.to_string()))?;

        let proposal = fetch_proposal_required(&tx, id.trim(), &self.redactor)?;
        if proposal.status != ProposalStatus::Pending {
            return Err(BotError::ProposalNotPending {
                id: proposal.id,
                status: proposal.status.as_str().to_string(),
            });
        }

        let scrubbed_reason = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| self.redactor.redact(s));

        tx.execute(
            "UPDATE bot_proposals
             SET status = 'rejected', decision_reason = ?2, decided_at_ms = ?3
             WHERE id = ?1",
            params![proposal.id, scrubbed_reason, now_ms],
        )
        .map_err(|err| BotError::Storage(err.to_string()))?;

        let updated = fetch_proposal_required(&tx, &proposal.id, &self.redactor)?;
        tx.commit()
            .map_err(|err| BotError::Storage(err.to_string()))?;
        Ok(updated)
    }

    /// Records a `bot_runs` execution row after scrubbing `summary` and `morning_brief_json`.
    pub fn record_bot_run(&self, run: &BotRunRecord) -> Result<(), BotError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| BotError::Storage(err.to_string()))?;

        let run_id = if run.id.trim().is_empty() {
            format!("run_{}", Uuid::new_v4().simple())
        } else {
            run.id.trim().to_string()
        };
        let brief_json = run
            .morning_brief_json
            .as_deref()
            .map(|j| self.redactor.redact(j));
        let summary = self.redactor.redact(&run.summary);

        tx.execute(
            "INSERT INTO bot_runs (
                id, bot_kind, started_at_ms, completed_at_ms, deferred_by_load,
                events_processed, proposals_created, alerts_raised, morning_brief_json, summary
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                run_id,
                run.bot_kind.as_str(),
                run.started_at_ms,
                run.completed_at_ms,
                i64::from(run.deferred_by_load),
                i64::try_from(run.events_processed).unwrap_or(i64::MAX),
                i64::try_from(run.proposals_created).unwrap_or(i64::MAX),
                i64::try_from(run.alerts_raised).unwrap_or(i64::MAX),
                brief_json,
                summary,
            ],
        )
        .map_err(|err| BotError::Storage(format!("failed inserting bot_run: {err}")))?;

        tx.commit()
            .map_err(|err| BotError::Storage(err.to_string()))
    }

    pub fn list_bot_runs(
        &self,
        bot_kind: Option<BotKind>,
        limit: usize,
    ) -> Result<Vec<BotRunRecord>, BotError> {
        let conn = self.lock_conn()?;
        query_bot_runs(&conn, bot_kind, limit, &self.redactor)
    }

    pub fn latest_morning_brief(&self) -> Result<Option<MorningBrief>, BotError> {
        let conn = self.lock_conn()?;
        let raw_json: Option<String> = conn
            .query_row(
                "SELECT morning_brief_json FROM bot_runs
                 WHERE morning_brief_json IS NOT NULL
                 ORDER BY completed_at_ms DESC, started_at_ms DESC
                 LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| BotError::Storage(err.to_string()))?;
        let Some(raw) = raw_json else {
            return Ok(None);
        };
        let scrubbed = self.redactor.redact(&raw);
        let brief = serde_json::from_str::<MorningBrief>(&scrubbed)
            .map_err(|err| BotError::Serialization(format!("invalid MorningBrief JSON: {err}")))?;
        Ok(Some(brief))
    }

    pub fn count_alerts_since(&self, since_ms: i64) -> Result<u64, BotError> {
        let conn = self.lock_conn()?;
        let sum: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(alerts_raised), 0) FROM bot_runs WHERE completed_at_ms >= ?1",
                params![since_ms],
                |row| row.get(0),
            )
            .map_err(|err| BotError::Storage(err.to_string()))?;
        Ok(u64::try_from(sum.max(0)).unwrap_or(0))
    }

    pub fn load_approved_pseudonym_rules(&self) -> Result<Vec<ApprovedPseudonymRule>, BotError> {
        let conn = self.lock_conn()?;
        query_approved_pseudonym_rules(&conn, &self.redactor)
    }

    pub fn load_approved_route_overrides(&self) -> Result<Vec<ApprovedRouteOverride>, BotError> {
        let conn = self.lock_conn()?;
        query_approved_route_overrides(&conn, &self.redactor)
    }
}
