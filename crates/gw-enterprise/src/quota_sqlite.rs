use std::path::Path;
use std::sync::{Arc, Mutex};

use gw_core::{ProjectClassification, WorkflowScene};
use rusqlite::{params, Connection, TransactionBehavior};

use crate::error::EnterpriseError;
use crate::quota::{BoxQuotaFuture, QuotaBackend, QuotaLedger, QuotaRule, QuotaUsageEntry};

const QUOTA_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS quota_usage_events (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at_ms   INTEGER NOT NULL,
    role            TEXT NOT NULL,
    classification  TEXT NOT NULL,
    workflow_scene  TEXT NOT NULL,
    tokens          INTEGER NOT NULL,
    cost_usd        REAL NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quota_usage_lookup
    ON quota_usage_events (role, classification, created_at_ms DESC);
";

struct SqliteQuotaBackend {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteQuotaBackend {
    fn from_connection(conn: Connection) -> Result<Self, EnterpriseError> {
        // busy_timeout MUST precede journal_mode = WAL on shared SQLite DBs.
        conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
            .map_err(|err| EnterpriseError::Storage(format!("sqlite pragma failed: {err}")))?;
        conn.execute_batch(QUOTA_SCHEMA_SQL)
            .map_err(|err| EnterpriseError::Storage(format!("sqlite schema failed: {err}")))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }
}

fn query_sqlite_rolling_usage(
    conn: &Mutex<Connection>,
    role: &str,
    classification: ProjectClassification,
    scene: Option<WorkflowScene>,
    cutoff_ms: i64,
) -> Result<(u64, f64), EnterpriseError> {
    let guard = conn
        .lock()
        .map_err(|_| EnterpriseError::Storage("sqlite quota mutex poisoned".to_string()))?;
    let class_str = classification.as_header_value();
    let row_res = match (role == "*", scene) {
        (false, Some(sc)) => guard.query_row(
            "SELECT COALESCE(SUM(tokens), 0), COALESCE(SUM(cost_usd), 0.0)
             FROM quota_usage_events
             WHERE role = ?1 AND classification = ?2 AND workflow_scene = ?3 AND created_at_ms > ?4",
            params![role, class_str, sc.as_header_value(), cutoff_ms],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        ),
        (false, None) => guard.query_row(
            "SELECT COALESCE(SUM(tokens), 0), COALESCE(SUM(cost_usd), 0.0)
             FROM quota_usage_events
             WHERE role = ?1 AND classification = ?2 AND created_at_ms > ?3",
            params![role, class_str, cutoff_ms],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        ),
        (true, Some(sc)) => guard.query_row(
            "SELECT COALESCE(SUM(tokens), 0), COALESCE(SUM(cost_usd), 0.0)
             FROM quota_usage_events
             WHERE classification = ?1 AND workflow_scene = ?2 AND created_at_ms > ?3",
            params![class_str, sc.as_header_value(), cutoff_ms],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        ),
        (true, None) => guard.query_row(
            "SELECT COALESCE(SUM(tokens), 0), COALESCE(SUM(cost_usd), 0.0)
             FROM quota_usage_events
             WHERE classification = ?1 AND created_at_ms > ?2",
            params![class_str, cutoff_ms],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)),
        ),
    };
    let (raw_tokens, cost) =
        row_res.map_err(|err| EnterpriseError::Storage(format!("sqlite quota query: {err}")))?;
    Ok((u64::try_from(raw_tokens.max(0)).unwrap_or(0), cost.max(0.0)))
}

fn record_sqlite_usage(
    conn: &Mutex<Connection>,
    entry: &QuotaUsageEntry,
) -> Result<(), EnterpriseError> {
    let mut guard = conn
        .lock()
        .map_err(|_| EnterpriseError::Storage("sqlite quota mutex poisoned".to_string()))?;
    let tx = guard
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| EnterpriseError::Storage(format!("sqlite quota tx begin: {err}")))?;
    let tokens_i64 = i64::try_from(entry.actual_tokens).unwrap_or(i64::MAX);
    tx.execute(
        "INSERT INTO quota_usage_events (created_at_ms, role, classification, workflow_scene, tokens, cost_usd)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            entry.now_ms,
            entry.role.as_str(),
            entry.classification.as_header_value(),
            entry.scene.as_header_value(),
            tokens_i64,
            entry.actual_cost_usd.max(0.0),
        ],
    )
    .map_err(|err| EnterpriseError::Storage(format!("sqlite quota insert: {err}")))?;

    if entry.retention_window_ms > 0 {
        let prune_before = entry.now_ms.saturating_sub(entry.retention_window_ms);
        tx.execute(
            "DELETE FROM quota_usage_events WHERE created_at_ms <= ?1",
            params![prune_before],
        )
        .map_err(|err| EnterpriseError::Storage(format!("sqlite quota prune: {err}")))?;
    }
    tx.commit()
        .map_err(|err| EnterpriseError::Storage(format!("sqlite quota commit: {err}")))
}

impl QuotaBackend for SqliteQuotaBackend {
    fn query_rolling_usage<'a>(
        &'a self,
        role: &'a str,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        cutoff_ms: i64,
    ) -> BoxQuotaFuture<'a, (u64, f64)> {
        let conn = Arc::clone(&self.conn);
        let role_owned = role.to_string();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                query_sqlite_rolling_usage(&conn, &role_owned, classification, scene, cutoff_ms)
            })
            .await
            .map_err(|err| {
                EnterpriseError::Storage(format!("sqlite quota blocking task join failed: {err}"))
            })?
        })
    }

    fn record_usage(&self, entry: QuotaUsageEntry) -> BoxQuotaFuture<'_, ()> {
        let conn = Arc::clone(&self.conn);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || record_sqlite_usage(&conn, &entry))
                .await
                .map_err(|err| {
                    EnterpriseError::Storage(format!(
                        "sqlite quota blocking task join failed: {err}"
                    ))
                })?
        })
    }
}

/// Factory for local `SQLite` / in-memory [`QuotaLedger`] instances.
pub struct SqliteQuotaLedger;

impl SqliteQuotaLedger {
    pub fn open(sqlite_path: &Path, rules: Vec<QuotaRule>) -> Result<QuotaLedger, EnterpriseError> {
        if let Some(parent) = sqlite_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| {
                EnterpriseError::Storage(format!(
                    "failed to create sqlite quota directory '{}': {err}",
                    parent.display()
                ))
            })?;
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            EnterpriseError::Storage(format!(
                "failed to open sqlite quota db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        QuotaLedger::new(Arc::new(SqliteQuotaBackend::from_connection(conn)?), rules)
    }

    pub fn open_in_memory(rules: Vec<QuotaRule>) -> Result<QuotaLedger, EnterpriseError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            EnterpriseError::Storage(format!("failed to open in-memory sqlite quota db: {err}"))
        })?;
        QuotaLedger::new(Arc::new(SqliteQuotaBackend::from_connection(conn)?), rules)
    }
}
