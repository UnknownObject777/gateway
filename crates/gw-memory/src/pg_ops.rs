use std::collections::HashSet;
use std::sync::Arc;

use gw_core::WorkflowScene;
use gw_vault::SecretRedactor;
use tokio_postgres::{Client, NoTls};

use crate::domain::{
    BlackboardEntry, BlackboardQuery, MemoryAnchorCandidate, MemoryFuture, MemoryRecord,
    MemoryStats, ScoredMemory,
};
use crate::error::MemoryError;
use crate::pg_sql::{
    decode_pg_blackboard, decode_pg_scored_memory, pg_try_get, PgSearchParams,
    PG_CHRONOLOGICAL_SEARCH_SQL, PG_HYBRID_SEARCH_SQL, POSTGRES_MEMORY_SCHEMA_SQL,
};

pub(crate) trait PgBackendOps: Send + Sync {
    fn upsert_memory(
        &self,
        record: MemoryRecord,
        vector_literal: String,
    ) -> MemoryFuture<'_, MemoryRecord>;

    fn search_memories(&self, params: PgSearchParams) -> MemoryFuture<'_, Vec<ScoredMemory>>;

    fn mark_stale<'a>(&'a self, memory_ids: &'a [String], now_ms: i64) -> MemoryFuture<'a, u64>;

    fn list_anchors(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>>;

    fn upsert_blackboard(&self, entry: BlackboardEntry) -> MemoryFuture<'_, BlackboardEntry>;

    fn fetch_active_batch_blackboard<'a>(
        &'a self,
        batch_id: &'a str,
        now_ms: i64,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>>;

    fn query_blackboard<'a>(
        &'a self,
        query: &'a BlackboardQuery,
        allowed_classifications: Vec<String>,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>>;

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
        completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, (u64, Vec<String>)>;

    fn stats(&self, now_ms: i64) -> MemoryFuture<'_, MemoryStats>;
}

pub(crate) struct TokioPostgresOps {
    client: Client,
    redactor: Arc<SecretRedactor>,
}

impl TokioPostgresOps {
    pub async fn connect(pg_dsn: &str, redactor: Arc<SecretRedactor>) -> Result<Self, MemoryError> {
        let (client, connection) = tokio_postgres::connect(pg_dsn, NoTls)
            .await
            .map_err(|err| {
                let scrubbed = redactor.redact(&err.to_string());
                MemoryError::Postgres(format!("postgres connect failed: {scrubbed}"))
            })?;
        let bg_redactor = Arc::clone(&redactor);
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                let scrubbed = bg_redactor.redact(&err.to_string());
                tracing::warn!(
                    error = %scrubbed,
                    "tokio-postgres background connection terminated"
                );
            }
        });
        client
            .batch_execute(POSTGRES_MEMORY_SCHEMA_SQL)
            .await
            .map_err(|err| {
                let scrubbed = redactor.redact(&err.to_string());
                MemoryError::Postgres(format!("postgres schema init failed: {scrubbed}"))
            })?;
        Ok(Self { client, redactor })
    }

    fn pg_err(&self, context: &str, err: &tokio_postgres::Error) -> MemoryError {
        let scrubbed = self.redactor.redact(&err.to_string());
        MemoryError::Postgres(format!("{context}: {scrubbed}"))
    }
}

impl PgBackendOps for TokioPostgresOps {
    fn upsert_memory(
        &self,
        mut record: MemoryRecord,
        vector_literal: String,
    ) -> MemoryFuture<'_, MemoryRecord> {
        Box::pin(async move {
            let dim_i32 = i32::try_from(record.embedding_dim)
                .map_err(|_| MemoryError::Validation("embedding_dim overflow".to_string()))?;
            let anchors_val = serde_json::to_value(&record.anchor_paths)
                .map_err(|err| MemoryError::Serialization(err.to_string()))?;
            let cls_str = record.classification.as_header_value();
            let kind_str = record.kind.as_str();
            let scene_str = record.scene.map(WorkflowScene::as_header_value);

            let row = self
                .client
                .query_one(
                    "INSERT INTO memories (
                        id, project_id, classification, kind, scene, title,
                        trigger_condition, error_pattern, recommended_fix,
                        negative_snippet, positive_snippet, anchor_paths_json,
                        stale, embedding_dim, embedding, created_at_ms, updated_at_ms
                     ) VALUES (
                        $1, $2, $3, $4, $5, $6,
                        $7, $8, $9,
                        $10, $11, $12,
                        FALSE, $13, $14::text::vector, $15, $16
                     )
                     ON CONFLICT (id) DO UPDATE SET
                        project_id = EXCLUDED.project_id,
                        classification = EXCLUDED.classification,
                        kind = EXCLUDED.kind,
                        scene = EXCLUDED.scene,
                        title = EXCLUDED.title,
                        trigger_condition = EXCLUDED.trigger_condition,
                        error_pattern = EXCLUDED.error_pattern,
                        recommended_fix = EXCLUDED.recommended_fix,
                        negative_snippet = EXCLUDED.negative_snippet,
                        positive_snippet = EXCLUDED.positive_snippet,
                        anchor_paths_json = EXCLUDED.anchor_paths_json,
                        stale = FALSE,
                        embedding_dim = EXCLUDED.embedding_dim,
                        embedding = EXCLUDED.embedding,
                        updated_at_ms = EXCLUDED.updated_at_ms
                     RETURNING created_at_ms",
                    &[
                        &record.id,
                        &record.project_id,
                        &cls_str,
                        &kind_str,
                        &scene_str,
                        &record.title,
                        &record.trigger_condition,
                        &record.error_pattern,
                        &record.recommended_fix,
                        &record.negative_snippet,
                        &record.positive_snippet,
                        &anchors_val,
                        &dim_i32,
                        &vector_literal,
                        &record.created_at_ms,
                        &record.updated_at_ms,
                    ],
                )
                .await
                .map_err(|err| self.pg_err("upsert memory failed", &err))?;
            record.created_at_ms = pg_try_get(&row, 0, "created_at_ms", &self.redactor)?;
            Ok(record)
        })
    }

    fn search_memories(&self, params: PgSearchParams) -> MemoryFuture<'_, Vec<ScoredMemory>> {
        Box::pin(async move {
            let rows = if let (Some(dim), Some(vec_lit)) =
                (params.query_dim, params.vector_literal.as_ref())
            {
                self.client
                    .query(
                        PG_HYBRID_SEARCH_SQL,
                        &[
                            &params.allowed_classifications,
                            &dim,
                            vec_lit,
                            &params.tsquery,
                            &params.project_id,
                            &params.include_stale,
                            &params.kinds,
                            &params.scene,
                            &params.limit,
                        ],
                    )
                    .await
                    .map_err(|err| self.pg_err("hybrid search failed", &err))?
            } else {
                self.client
                    .query(
                        PG_CHRONOLOGICAL_SEARCH_SQL,
                        &[
                            &params.allowed_classifications,
                            &params.project_id,
                            &params.include_stale,
                            &params.kinds,
                            &params.scene,
                            &params.limit,
                        ],
                    )
                    .await
                    .map_err(|err| self.pg_err("chronological search failed", &err))?
            };

            let is_hybrid = params.query_dim.is_some();
            rows.iter()
                .map(|row| decode_pg_scored_memory(row, is_hybrid, &self.redactor))
                .collect()
        })
    }

    fn mark_stale<'a>(&'a self, memory_ids: &'a [String], now_ms: i64) -> MemoryFuture<'a, u64> {
        let ids: Vec<String> = memory_ids.to_vec();
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(0);
            }
            self.client
                .execute(
                    "UPDATE memories SET stale = TRUE, updated_at_ms = $1 WHERE id = ANY($2::text[]) AND NOT stale",
                    &[&now_ms, &ids],
                )
                .await
                .map_err(|err| self.pg_err("mark stale failed", &err))
        })
    }

    fn list_anchors(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async move {
            let rows = self
                .client
                .query(
                    "SELECT id, project_id, anchor_paths_json FROM memories WHERE NOT stale ORDER BY updated_at_ms DESC",
                    &[],
                )
                .await
                .map_err(|err| self.pg_err("list anchors failed", &err))?;
            let mut out = Vec::new();
            for row in &rows {
                let paths_val: serde_json::Value =
                    pg_try_get(row, 2, "anchor_paths_json", &self.redactor)?;
                let paths: Vec<String> = serde_json::from_value(paths_val).map_err(|err| {
                    MemoryError::Serialization(self.redactor.redact(&err.to_string()))
                })?;
                if !paths.is_empty() {
                    out.push(MemoryAnchorCandidate {
                        id: pg_try_get(row, 0, "id", &self.redactor)?,
                        project_id: pg_try_get(row, 1, "project_id", &self.redactor)?,
                        anchor_paths: paths,
                    });
                }
            }
            Ok(out)
        })
    }

    fn upsert_blackboard(&self, entry: BlackboardEntry) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async move {
            let cls_str = entry.classification.as_header_value();
            let paths_val = serde_json::to_value(&entry.affected_paths).map_err(|err| {
                MemoryError::Serialization(self.redactor.redact(&err.to_string()))
            })?;
            self.client
                .execute(
                    "INSERT INTO blackboard_entries (
                        id, batch_id, worktree_id, branch_name, classification,
                        summary, affected_paths_json, archived, expires_at_ms, created_at_ms
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7, FALSE, $8, $9)
                     ON CONFLICT (id) DO UPDATE SET
                        batch_id = EXCLUDED.batch_id,
                        worktree_id = EXCLUDED.worktree_id,
                        branch_name = EXCLUDED.branch_name,
                        classification = EXCLUDED.classification,
                        summary = EXCLUDED.summary,
                        affected_paths_json = EXCLUDED.affected_paths_json,
                        archived = FALSE,
                        expires_at_ms = EXCLUDED.expires_at_ms,
                        created_at_ms = EXCLUDED.created_at_ms",
                    &[
                        &entry.id,
                        &entry.batch_id,
                        &entry.worktree_id,
                        &entry.branch_name,
                        &cls_str,
                        &entry.summary,
                        &paths_val,
                        &entry.expires_at_ms,
                        &entry.created_at_ms,
                    ],
                )
                .await
                .map_err(|err| self.pg_err("upsert blackboard failed", &err))?;
            Ok(entry)
        })
    }

    fn fetch_active_batch_blackboard<'a>(
        &'a self,
        batch_id: &'a str,
        now_ms: i64,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async move {
            let rows = self
                .client
                .query(
                    "SELECT id, batch_id, worktree_id, branch_name, classification,
                            summary, affected_paths_json, archived, expires_at_ms, created_at_ms
                     FROM blackboard_entries
                     WHERE batch_id = $1 AND NOT archived AND expires_at_ms > $2
                     ORDER BY created_at_ms DESC, id ASC",
                    &[&batch_id, &now_ms],
                )
                .await
                .map_err(|err| self.pg_err("fetch batch blackboard failed", &err))?;
            rows.iter()
                .map(|row| decode_pg_blackboard(row, &self.redactor))
                .collect()
        })
    }

    fn query_blackboard<'a>(
        &'a self,
        query: &'a BlackboardQuery,
        allowed_classifications: Vec<String>,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async move {
            let rows = self
                .client
                .query(
                    "SELECT id, batch_id, worktree_id, branch_name, classification,
                            summary, affected_paths_json, archived, expires_at_ms, created_at_ms
                     FROM blackboard_entries
                     WHERE classification = ANY($1::text[])
                       AND ($2::text IS NULL OR batch_id = $2)
                       AND ($3::text IS NULL OR worktree_id != $3)
                       AND ($4::bool OR (NOT archived AND expires_at_ms > $5))
                     ORDER BY created_at_ms DESC, id ASC",
                    &[
                        &allowed_classifications,
                        &query.batch_id,
                        &query.exclude_worktree_id,
                        &query.include_archived,
                        &query.now_ms,
                    ],
                )
                .await
                .map_err(|err| self.pg_err("query blackboard failed", &err))?;
            rows.iter()
                .map(|row| decode_pg_blackboard(row, &self.redactor))
                .collect()
        })
    }

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
        completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, (u64, Vec<String>)> {
        let branches: Vec<String> = completed_branches
            .iter()
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .collect();
        let worktrees: Vec<String> = completed_worktrees
            .iter()
            .map(|w| w.trim().to_string())
            .filter(|w| !w.is_empty())
            .collect();
        Box::pin(async move {
            let rows = self
                .client
                .query(
                    "UPDATE blackboard_entries
                     SET archived = TRUE
                     WHERE NOT archived
                       AND (expires_at_ms <= $1 OR branch_name = ANY($2::text[]) OR worktree_id = ANY($3::text[]))
                     RETURNING batch_id",
                    &[&now_ms, &branches, &worktrees],
                )
                .await
                .map_err(|err| self.pg_err("prune blackboard failed", &err))?;
            let count = u64::try_from(rows.len()).unwrap_or(0);
            let mut batches = HashSet::new();
            for row in &rows {
                let bid: String = pg_try_get(row, 0, "batch_id", &self.redactor)?;
                batches.insert(bid);
            }
            Ok((count, batches.into_iter().collect()))
        })
    }

    fn stats(&self, now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async move {
            let mem_row = self
                .client
                .query_one(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN NOT stale THEN 1 ELSE 0 END), 0) FROM memories",
                    &[],
                )
                .await
                .map_err(|err| self.pg_err("stats memories failed", &err))?;
            let bb_row = self
                .client
                .query_one(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN NOT archived AND expires_at_ms > $1 THEN 1 ELSE 0 END), 0) FROM blackboard_entries",
                    &[&now_ms],
                )
                .await
                .map_err(|err| self.pg_err("stats blackboard failed", &err))?;

            let total_mems: i64 = pg_try_get(&mem_row, 0, "total_memories", &self.redactor)?;
            let active_mems: i64 = pg_try_get(&mem_row, 1, "active_memories", &self.redactor)?;
            let total_bb: i64 = pg_try_get(&bb_row, 0, "total_blackboard", &self.redactor)?;
            let active_bb: i64 = pg_try_get(&bb_row, 1, "active_blackboard", &self.redactor)?;

            Ok(MemoryStats::from_raw_counts(
                (total_mems, active_mems),
                (total_bb, active_bb),
            ))
        })
    }
}
