use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gw_vault::SecretRedactor;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::GuardError;

const DEFAULT_FOLD_MAX_LINES: usize = 200;
const DEFAULT_FOLD_MAX_BYTES: usize = 16_384;
const DEFAULT_MAX_ARCHIVED_BLOBS: usize = 500;
const DEFAULT_MAX_ARCHIVED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INSPECT_LINES: usize = 400;

const ARCHIVED_LOGS_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS archived_logs (
    blob_id         TEXT PRIMARY KEY,
    workflow_run_id TEXT,
    created_at_ms   INTEGER NOT NULL,
    total_lines     INTEGER NOT NULL,
    total_bytes     INTEGER NOT NULL,
    content         TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_archived_logs_created_at
    ON archived_logs (created_at_ms ASC);
";

/// Thresholds and retention limits for `Tool Output Folding`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldingPolicy {
    #[serde(default = "default_fold_max_lines")]
    pub fold_max_lines: usize,
    #[serde(default = "default_fold_max_bytes")]
    pub fold_max_bytes: usize,
    #[serde(default = "default_max_archived_blobs")]
    pub max_archived_blobs: usize,
    #[serde(default = "default_max_archived_bytes")]
    pub max_archived_bytes: u64,
}

impl Default for FoldingPolicy {
    fn default() -> Self {
        Self {
            fold_max_lines: DEFAULT_FOLD_MAX_LINES,
            fold_max_bytes: DEFAULT_FOLD_MAX_BYTES,
            max_archived_blobs: DEFAULT_MAX_ARCHIVED_BLOBS,
            max_archived_bytes: DEFAULT_MAX_ARCHIVED_BYTES,
        }
    }
}

impl FoldingPolicy {
    fn validate(&self) -> Result<(), GuardError> {
        if self.fold_max_lines == 0 {
            return Err(GuardError::InvalidPolicy(
                "fold_max_lines must be >= 1".to_string(),
            ));
        }
        if self.fold_max_bytes == 0 {
            return Err(GuardError::InvalidPolicy(
                "fold_max_bytes must be >= 1".to_string(),
            ));
        }
        if self.max_archived_blobs == 0 {
            return Err(GuardError::InvalidPolicy(
                "max_archived_blobs must be >= 1".to_string(),
            ));
        }
        if self.max_archived_bytes == 0 {
            return Err(GuardError::InvalidPolicy(
                "max_archived_bytes must be >= 1".to_string(),
            ));
        }
        Ok(())
    }
}

const fn default_fold_max_lines() -> usize {
    DEFAULT_FOLD_MAX_LINES
}

const fn default_fold_max_bytes() -> usize {
    DEFAULT_FOLD_MAX_BYTES
}

const fn default_max_archived_blobs() -> usize {
    DEFAULT_MAX_ARCHIVED_BLOBS
}

const fn default_max_archived_bytes() -> u64 {
    DEFAULT_MAX_ARCHIVED_BYTES
}

/// Paged slice returned by [`LogArchiveStore::inspect_log`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivedLogPage {
    pub blob_id: String,
    pub workflow_run_id: Option<String>,
    pub created_at_ms: i64,
    pub total_lines: usize,
    pub total_bytes: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub lines: Vec<String>,
}

pub(crate) struct ArchivedBlobRecord {
    pub blob_id: String,
    pub total_lines: usize,
    pub total_bytes: usize,
    pub scrubbed_content: String,
}

/// Synchronous SQLite-backed store for `Tool Output Folding` (`archived_logs` table).
///
/// Async callers (Axum / MCP handlers) must wrap calls in `tokio::task::spawn_blocking`.
#[derive(Clone)]
pub struct LogArchiveStore {
    conn: Arc<Mutex<Connection>>,
    policy: FoldingPolicy,
}

impl std::fmt::Debug for LogArchiveStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogArchiveStore")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl LogArchiveStore {
    /// Opens or initializes the `archived_logs` SQLite store at `sqlite_path` with default [`FoldingPolicy`].
    pub fn open(sqlite_path: &Path) -> Result<Self, GuardError> {
        Self::open_with_policy(sqlite_path, FoldingPolicy::default())
    }

    /// Opens or initializes the `archived_logs` SQLite store at `sqlite_path` with custom [`FoldingPolicy`].
    pub fn open_with_policy(sqlite_path: &Path, policy: FoldingPolicy) -> Result<Self, GuardError> {
        policy.validate()?;
        if let Some(parent) = sqlite_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            GuardError::Storage(format!(
                "failed to open sqlite db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        configure_connection(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            policy,
        })
    }

    /// Opens an isolated in-memory `archived_logs` store with default [`FoldingPolicy`].
    pub fn open_in_memory() -> Result<Self, GuardError> {
        Self::open_in_memory_with_policy(FoldingPolicy::default())
    }

    /// Opens an isolated in-memory `archived_logs` store with custom [`FoldingPolicy`].
    pub fn open_in_memory_with_policy(policy: FoldingPolicy) -> Result<Self, GuardError> {
        policy.validate()?;
        let conn = Connection::open_in_memory().map_err(|err| {
            GuardError::Storage(format!("failed to open in-memory sqlite: {err}"))
        })?;
        configure_connection(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            policy,
        })
    }

    /// Returns the active [`FoldingPolicy`].
    #[must_use]
    pub const fn policy(&self) -> &FoldingPolicy {
        &self.policy
    }

    /// Reads a bounded 1-based line range (`1 <= start_line <= end_line`, `end_line - start_line < 400`)
    /// from `archived_logs`, scrubbing every returned line via `redactor`.
    pub fn inspect_log(
        &self,
        blob_id: &str,
        start_line: usize,
        end_line: usize,
        redactor: &SecretRedactor,
    ) -> Result<ArchivedLogPage, GuardError> {
        validate_inspect_range(start_line, end_line)?;

        let guard = self
            .conn
            .lock()
            .map_err(|_| GuardError::Storage("log archive mutex poisoned".to_string()))?;

        let row: Option<(Option<String>, i64, i64, i64, String)> = guard
            .query_row(
                "SELECT workflow_run_id, created_at_ms, total_lines, total_bytes, content
                 FROM archived_logs
                 WHERE blob_id = ?1",
                params![blob_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|err| GuardError::Storage(format!("inspect_log query failed: {err}")))?;

        let Some((workflow_run_id, created_at_ms, total_lines_raw, total_bytes_raw, content)) = row
        else {
            return Err(GuardError::NotFound(blob_id.to_string()));
        };

        let total_lines = usize::try_from(total_lines_raw.max(0)).unwrap_or(usize::MAX);
        let total_bytes = usize::try_from(total_bytes_raw.max(0)).unwrap_or(usize::MAX);

        let lines: Vec<String> = content
            .lines()
            .skip(start_line - 1)
            .take(end_line - start_line + 1)
            .map(|line| redactor.redact(line))
            .collect();

        let actual_end_line = if lines.is_empty() {
            total_lines.min(end_line)
        } else {
            start_line + lines.len() - 1
        };

        Ok(ArchivedLogPage {
            blob_id: blob_id.to_string(),
            workflow_run_id,
            created_at_ms,
            total_lines,
            total_bytes,
            start_line,
            end_line: actual_end_line,
            lines,
        })
    }

    /// Returns the number of blobs currently retained in `archived_logs`.
    pub fn blob_count(&self) -> Result<usize, GuardError> {
        let guard = self
            .conn
            .lock()
            .map_err(|_| GuardError::Storage("log archive mutex poisoned".to_string()))?;
        let count: i64 = guard
            .query_row("SELECT COUNT(*) FROM archived_logs", [], |r| r.get(0))
            .map_err(|err| GuardError::Storage(format!("blob_count query failed: {err}")))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    /// Returns the sum of `total_bytes` across all currently retained blobs in `archived_logs`.
    pub fn total_archived_bytes(&self) -> Result<u64, GuardError> {
        let guard = self
            .conn
            .lock()
            .map_err(|_| GuardError::Storage("log archive mutex poisoned".to_string()))?;
        let total: i64 = guard
            .query_row(
                "SELECT COALESCE(SUM(total_bytes), 0) FROM archived_logs",
                [],
                |r| r.get(0),
            )
            .map_err(|err| {
                GuardError::Storage(format!("total_archived_bytes query failed: {err}"))
            })?;
        Ok(u64::try_from(total.max(0)).unwrap_or(0))
    }

    pub(crate) fn archive_log(
        &self,
        workflow_run_id: Option<&str>,
        raw_content: &str,
        redactor: &SecretRedactor,
    ) -> Result<ArchivedBlobRecord, GuardError> {
        let scrubbed_content = redactor.redact(raw_content);
        let total_lines = scrubbed_content.lines().count();
        let total_bytes = scrubbed_content.len();
        let blob_id = format!("blob_{}", Uuid::new_v4().simple());
        let created_at_ms = unix_timestamp_ms();

        let total_lines_i64 = i64::try_from(total_lines).unwrap_or(i64::MAX);
        let total_bytes_i64 = i64::try_from(total_bytes).unwrap_or(i64::MAX);

        let mut guard = self
            .conn
            .lock()
            .map_err(|_| GuardError::Storage("log archive mutex poisoned".to_string()))?;

        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| GuardError::Storage(format!("begin transaction failed: {err}")))?;

        tx.execute(
            "INSERT INTO archived_logs (
                blob_id, workflow_run_id, created_at_ms, total_lines, total_bytes, content
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                &blob_id,
                workflow_run_id,
                created_at_ms,
                total_lines_i64,
                total_bytes_i64,
                &scrubbed_content
            ],
        )
        .map_err(|err| GuardError::Storage(format!("insert archived_log failed: {err}")))?;

        enforce_retention(&tx, &self.policy, &blob_id)?;

        tx.commit()
            .map_err(|err| GuardError::Storage(format!("commit archived_log failed: {err}")))?;

        Ok(ArchivedBlobRecord {
            blob_id,
            total_lines,
            total_bytes,
            scrubbed_content,
        })
    }
}

fn configure_connection(conn: &Connection) -> Result<(), GuardError> {
    // busy_timeout MUST precede journal_mode = WAL on shared SQLite DBs to avoid SQLITE_BUSY.
    conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
        .map_err(|err| GuardError::Storage(format!("sqlite pragma setup failed: {err}")))?;
    conn.execute_batch(ARCHIVED_LOGS_SCHEMA_SQL)
        .map_err(|err| GuardError::Storage(format!("archived_logs schema setup failed: {err}")))?;
    Ok(())
}

fn enforce_retention(
    tx: &rusqlite::Transaction<'_>,
    policy: &FoldingPolicy,
    newest_blob_id: &str,
) -> Result<(), GuardError> {
    let (mut count_i64, mut bytes_i64): (i64, i64) = tx
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(total_bytes), 0) FROM archived_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|err| GuardError::Storage(format!("retention count query failed: {err}")))?;

    let mut count = usize::try_from(count_i64.max(0)).unwrap_or(0);
    let mut total_bytes = u64::try_from(bytes_i64.max(0)).unwrap_or(0);

    while count > policy.max_archived_blobs || total_bytes > policy.max_archived_bytes {
        let victim: Option<(String, i64)> = tx
            .query_row(
                "SELECT blob_id, total_bytes
                 FROM archived_logs
                 WHERE blob_id != ?1
                 ORDER BY created_at_ms ASC, rowid ASC
                 LIMIT 1",
                params![newest_blob_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|err| GuardError::Storage(format!("retention victim query failed: {err}")))?;

        let Some((victim_id, victim_bytes_i64)) = victim else {
            break;
        };

        tx.execute(
            "DELETE FROM archived_logs WHERE blob_id = ?1",
            params![victim_id],
        )
        .map_err(|err| GuardError::Storage(format!("retention delete failed: {err}")))?;

        count_i64 = count_i64.saturating_sub(1);
        bytes_i64 = bytes_i64.saturating_sub(victim_bytes_i64.max(0));
        count = usize::try_from(count_i64.max(0)).unwrap_or(0);
        total_bytes = u64::try_from(bytes_i64.max(0)).unwrap_or(0);
    }

    Ok(())
}

fn validate_inspect_range(start_line: usize, end_line: usize) -> Result<(), GuardError> {
    if start_line == 0 {
        return Err(GuardError::InvalidRange {
            start_line,
            end_line,
            reason: "start_line must be >= 1".to_string(),
        });
    }
    if end_line < start_line {
        return Err(GuardError::InvalidRange {
            start_line,
            end_line,
            reason: "end_line must be >= start_line".to_string(),
        });
    }
    if end_line - start_line >= MAX_INSPECT_LINES {
        return Err(GuardError::InvalidRange {
            start_line,
            end_line,
            reason: format!("page size exceeds max {MAX_INSPECT_LINES} lines"),
        });
    }
    Ok(())
}

fn unix_timestamp_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    i64::try_from(millis).unwrap_or(i64::MAX)
}
