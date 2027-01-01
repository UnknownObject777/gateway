use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::config::StorageConfig;
use crate::domain::{ActiveTier, ProjectClassification, RouteTrustLevel, WorkflowScene};
use crate::error::CoreError;
use crate::health::{TrackHealth, TrackHealthRegistry};

/// Default bounded capacity for non-blocking proxy telemetry ingestion.
pub const DEFAULT_TELEMETRY_CHANNEL_CAPACITY: usize = 1024;

/// Idempotent SQLite DDL for `telemetry_events` matching `core-ir-and-pipeline.md` §5.
pub const TELEMETRY_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS telemetry_events (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at_ms           INTEGER NOT NULL,
    workflow_run_id         TEXT,
    workflow_scene          TEXT NOT NULL,
    project_classification  TEXT NOT NULL,
    track_id                TEXT NOT NULL,
    route_trust_level       TEXT NOT NULL,
    active_tier             TEXT NOT NULL,
    model                   TEXT NOT NULL,
    status_code             INTEGER NOT NULL,
    prompt_tokens           INTEGER NOT NULL DEFAULT 0,
    completion_tokens       INTEGER NOT NULL DEFAULT 0,
    cached_tokens           INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens        INTEGER NOT NULL DEFAULT 0,
    usage_estimated         INTEGER NOT NULL DEFAULT 0,
    estimated_cost_usd      REAL NOT NULL DEFAULT 0.0,
    estimated_savings_usd   REAL NOT NULL DEFAULT 0.0,
    redactions_count        INTEGER NOT NULL DEFAULT 0,
    latency_ms              INTEGER NOT NULL DEFAULT 0,
    error_code              TEXT
);

CREATE INDEX IF NOT EXISTS idx_telemetry_created_at
    ON telemetry_events (created_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_telemetry_track_id
    ON telemetry_events (track_id, created_at_ms DESC);
";

/// Single request telemetry record queued via [`TelemetrySink::record_non_blocking`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub created_at_ms: i64,
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub project_classification: ProjectClassification,
    pub track_id: String,
    pub route_trust_level: RouteTrustLevel,
    pub active_tier: ActiveTier,
    pub model: String,
    pub status_code: u16,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
    pub usage_estimated: bool,
    pub estimated_cost_usd: f64,
    pub estimated_savings_usd: f64,
    pub redactions_count: u64,
    pub latency_ms: u64,
    pub error_code: Option<String>,
}

/// Aggregated telemetry and track health snapshot exposed by `/healthz`, `/console`, `gateway_health`, and `gw report`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub total_requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub estimated_cost_usd: f64,
    pub estimated_savings_usd: f64,
    pub redactions_count: u64,
    pub dropped_telemetry_events: u64,
    #[serde(default)]
    pub tracks: Vec<TrackHealth>,
}

#[derive(Debug, Default)]
struct RunningTotals {
    total_requests: u64,
    prompt_tokens: u64,
    completion_tokens: u64,
    cached_tokens: u64,
    estimated_cost_usd: f64,
    estimated_savings_usd: f64,
}

type EventObserver = Box<dyn FnMut(&TelemetryEvent) + Send>;

enum TelemetryCommand {
    Event(TelemetryEvent),
    Observe(EventObserver),
    Prune {
        days: Option<NonZeroU32>,
        max_rows: Option<NonZeroU32>,
        reply: oneshot::Sender<Result<usize, CoreError>>,
    },
    Flush(oneshot::Sender<()>),
    Shutdown,
}

struct TelemetrySinkInner {
    sender: Option<mpsc::Sender<TelemetryCommand>>,
    totals: RwLock<RunningTotals>,
    redactions_count: AtomicU64,
    dropped_events: AtomicU64,
    health_registry: Arc<TrackHealthRegistry>,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for TelemetrySinkInner {
    fn drop(&mut self) {
        if let Some(tx) = self.sender.as_ref() {
            let _ = tx.try_send(TelemetryCommand::Shutdown);
        }
        drop(self.sender.take());
        if let Ok(mut guard) = self.worker_handle.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

/// Non-blocking bounded telemetry pipeline backed by SQLite (`rusqlite` `bundled` + WAL).
#[derive(Clone)]
pub struct TelemetrySink {
    inner: Arc<TelemetrySinkInner>,
}

impl std::fmt::Debug for TelemetrySink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelemetrySink")
            .field(
                "dropped_telemetry_events",
                &self.inner.dropped_events.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl TelemetrySink {
    /// Opens (or initializes) a SQLite telemetry store at `sqlite_path` with default bounded capacity `1024`.
    pub fn open(
        sqlite_path: &Path,
        health_registry: Arc<TrackHealthRegistry>,
    ) -> Result<Self, CoreError> {
        Self::open_with_capacity(
            sqlite_path,
            health_registry,
            DEFAULT_TELEMETRY_CHANNEL_CAPACITY,
        )
    }

    /// Opens an isolated in-memory SQLite telemetry sink (primarily for fast unit tests).
    pub fn open_in_memory(health_registry: Arc<TrackHealthRegistry>) -> Result<Self, CoreError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            CoreError::Telemetry(format!("failed to open in-memory sqlite: {err}"))
        })?;
        Self::from_connection(conn, health_registry, DEFAULT_TELEMETRY_CHANNEL_CAPACITY)
    }

    /// Opens a SQLite telemetry store with an explicit bounded channel capacity.
    pub fn open_with_capacity(
        sqlite_path: &Path,
        health_registry: Arc<TrackHealthRegistry>,
        capacity: usize,
    ) -> Result<Self, CoreError> {
        if let Some(parent) = sqlite_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    CoreError::Telemetry(format!(
                        "failed to create sqlite directory '{}': {err}",
                        parent.display()
                    ))
                })?;
            }
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            CoreError::Telemetry(format!(
                "failed to open sqlite db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        Self::from_connection(conn, health_registry, capacity)
    }

    /// Reads an aggregate [`TelemetrySnapshot`] directly from an existing SQLite database file,
    /// returning a safe zeroed snapshot if the file does not exist yet (for `gw report`).
    pub fn read_snapshot_from_db(sqlite_path: &Path) -> Result<TelemetrySnapshot, CoreError> {
        if !sqlite_path.exists() {
            return Ok(TelemetrySnapshot::default());
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            CoreError::Telemetry(format!(
                "failed to open sqlite db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        configure_connection(&conn)?;
        query_snapshot_from_conn(&conn, 0, Vec::new())
    }

    fn from_connection(
        conn: Connection,
        health_registry: Arc<TrackHealthRegistry>,
        capacity: usize,
    ) -> Result<Self, CoreError> {
        configure_connection(&conn)?;
        let initial_snapshot = query_snapshot_from_conn(&conn, 0, Vec::new())?;
        let initial_totals = RunningTotals {
            total_requests: initial_snapshot.total_requests,
            prompt_tokens: initial_snapshot.prompt_tokens,
            completion_tokens: initial_snapshot.completion_tokens,
            cached_tokens: initial_snapshot.cached_tokens,
            estimated_cost_usd: initial_snapshot.estimated_cost_usd,
            estimated_savings_usd: initial_snapshot.estimated_savings_usd,
        };
        let initial_redactions = initial_snapshot.redactions_count;

        let (sender, receiver) = mpsc::channel(capacity.max(1));
        let worker_handle = std::thread::Builder::new()
            .name("gw-telemetry-writer".to_string())
            .spawn(move || run_writer_loop(conn, receiver))
            .map_err(|err| {
                CoreError::Telemetry(format!("failed to spawn telemetry writer thread: {err}"))
            })?;

        Ok(Self {
            inner: Arc::new(TelemetrySinkInner {
                sender: Some(sender),
                totals: RwLock::new(initial_totals),
                redactions_count: AtomicU64::new(initial_redactions),
                dropped_events: AtomicU64::new(0),
                health_registry,
                worker_handle: Mutex::new(Some(worker_handle)),
            }),
        })
    }

    /// Enqueues a telemetry event using non-blocking `try_send`.
    /// If the bounded channel is full, increments `dropped_telemetry_events` and logs a warning.
    pub fn record_non_blocking(&self, event: TelemetryEvent) {
        let prompt = event.prompt_tokens;
        let completion = event.completion_tokens;
        let cached = event.cached_tokens;
        let cost = event.estimated_cost_usd;
        let savings = event.estimated_savings_usd;
        let redactions = event.redactions_count;

        let send_ok = if let Some(tx) = self.inner.sender.as_ref() {
            match tx.try_send(TelemetryCommand::Event(event)) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(_) | mpsc::error::TrySendError::Closed(_)) => {
                    false
                }
            }
        } else {
            false
        };

        if send_ok {
            if let Ok(mut totals) = self.inner.totals.write() {
                totals.total_requests += 1;
                totals.prompt_tokens += prompt;
                totals.completion_tokens += completion;
                totals.cached_tokens += cached;
                totals.estimated_cost_usd += cost;
                totals.estimated_savings_usd += savings;
            }
            if redactions > 0 {
                self.inner
                    .redactions_count
                    .fetch_add(redactions, Ordering::Relaxed);
            }
        } else {
            let dropped = self.inner.dropped_events.fetch_add(1, Ordering::Relaxed) + 1;
            tracing::warn!(
                dropped_telemetry_events = dropped,
                "telemetry channel full or closed; dropping event to keep hot path non-blocking"
            );
        }
    }

    /// Increments the global redaction counter (for non-request scrub paths such as `/healthz` or `/mcp`).
    pub fn increment_redactions(&self, delta: u64) {
        if delta > 0 {
            self.inner
                .redactions_count
                .fetch_add(delta, Ordering::Relaxed);
        }
    }

    /// Returns a point-in-time telemetry and track-health snapshot.
    #[must_use]
    pub fn snapshot(&self) -> TelemetrySnapshot {
        let totals = self.inner.totals.read().map_or_default(|g| {
            (
                g.total_requests,
                g.prompt_tokens,
                g.completion_tokens,
                g.cached_tokens,
                g.estimated_cost_usd,
                g.estimated_savings_usd,
            )
        });

        TelemetrySnapshot {
            total_requests: totals.0,
            prompt_tokens: totals.1,
            completion_tokens: totals.2,
            cached_tokens: totals.3,
            estimated_cost_usd: totals.4,
            estimated_savings_usd: totals.5,
            redactions_count: self.inner.redactions_count.load(Ordering::Relaxed),
            dropped_telemetry_events: self.inner.dropped_events.load(Ordering::Relaxed),
            tracks: self.inner.health_registry.snapshot(),
        }
    }

    async fn send_control(&self, command: TelemetryCommand) -> Result<(), CoreError> {
        let sender =
            self.inner.sender.as_ref().ok_or_else(|| {
                CoreError::Telemetry("telemetry writer channel closed".to_string())
            })?;
        sender
            .send(command)
            .await
            .map_err(|_| CoreError::Telemetry("telemetry writer channel closed".to_string()))
    }

    /// Observe subsequent events on the writer thread, never on a proxy task.
    pub async fn set_observer(
        &self,
        observer: impl FnMut(&TelemetryEvent) + Send + 'static,
    ) -> Result<(), CoreError> {
        self.send_control(TelemetryCommand::Observe(Box::new(observer)))
            .await
    }

    /// Prune previously queued events on the writer thread. Live counters are cumulative.
    pub async fn prune_old_events(&self, storage: &StorageConfig) -> Result<usize, CoreError> {
        if storage.retention_days.is_none() && storage.max_rows.is_none() {
            return Ok(0);
        }
        let (reply, result) = oneshot::channel();
        self.send_control(TelemetryCommand::Prune {
            days: storage.retention_days,
            max_rows: storage.max_rows,
            reply,
        })
        .await?;
        result
            .await
            .map_err(|_| CoreError::Telemetry("telemetry prune interrupted".to_string()))?
    }

    /// Flushes all currently queued events to SQLite (used on graceful shutdown and tests).
    pub async fn flush(&self) -> Result<(), CoreError> {
        let (tx, rx) = oneshot::channel();
        self.send_control(TelemetryCommand::Flush(tx)).await?;
        rx.await
            .map_err(|_| CoreError::Telemetry("telemetry flush interrupted".to_string()))
    }
}

fn configure_connection(conn: &Connection) -> Result<(), CoreError> {
    // busy_timeout MUST precede journal_mode = WAL on shared SQLite DBs to avoid SQLITE_BUSY.
    conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
        .map_err(|err| CoreError::Telemetry(format!("sqlite pragma setup failed: {err}")))?;
    conn.execute_batch(TELEMETRY_SCHEMA_SQL)
        .map_err(|err| CoreError::Telemetry(format!("sqlite schema setup failed: {err}")))?;
    Ok(())
}

fn query_snapshot_from_conn(
    conn: &Connection,
    dropped_telemetry_events: u64,
    tracks: Vec<TrackHealth>,
) -> Result<TelemetrySnapshot, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                COUNT(*),
                COALESCE(SUM(prompt_tokens), 0),
                COALESCE(SUM(completion_tokens), 0),
                COALESCE(SUM(cached_tokens), 0),
                COALESCE(SUM(estimated_cost_usd), 0.0),
                COALESCE(SUM(estimated_savings_usd), 0.0),
                COALESCE(SUM(redactions_count), 0)
             FROM telemetry_events",
        )
        .map_err(|err| {
            CoreError::Telemetry(format!("sqlite snapshot query prepare failed: {err}"))
        })?;

    stmt.query_row([], |row| {
        Ok(TelemetrySnapshot {
            total_requests: u64::try_from(row.get::<_, i64>(0)?.max(0)).unwrap_or(0),
            prompt_tokens: u64::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
            completion_tokens: u64::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
            cached_tokens: u64::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0),
            estimated_cost_usd: row.get::<_, f64>(4)?,
            estimated_savings_usd: row.get::<_, f64>(5)?,
            redactions_count: u64::try_from(row.get::<_, i64>(6)?.max(0)).unwrap_or(0),
            dropped_telemetry_events,
            tracks,
        })
    })
    .map_err(|err| CoreError::Telemetry(format!("sqlite snapshot query failed: {err}")))
}

fn run_writer_loop(mut conn: Connection, mut receiver: mpsc::Receiver<TelemetryCommand>) {
    let mut batch = Vec::with_capacity(64);
    let mut observer: Option<EventObserver> = None;
    while let Some(first) = receiver.blocking_recv() {
        // Control commands are barriers: persist only the events preceding them.
        let mut next = Some(first);
        while let Some(TelemetryCommand::Event(event)) = next {
            batch.push(event);
            next = if batch.len() < 64 {
                receiver.try_recv().ok()
            } else {
                None
            };
        }

        if !batch.is_empty() {
            if let Some(ref mut observe) = observer {
                for event in &batch {
                    observe(event);
                }
            }
            if let Err(err) = persist_batch(&mut conn, &batch) {
                tracing::error!(error = %err, count = batch.len(), "failed to persist telemetry batch");
            }
            batch.clear();
        }

        match next {
            Some(TelemetryCommand::Observe(callback)) => observer = Some(callback),
            Some(TelemetryCommand::Prune {
                days,
                max_rows,
                reply,
            }) => {
                let result = prune(&mut conn, days, max_rows)
                    .map_err(|err| CoreError::Telemetry(format!("telemetry prune failed: {err}")));
                let _ = reply.send(result);
            }
            Some(TelemetryCommand::Flush(waiter)) => {
                let _ = waiter.send(());
            }
            Some(TelemetryCommand::Shutdown) => break,
            _ => {}
        }
    }
}

fn prune(
    conn: &mut Connection,
    days: Option<NonZeroU32>,
    max_rows: Option<NonZeroU32>,
) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    let mut removed = 0;
    if let Some(days) = days {
        removed += tx.execute(
            "DELETE FROM telemetry_events WHERE created_at_ms < unixepoch() * 1000 - ?1 * 86400000",
            [days.get()],
        )?;
    }
    if let Some(rows) = max_rows {
        removed += tx.execute(
            "DELETE FROM telemetry_events WHERE id IN (
                SELECT id FROM telemetry_events ORDER BY created_at_ms DESC, id DESC LIMIT -1 OFFSET ?1
             )",
            [rows.get()],
        )?;
    }
    tx.commit()?;
    Ok(removed)
}

fn persist_batch(conn: &mut Connection, events: &[TelemetryEvent]) -> Result<(), rusqlite::Error> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO telemetry_events (
                created_at_ms, workflow_run_id, workflow_scene, project_classification,
                track_id, route_trust_level, active_tier, model, status_code,
                prompt_tokens, completion_tokens, cached_tokens, reasoning_tokens,
                usage_estimated, estimated_cost_usd, estimated_savings_usd,
                redactions_count, latency_ms, error_code
             ) VALUES (
                ?1, ?2, ?3, ?4,
                ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15, ?16,
                ?17, ?18, ?19
             )",
        )?;
        for ev in events {
            stmt.execute(params![
                ev.created_at_ms,
                ev.workflow_run_id.as_deref(),
                ev.workflow_scene.as_header_value(),
                ev.project_classification.as_header_value(),
                ev.track_id,
                ev.route_trust_level.as_header_value(),
                ev.active_tier.as_header_value(),
                ev.model,
                i64::from(ev.status_code),
                i64::try_from(ev.prompt_tokens).unwrap_or(i64::MAX),
                i64::try_from(ev.completion_tokens).unwrap_or(i64::MAX),
                i64::try_from(ev.cached_tokens).unwrap_or(i64::MAX),
                i64::try_from(ev.reasoning_tokens).unwrap_or(i64::MAX),
                i64::from(ev.usage_estimated),
                ev.estimated_cost_usd,
                ev.estimated_savings_usd,
                i64::try_from(ev.redactions_count).unwrap_or(i64::MAX),
                i64::try_from(ev.latency_ms).unwrap_or(i64::MAX),
                ev.error_code.as_deref(),
            ])?;
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_blocking_try_send_increments_dropped_counter_when_channel_is_full() {
        let (sender, _held_receiver) = mpsc::channel(2);
        let sink = TelemetrySink {
            inner: Arc::new(TelemetrySinkInner {
                sender: Some(sender),
                totals: RwLock::new(RunningTotals::default()),
                redactions_count: AtomicU64::new(0),
                dropped_events: AtomicU64::new(0),
                health_registry: Arc::new(TrackHealthRegistry::default()),
                worker_handle: Mutex::new(None),
            }),
        };

        let sample_event = TelemetryEvent {
            created_at_ms: 1_700_000_000_001,
            workflow_run_id: None,
            workflow_scene: WorkflowScene::Ask,
            project_classification: ProjectClassification::InternalL2,
            track_id: "nvidia_nim".to_string(),
            route_trust_level: RouteTrustLevel::Verified3rd,
            active_tier: ActiveTier::FlagshipMinimal,
            model: "deepseek-ai/deepseek-v3.2".to_string(),
            status_code: 200,
            prompt_tokens: 10,
            completion_tokens: 5,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: 0,
            latency_ms: 12,
            error_code: None,
        };

        for _ in 0..5 {
            sink.record_non_blocking(sample_event.clone());
        }

        let snap = sink.snapshot();
        assert_eq!(snap.total_requests, 2);
        assert_eq!(snap.dropped_telemetry_events, 3);
    }

    #[test]
    fn dropping_full_capacity_telemetry_sink_drains_without_deadlock() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db_path = dir.path().join("telemetry_drop_drain.db");
        let registry = Arc::new(TrackHealthRegistry::new(["nvidia_nim".to_string()]));
        let capacity = 4;
        let sink = TelemetrySink::open_with_capacity(&db_path, registry, capacity)
            .expect("open telemetry sink with small capacity");

        let sample_event = TelemetryEvent {
            created_at_ms: 1_700_000_000_123,
            workflow_run_id: Some("wf_drop_drain".to_string()),
            workflow_scene: WorkflowScene::Ask,
            project_classification: ProjectClassification::InternalL2,
            track_id: "nvidia_nim".to_string(),
            route_trust_level: RouteTrustLevel::Verified3rd,
            active_tier: ActiveTier::FlagshipMinimal,
            model: "deepseek-ai/deepseek-v3.2".to_string(),
            status_code: 200,
            prompt_tokens: 15,
            completion_tokens: 7,
            cached_tokens: 3,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.000_01,
            estimated_savings_usd: 0.0,
            redactions_count: 1,
            latency_ms: 20,
            error_code: None,
        };

        for _ in 0..capacity {
            sink.record_non_blocking(sample_event.clone());
        }
        let accepted = sink.snapshot().total_requests;
        assert!(accepted >= 1);

        // Drop on a separate thread with a hard timeout guard so a deadlock fails fast instead of hanging CI.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(sink);
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("TelemetrySink::drop deadlocked when bounded channel was full");

        let persisted = TelemetrySink::read_snapshot_from_db(&db_path).expect("read persisted db");
        assert_eq!(persisted.total_requests, accepted);
        assert_eq!(persisted.prompt_tokens, accepted * 15);
        assert_eq!(persisted.completion_tokens, accepted * 7);
        assert_eq!(persisted.cached_tokens, accepted * 3);
        assert_eq!(persisted.redactions_count, accepted);
    }
}
