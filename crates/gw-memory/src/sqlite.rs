use std::path::Path;
use std::sync::{Arc, Mutex};

use gw_vault::SecretRedactor;
use rusqlite::{params, Connection, TransactionBehavior};

use crate::domain::{
    compose_memory_embedding_text, extract_unique_lexical_tokens, prepare_scrubbed_blackboard,
    prepare_scrubbed_memory, scrub_blackboard_entry, validate_embedding_vector, BlackboardEntry,
    BlackboardQuery, MemoryAnchorCandidate, MemoryBackend, MemoryFuture, MemoryRecord,
    MemorySearchQuery, MemoryStats, PostBlackboardInput, RecordMemoryInput, ScoredMemory,
};
use crate::embedder::{encode_f32_le_blob, EmbeddingProvider};
use crate::error::MemoryError;
use crate::sqlite_queries::{
    execute_sqlite_list_blackboard, execute_sqlite_search, execute_sqlite_upsert_memory,
    SQLITE_MEMORY_SCHEMA_SQL,
};

/// Personal-tier SQLite FTS5 + cosine hybrid memory store (`memory-and-classification-sluice.md` §3.1).
#[derive(Clone)]
pub struct SqliteMemoryStore {
    conn: Arc<Mutex<Connection>>,
    redactor: Arc<SecretRedactor>,
    embedder: Arc<dyn EmbeddingProvider>,
}

impl std::fmt::Debug for SqliteMemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMemoryStore")
            .field("embedding_dim", &self.embedder.dim())
            .finish_non_exhaustive()
    }
}

impl SqliteMemoryStore {
    pub fn open(
        path: &Path,
        redactor: Arc<SecretRedactor>,
        embedder: Arc<dyn EmbeddingProvider>,
    ) -> Result<Self, MemoryError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    MemoryError::Sqlite(format!("failed creating db directory: {err}"))
                })?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|err| MemoryError::Sqlite(format!("failed opening sqlite db: {err}")))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            redactor,
            embedder,
        })
    }

    pub fn open_in_memory(
        redactor: Arc<SecretRedactor>,
        embedder: Arc<dyn EmbeddingProvider>,
    ) -> Result<Self, MemoryError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            MemoryError::Sqlite(format!("failed opening in-memory sqlite: {err}"))
        })?;
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            redactor,
            embedder,
        })
    }

    /// Tokenizes arbitrary text (including Rust compiler errors and FTS5 punctuation) into a safe
    /// literal-quoted `OR` expression that never triggers SQLite FTS5 syntax errors.
    #[must_use]
    fn sanitize_fts5_query(raw_query: &str) -> Option<String> {
        let tokens = extract_unique_lexical_tokens(raw_query);
        if tokens.is_empty() {
            None
        } else {
            Some(
                tokens
                    .into_iter()
                    .map(|tok| format!("\"{tok}\""))
                    .collect::<Vec<_>>()
                    .join(" OR "),
            )
        }
    }

    fn init_connection(conn: &Connection) -> Result<(), MemoryError> {
        // Strictly execute PRAGMA busy_timeout = 5000 BEFORE PRAGMA journal_mode = WAL.
        conn.execute_batch("PRAGMA busy_timeout = 5000;")
            .map_err(|err| MemoryError::Sqlite(format!("failed setting busy_timeout: {err}")))?;
        conn.execute_batch("PRAGMA journal_mode = WAL;")
            .map_err(|err| MemoryError::Sqlite(format!("failed setting WAL mode: {err}")))?;
        conn.execute_batch(SQLITE_MEMORY_SCHEMA_SQL)
            .map_err(|err| MemoryError::Sqlite(format!("failed initializing schema: {err}")))?;
        Ok(())
    }

    async fn run_blocking<T, F>(&self, op: F) -> Result<T, MemoryError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, MemoryError> + Send + 'static,
    {
        let conn_arc = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn_arc
                .lock()
                .map_err(|err| MemoryError::Sqlite(format!("sqlite mutex poisoned: {err}")))?;
            op(&mut guard)
        })
        .await
        .map_err(|err| MemoryError::BackgroundTask(format!("sqlite blocking task failed: {err}")))?
    }
}

impl MemoryBackend for SqliteMemoryStore {
    fn record_memory(&self, input: RecordMemoryInput) -> MemoryFuture<'_, MemoryRecord> {
        Box::pin(async move {
            let mut record = prepare_scrubbed_memory(input, &self.redactor, self.embedder.dim())?;
            let embed_input = compose_memory_embedding_text(&record);
            let embedding = self.embedder.embed(&embed_input).await?;
            validate_embedding_vector(&embedding)?;
            record.embedding_dim = embedding.len();
            let dim_i64 = i64::try_from(record.embedding_dim)
                .map_err(|_| MemoryError::Validation("embedding_dim overflow".to_string()))?;
            let blob = encode_f32_le_blob(&embedding);
            let anchors_json = serde_json::to_string(&record.anchor_paths)
                .map_err(|err| MemoryError::Serialization(err.to_string()))?;
            let redactor = Arc::clone(&self.redactor);

            self.run_blocking(move |conn| {
                execute_sqlite_upsert_memory(conn, record, dim_i64, &blob, &anchors_json, &redactor)
            })
            .await
        })
    }

    fn search_memories(&self, query: MemorySearchQuery) -> MemoryFuture<'_, Vec<ScoredMemory>> {
        Box::pin(async move {
            if query.limit == 0 {
                return Ok(Vec::new());
            }
            let allowed = query.watermark.allowed_classifications();
            if allowed.is_empty() || query.kinds.as_ref().is_some_and(Vec::is_empty) {
                return Ok(Vec::new());
            }

            let trimmed_query = query.query.trim().to_string();
            let (query_vec, fts_expr) = if trimmed_query.is_empty() {
                (None, None)
            } else {
                let scrubbed_q = self.redactor.redact(&trimmed_query);
                let vec = self.embedder.embed(&scrubbed_q).await?;
                validate_embedding_vector(&vec)?;
                let expr = Self::sanitize_fts5_query(&scrubbed_q);
                (Some(vec), expr)
            };
            let redactor = Arc::clone(&self.redactor);

            self.run_blocking(move |conn| {
                execute_sqlite_search(
                    conn,
                    &query,
                    &allowed,
                    query_vec.as_deref(),
                    fts_expr.as_deref(),
                    &redactor,
                )
            })
            .await
        })
    }

    fn mark_stale_memories<'a>(
        &'a self,
        memory_ids: &'a [String],
        now_ms: i64,
    ) -> MemoryFuture<'a, u64> {
        let ids: Vec<String> = memory_ids.to_vec();
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(0);
            }
            self.run_blocking(move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| MemoryError::Sqlite(format!("begin stale tx: {err}")))?;
                let mut total_updated = 0_u64;
                for id in &ids {
                    let changed = tx
                        .execute(
                            "UPDATE memories SET stale = 1, updated_at_ms = ?1 WHERE id = ?2 AND stale = 0",
                            params![now_ms, id],
                        )
                        .map_err(|err| MemoryError::Sqlite(format!("mark stale: {err}")))?;
                    total_updated = total_updated.saturating_add(u64::try_from(changed).unwrap_or(0));
                }
                tx.commit()
                    .map_err(|err| MemoryError::Sqlite(format!("commit stale tx: {err}")))?;
                Ok(total_updated)
            })
            .await
        })
    }

    fn list_anchor_candidates(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async move {
            let redactor = Arc::clone(&self.redactor);
            self.run_blocking(move |conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, project_id, anchor_paths_json FROM memories WHERE stale = 0 ORDER BY updated_at_ms DESC",
                    )
                    .map_err(|err| MemoryError::Sqlite(format!("prepare anchor query: {err}")))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|err| MemoryError::Sqlite(format!("query anchors: {err}")))?;

                let mut out = Vec::new();
                for row in rows {
                    let (id, project_id, paths_json) =
                        row.map_err(|err| MemoryError::Sqlite(format!("read anchor row: {err}")))?;
                    let paths: Vec<String> = serde_json::from_str(&paths_json)
                        .map_err(|err| MemoryError::Serialization(err.to_string()))?;
                    if !paths.is_empty() {
                        out.push(MemoryAnchorCandidate {
                            id,
                            project_id,
                            anchor_paths: paths.into_iter().map(|p| redactor.redact(&p)).collect(),
                        });
                    }
                }
                Ok(out)
            })
            .await
        })
    }

    fn post_blackboard(&self, input: PostBlackboardInput) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async move {
            let entry = prepare_scrubbed_blackboard(input, &self.redactor)?;
            let paths_json = serde_json::to_string(&entry.affected_paths)
                .map_err(|err| MemoryError::Serialization(err.to_string()))?;
            let redactor = Arc::clone(&self.redactor);

            self.run_blocking(move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| MemoryError::Sqlite(format!("begin blackboard tx: {err}")))?;
                tx.execute(
                    "INSERT INTO blackboard_entries (
                        id, batch_id, worktree_id, branch_name, classification,
                        summary, affected_paths_json, archived, expires_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        batch_id = excluded.batch_id,
                        worktree_id = excluded.worktree_id,
                        branch_name = excluded.branch_name,
                        classification = excluded.classification,
                        summary = excluded.summary,
                        affected_paths_json = excluded.affected_paths_json,
                        archived = 0,
                        expires_at_ms = excluded.expires_at_ms,
                        created_at_ms = excluded.created_at_ms",
                    params![
                        entry.id,
                        entry.batch_id,
                        entry.worktree_id,
                        entry.branch_name,
                        entry.classification.as_header_value(),
                        entry.summary,
                        paths_json,
                        entry.expires_at_ms,
                        entry.created_at_ms,
                    ],
                )
                .map_err(|err| MemoryError::Sqlite(format!("insert blackboard: {err}")))?;
                tx.commit()
                    .map_err(|err| MemoryError::Sqlite(format!("commit blackboard tx: {err}")))?;
                Ok(scrub_blackboard_entry(entry, &redactor))
            })
            .await
        })
    }

    fn list_blackboard(&self, query: BlackboardQuery) -> MemoryFuture<'_, Vec<BlackboardEntry>> {
        Box::pin(async move {
            let allowed = query.watermark.allowed_classifications();
            if allowed.is_empty() {
                return Ok(Vec::new());
            }
            let redactor = Arc::clone(&self.redactor);
            self.run_blocking(move |conn| {
                execute_sqlite_list_blackboard(conn, &query, &allowed, &redactor)
            })
            .await
        })
    }

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
        completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, u64> {
        let branches: Vec<String> = completed_branches.to_vec();
        let worktrees: Vec<String> = completed_worktrees.to_vec();
        Box::pin(async move {
            self.run_blocking(move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| MemoryError::Sqlite(format!("begin prune tx: {err}")))?;
                let expired = tx
                    .execute(
                        "UPDATE blackboard_entries SET archived = 1 WHERE archived = 0 AND expires_at_ms <= ?1",
                        params![now_ms],
                    )
                    .map_err(|err| MemoryError::Sqlite(format!("prune expired blackboard: {err}")))?;
                let mut count = u64::try_from(expired).unwrap_or(0);
                for branch in &branches {
                    if branch.trim().is_empty() {
                        continue;
                    }
                    let archived = tx
                        .execute(
                            "UPDATE blackboard_entries SET archived = 1 WHERE archived = 0 AND branch_name = ?1",
                            params![branch.trim()],
                        )
                        .map_err(|err| MemoryError::Sqlite(format!("prune branch blackboard: {err}")))?;
                    count = count.saturating_add(u64::try_from(archived).unwrap_or(0));
                }
                for worktree in &worktrees {
                    if worktree.trim().is_empty() {
                        continue;
                    }
                    let archived = tx
                        .execute(
                            "UPDATE blackboard_entries SET archived = 1 WHERE archived = 0 AND worktree_id = ?1",
                            params![worktree.trim()],
                        )
                        .map_err(|err| MemoryError::Sqlite(format!("prune worktree blackboard: {err}")))?;
                    count = count.saturating_add(u64::try_from(archived).unwrap_or(0));
                }
                tx.commit()
                    .map_err(|err| MemoryError::Sqlite(format!("commit prune tx: {err}")))?;
                Ok(count)
            })
            .await
        })
    }

    fn stats(&self, now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async move {
            self.run_blocking(move |conn| {
                let (total_mems, active_mems): (i64, i64) = conn
                    .query_row(
                        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN stale = 0 THEN 1 ELSE 0 END), 0) FROM memories",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(|err| MemoryError::Sqlite(format!("stats memories: {err}")))?;
                let (total_bb, active_bb): (i64, i64) = conn
                    .query_row(
                        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN archived = 0 AND expires_at_ms > ?1 THEN 1 ELSE 0 END), 0) FROM blackboard_entries",
                        params![now_ms],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(|err| MemoryError::Sqlite(format!("stats blackboard: {err}")))?;

                Ok(MemoryStats::from_raw_counts(
                    (total_mems, active_mems),
                    (total_bb, active_bb),
                ))
            })
            .await
        })
    }
}
