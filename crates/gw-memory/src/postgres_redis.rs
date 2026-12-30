use std::fmt::Write as _;
use std::sync::Arc;

use gw_vault::SecretRedactor;

use crate::domain::{
    compose_memory_embedding_text, extract_unique_lexical_tokens, prepare_scrubbed_blackboard,
    prepare_scrubbed_memory, scrub_blackboard_entry, scrub_memory_record,
    validate_embedding_vector, BlackboardEntry, BlackboardQuery, MemoryAnchorCandidate,
    MemoryBackend, MemoryFuture, MemoryRecord, MemorySearchQuery, MemoryStats, PostBlackboardInput,
    RecordMemoryInput, ScoredMemory,
};
use crate::embedder::EmbeddingProvider;
use crate::error::MemoryError;
use crate::pg_ops::{PgBackendOps, TokioPostgresOps};
use crate::pg_sql::PgSearchParams;
use crate::redis_cache::{BlackboardRedisCache, MultiplexedRedisCache};

/// Enterprise-tier PostgreSQL 16 (`pgvector`) + optional Redis `Blackboard` cache store
/// (`memory-and-classification-sluice.md` §3.2).
#[derive(Clone)]
pub struct PostgresRedisMemoryStore {
    pg: Arc<dyn PgBackendOps>,
    cache: Option<Arc<dyn BlackboardRedisCache>>,
    redactor: Arc<SecretRedactor>,
    embedder: Arc<dyn EmbeddingProvider>,
}

impl std::fmt::Debug for PostgresRedisMemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresRedisMemoryStore")
            .field("embedding_dim", &self.embedder.dim())
            .field("redis_cache_enabled", &self.cache.is_some())
            .finish_non_exhaustive()
    }
}

impl PostgresRedisMemoryStore {
    const MAX_BLACKBOARD_CACHE_TTL_MS: u64 = 300_000;

    pub async fn connect(
        pg_dsn: &str,
        redis_url: Option<&str>,
        redactor: Arc<SecretRedactor>,
        embedder: Arc<dyn EmbeddingProvider>,
    ) -> Result<Self, MemoryError> {
        let pg = Arc::new(
            TokioPostgresOps::connect(pg_dsn, Arc::clone(&redactor))
                .await
                .map_err(|err| Self::redact_memory_error(err, &redactor))?,
        );
        let cache: Option<Arc<dyn BlackboardRedisCache>> = match redis_url {
            Some(url) if !url.trim().is_empty() => Some(Arc::new(
                MultiplexedRedisCache::connect(url.trim(), Arc::clone(&redactor))
                    .await
                    .map_err(|err| Self::redact_memory_error(err, &redactor))?,
            )),
            _ => None,
        };
        Ok(Self::with_backends(pg, cache, redactor, embedder))
    }

    fn with_backends(
        pg: Arc<dyn PgBackendOps>,
        cache: Option<Arc<dyn BlackboardRedisCache>>,
        redactor: Arc<SecretRedactor>,
        embedder: Arc<dyn EmbeddingProvider>,
    ) -> Self {
        Self {
            pg,
            cache,
            redactor,
            embedder,
        }
    }

    fn redact_memory_error(err: MemoryError, redactor: &SecretRedactor) -> MemoryError {
        match err {
            MemoryError::Postgres(msg) => MemoryError::Postgres(redactor.redact(&msg)),
            MemoryError::Redis(msg) => MemoryError::Redis(redactor.redact(&msg)),
            other => other,
        }
    }

    fn scrub_backend_error(&self, err: MemoryError) -> MemoryError {
        Self::redact_memory_error(err, &self.redactor)
    }

    /// Formats a non-empty slice of finite `f32` values into `pgvector` text literal syntax (`"[v0,v1,...]"`).
    fn format_pgvector_literal(embedding: &[f32]) -> Result<String, MemoryError> {
        validate_embedding_vector(embedding)?;
        let mut out = String::with_capacity(embedding.len().saturating_mul(10).saturating_add(2));
        out.push('[');
        for (idx, val) in embedding.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(out, "{val}");
        }
        out.push(']');
        Ok(out)
    }

    /// Sanitizes arbitrary user/diagnostic text into a safe PostgreSQL `to_tsquery('simple', ...)` OR expression.
    #[must_use]
    fn sanitize_tsquery(raw_query: &str) -> Option<String> {
        let tokens = extract_unique_lexical_tokens(raw_query);
        if tokens.is_empty() {
            None
        } else {
            Some(
                tokens
                    .into_iter()
                    .map(|tok| format!("'{tok}'"))
                    .collect::<Vec<_>>()
                    .join(" | "),
            )
        }
    }

    #[must_use]
    fn blackboard_cache_key(batch_id: &str) -> String {
        let normalized = if batch_id.trim().is_empty() {
            "default"
        } else {
            batch_id.trim()
        };
        format!("gw:blackboard:{normalized}")
    }

    /// Computes `PSETEX` TTL in milliseconds as `min_remaining_ttl_ms.min(300_000)` across active entries.
    #[must_use]
    fn compute_blackboard_cache_ttl_ms(entries: &[BlackboardEntry], now_ms: i64) -> Option<u64> {
        let min_remaining = entries
            .iter()
            .filter(|e| !e.archived && e.expires_at_ms > now_ms)
            .map(|e| e.expires_at_ms.saturating_sub(now_ms))
            .min()?;
        let ttl = u64::try_from(min_remaining).ok()?;
        if ttl == 0 {
            None
        } else {
            Some(ttl.min(Self::MAX_BLACKBOARD_CACHE_TTL_MS))
        }
    }

    fn filter_and_scrub_blackboard_batch(
        entries: Vec<BlackboardEntry>,
        query: &BlackboardQuery,
        redactor: &SecretRedactor,
    ) -> Vec<BlackboardEntry> {
        let mut out: Vec<BlackboardEntry> = entries
            .into_iter()
            .filter(|entry| {
                query.watermark.allows(entry.classification)
                    && (query.include_archived
                        || (!entry.archived && entry.expires_at_ms > query.now_ms))
                    && query
                        .exclude_worktree_id
                        .as_deref()
                        .is_none_or(|excluded| entry.worktree_id != excluded)
                    && query
                        .batch_id
                        .as_deref()
                        .is_none_or(|bid| entry.batch_id == bid)
            })
            .map(|entry| scrub_blackboard_entry(entry, redactor))
            .collect();
        out.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }
}

impl MemoryBackend for PostgresRedisMemoryStore {
    fn record_memory(&self, input: RecordMemoryInput) -> MemoryFuture<'_, MemoryRecord> {
        Box::pin(async move {
            let mut record = prepare_scrubbed_memory(input, &self.redactor, self.embedder.dim())?;
            let embed_text = compose_memory_embedding_text(&record);
            let embedding = self.embedder.embed(&embed_text).await?;
            let vector_literal = Self::format_pgvector_literal(&embedding)?;
            record.embedding_dim = embedding.len();
            let stored = self
                .pg
                .upsert_memory(record, vector_literal)
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            Ok(scrub_memory_record(stored, &self.redactor))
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
            let limit_i64 = i64::try_from(query.limit).unwrap_or(i64::MAX);
            let allowed_strs: Vec<String> = allowed
                .iter()
                .map(|c| c.as_header_value().to_string())
                .collect();
            let kinds_strs = query.kinds.as_ref().map(|ks| {
                ks.iter()
                    .map(|k| k.as_str().to_string())
                    .collect::<Vec<String>>()
            });
            let scene_str = query.scene.map(|s| s.as_header_value().to_string());

            let trimmed = query.query.trim();
            let params = if trimmed.is_empty() {
                PgSearchParams {
                    allowed_classifications: allowed_strs,
                    query_dim: None,
                    vector_literal: None,
                    tsquery: String::new(),
                    project_id: query.project_id.clone(),
                    include_stale: query.include_stale,
                    kinds: kinds_strs,
                    scene: scene_str,
                    limit: limit_i64,
                }
            } else {
                let scrubbed_q = self.redactor.redact(trimmed);
                let qvec = self.embedder.embed(&scrubbed_q).await?;
                let qdim = i32::try_from(qvec.len())
                    .map_err(|_| MemoryError::Validation("embedding_dim overflow".to_string()))?;
                let vec_lit = Self::format_pgvector_literal(&qvec)?;
                let tsquery = Self::sanitize_tsquery(&scrubbed_q).unwrap_or_default();
                PgSearchParams {
                    allowed_classifications: allowed_strs,
                    query_dim: Some(qdim),
                    vector_literal: Some(vec_lit),
                    tsquery,
                    project_id: query.project_id.clone(),
                    include_stale: query.include_stale,
                    kinds: kinds_strs,
                    scene: scene_str,
                    limit: limit_i64,
                }
            };

            let raw_hits = self
                .pg
                .search_memories(params)
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            let mut out = Vec::with_capacity(raw_hits.len());
            for mut hit in raw_hits {
                if !query.watermark.allows(hit.record.classification) {
                    continue;
                }
                hit.record = scrub_memory_record(hit.record, &self.redactor);
                out.push(hit);
            }
            out.truncate(query.limit);
            Ok(out)
        })
    }

    fn mark_stale_memories<'a>(
        &'a self,
        memory_ids: &'a [String],
        now_ms: i64,
    ) -> MemoryFuture<'a, u64> {
        Box::pin(async move {
            self.pg
                .mark_stale(memory_ids, now_ms)
                .await
                .map_err(|err| self.scrub_backend_error(err))
        })
    }

    fn list_anchor_candidates(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async move {
            let candidates = self
                .pg
                .list_anchors()
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            Ok(candidates
                .into_iter()
                .map(|mut c| {
                    c.anchor_paths = c
                        .anchor_paths
                        .into_iter()
                        .map(|p| self.redactor.redact(&p))
                        .collect();
                    c
                })
                .collect())
        })
    }

    fn post_blackboard(&self, input: PostBlackboardInput) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async move {
            let entry = prepare_scrubbed_blackboard(input, &self.redactor)?;
            let cache_key = Self::blackboard_cache_key(&entry.batch_id);
            let stored = self
                .pg
                .upsert_blackboard(entry)
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            if let Some(cache) = self.cache.as_ref() {
                cache
                    .del_keys(&[cache_key])
                    .await
                    .map_err(|err| self.scrub_backend_error(err))?;
            }
            Ok(scrub_blackboard_entry(stored, &self.redactor))
        })
    }

    fn list_blackboard(&self, query: BlackboardQuery) -> MemoryFuture<'_, Vec<BlackboardEntry>> {
        Box::pin(async move {
            let allowed = query.watermark.allowed_classifications();
            if allowed.is_empty() {
                return Ok(Vec::new());
            }

            if !query.include_archived {
                if let (Some(cache), Some(batch_id)) =
                    (self.cache.as_ref(), query.batch_id.as_deref())
                {
                    let key = Self::blackboard_cache_key(batch_id);
                    if let Some(cached_json) = cache
                        .get_json(&key)
                        .await
                        .map_err(|err| self.scrub_backend_error(err))?
                    {
                        if let Ok(parsed) =
                            serde_json::from_str::<Vec<BlackboardEntry>>(&cached_json)
                        {
                            return Ok(Self::filter_and_scrub_blackboard_batch(
                                parsed,
                                &query,
                                &self.redactor,
                            ));
                        }
                    }

                    let active_batch: Vec<BlackboardEntry> = self
                        .pg
                        .fetch_active_batch_blackboard(batch_id, query.now_ms)
                        .await
                        .map_err(|err| self.scrub_backend_error(err))?
                        .into_iter()
                        .map(|entry| scrub_blackboard_entry(entry, &self.redactor))
                        .collect();
                    if let Some(ttl_ms) =
                        Self::compute_blackboard_cache_ttl_ms(&active_batch, query.now_ms)
                    {
                        let json_payload = serde_json::to_string(&active_batch)
                            .map_err(|err| MemoryError::Serialization(err.to_string()))?;
                        cache
                            .psetex_json(&key, ttl_ms, &json_payload)
                            .await
                            .map_err(|err| self.scrub_backend_error(err))?;
                    }
                    return Ok(Self::filter_and_scrub_blackboard_batch(
                        active_batch,
                        &query,
                        &self.redactor,
                    ));
                }
            }

            let allowed_strs: Vec<String> = allowed
                .iter()
                .map(|c| c.as_header_value().to_string())
                .collect();
            let rows = self
                .pg
                .query_blackboard(&query, allowed_strs)
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            Ok(Self::filter_and_scrub_blackboard_batch(
                rows,
                &query,
                &self.redactor,
            ))
        })
    }

    fn prune_blackboard<'a>(
        &'a self,
        now_ms: i64,
        completed_branches: &'a [String],
        completed_worktrees: &'a [String],
    ) -> MemoryFuture<'a, u64> {
        Box::pin(async move {
            let (pruned, affected_batches) = self
                .pg
                .prune_blackboard(now_ms, completed_branches, completed_worktrees)
                .await
                .map_err(|err| self.scrub_backend_error(err))?;
            if let Some(cache) = self.cache.as_ref() {
                if !affected_batches.is_empty() {
                    let mut keys: Vec<String> = affected_batches
                        .iter()
                        .map(|b| Self::blackboard_cache_key(b))
                        .collect();
                    keys.sort_unstable();
                    keys.dedup();
                    cache
                        .del_keys(&keys)
                        .await
                        .map_err(|err| self.scrub_backend_error(err))?;
                }
            }
            Ok(pruned)
        })
    }

    fn stats(&self, now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async move {
            self.pg
                .stats(now_ms)
                .await
                .map_err(|err| self.scrub_backend_error(err))
        })
    }
}

#[cfg(test)]
#[path = "postgres_redis_tests.rs"]
mod tests;
