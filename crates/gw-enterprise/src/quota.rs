use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use gw_core::{ProjectClassification, WorkflowScene};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::error::EnterpriseError;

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

/// Rolling token and USD budget rule for `(role, classification, optional workflow_scene)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaRule {
    pub role: String,
    pub classification: ProjectClassification,
    pub scene: Option<WorkflowScene>,
    pub window_seconds: u64,
    pub max_tokens: u64,
    pub max_cost_usd: f64,
}

/// Single-shot post-completion usage record persisted by [`QuotaBackend::record_usage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaUsageEntry {
    pub role: String,
    pub classification: ProjectClassification,
    pub scene: WorkflowScene,
    pub actual_tokens: u64,
    pub actual_cost_usd: f64,
    pub now_ms: i64,
    pub retention_window_ms: i64,
}

/// Point-in-time usage snapshot for a configured [`QuotaRule`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaUsageStatus {
    pub role: String,
    pub classification: ProjectClassification,
    pub scene: Option<WorkflowScene>,
    pub window_seconds: u64,
    pub max_tokens: u64,
    pub used_tokens: u64,
    pub max_cost_usd: f64,
    pub used_cost_usd: f64,
}

pub type BoxQuotaFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, EnterpriseError>> + Send + 'a>>;

/// Pluggable persistence seam backing [`QuotaLedger`] (`SQLite`/in-memory and `Redis`).
pub trait QuotaBackend: Send + Sync {
    fn query_rolling_usage<'a>(
        &'a self,
        role: &'a str,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        cutoff_ms: i64,
    ) -> BoxQuotaFuture<'a, (u64, f64)>;

    fn record_usage(&self, entry: QuotaUsageEntry) -> BoxQuotaFuture<'_, ()>;
}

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

/// Decoupled single-shot 3D quota ledger (`(role, classification, workflow_scene)`).
#[derive(Clone)]
pub struct QuotaLedger {
    backend: Arc<dyn QuotaBackend>,
    rules: Arc<Vec<QuotaRule>>,
    max_window_ms: i64,
}

impl std::fmt::Debug for QuotaLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuotaLedger")
            .field("rules_count", &self.rules.len())
            .finish_non_exhaustive()
    }
}

impl QuotaLedger {
    pub fn new(
        backend: Arc<dyn QuotaBackend>,
        mut rules: Vec<QuotaRule>,
    ) -> Result<Self, EnterpriseError> {
        let mut max_window_secs = 0_u64;
        for rule in &mut rules {
            let trimmed_role = rule.role.trim();
            if trimmed_role.is_empty() {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule role must not be empty".to_string(),
                ));
            }
            if trimmed_role.len() != rule.role.len() {
                rule.role = trimmed_role.to_string();
            }
            if rule.window_seconds == 0 {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule window_seconds must be greater than 0".to_string(),
                ));
            }
            if !rule.max_cost_usd.is_finite() || rule.max_cost_usd < 0.0 {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule max_cost_usd must be finite and non-negative".to_string(),
                ));
            }
            max_window_secs = max_window_secs.max(rule.window_seconds);
        }
        Ok(Self {
            backend,
            rules: Arc::new(rules),
            max_window_ms: window_seconds_to_ms(max_window_secs),
        })
    }

    #[must_use]
    pub fn rules(&self) -> &[QuotaRule] {
        &self.rules
    }

    /// Pre-dispatch dry budget check (invoked once per HTTP request; never mutates usage).
    pub async fn check_budget(
        &self,
        role: &str,
        classification: ProjectClassification,
        scene: WorkflowScene,
        estimated_prompt_tokens: u64,
        now_ms: i64,
    ) -> Result<(), EnterpriseError> {
        let trimmed_role = role.trim();
        for rule in self.rules.iter() {
            if !((rule.role == trimmed_role || rule.role == "*")
                && rule.classification == classification
                && (rule.scene.is_none() || rule.scene == Some(scene)))
            {
                continue;
            }

            let cutoff_ms = now_ms.saturating_sub(window_seconds_to_ms(rule.window_seconds));
            let (used_tokens, used_cost_usd) = self
                .backend
                .query_rolling_usage(&rule.role, classification, rule.scene, cutoff_ms)
                .await?;

            let tokens_exceeded = used_tokens >= rule.max_tokens
                || used_tokens.saturating_add(estimated_prompt_tokens) > rule.max_tokens;
            let cost_exceeded = rule.max_cost_usd >= 0.0 && used_cost_usd >= rule.max_cost_usd;

            if tokens_exceeded || cost_exceeded {
                return Err(EnterpriseError::QuotaExceeded {
                    role: trimmed_role.to_string(),
                    classification,
                    scene: rule.scene,
                    window_seconds: rule.window_seconds,
                    used_tokens,
                    requested_tokens: estimated_prompt_tokens,
                    max_tokens: rule.max_tokens,
                    used_cost_usd,
                    max_cost_usd: rule.max_cost_usd,
                });
            }
        }
        Ok(())
    }

    /// Post-completion single-shot usage commit.
    pub async fn commit_usage(
        &self,
        role: &str,
        classification: ProjectClassification,
        scene: WorkflowScene,
        actual_tokens: u64,
        actual_cost_usd: f64,
        now_ms: i64,
    ) -> Result<(), EnterpriseError> {
        let trimmed_role = role.trim();
        if trimmed_role.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "cannot commit quota usage for empty role".to_string(),
            ));
        }
        let safe_cost = if actual_cost_usd.is_finite() && actual_cost_usd > 0.0 {
            actual_cost_usd
        } else {
            0.0
        };
        self.backend
            .record_usage(QuotaUsageEntry {
                role: trimmed_role.to_string(),
                classification,
                scene,
                actual_tokens,
                actual_cost_usd: safe_cost,
                now_ms,
                retention_window_ms: self.max_window_ms,
            })
            .await
    }

    /// Point-in-time rolling snapshot for all configured [`QuotaRule`]s.
    pub async fn snapshot(&self, now_ms: i64) -> Result<Vec<QuotaUsageStatus>, EnterpriseError> {
        let mut out = Vec::with_capacity(self.rules.len());
        for rule in self.rules.iter() {
            let cutoff_ms = now_ms.saturating_sub(window_seconds_to_ms(rule.window_seconds));
            let (used_tokens, used_cost_usd) = self
                .backend
                .query_rolling_usage(&rule.role, rule.classification, rule.scene, cutoff_ms)
                .await?;
            out.push(QuotaUsageStatus {
                role: rule.role.clone(),
                classification: rule.classification,
                scene: rule.scene,
                window_seconds: rule.window_seconds,
                max_tokens: rule.max_tokens,
                used_tokens,
                max_cost_usd: rule.max_cost_usd,
                used_cost_usd,
            });
        }
        Ok(out)
    }
}

fn window_seconds_to_ms(window_seconds: u64) -> i64 {
    i64::try_from(window_seconds)
        .unwrap_or(i64::MAX / 2_000)
        .saturating_mul(1_000)
}
