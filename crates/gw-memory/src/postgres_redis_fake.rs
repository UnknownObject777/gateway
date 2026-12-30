use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gw_vault::SecretRedactor;

use crate::domain::{
    BlackboardEntry, BlackboardQuery, MemoryAnchorCandidate, MemoryBackend, MemoryFuture,
    MemoryRecord, MemoryStats, ScoredMemory,
};
use crate::embedder::{DeterministicHashEmbedder, EmbeddingProvider};
use crate::error::MemoryError;
use crate::pg_ops::PgBackendOps;
use crate::pg_sql::PgSearchParams;
use crate::postgres_redis::PostgresRedisMemoryStore;
use crate::redis_cache::BlackboardRedisCache;

#[derive(Default)]
pub(super) struct FakePgAndRedis {
    pub(super) memories: Mutex<Vec<(MemoryRecord, String)>>,
    pub(super) last_search: Mutex<Option<PgSearchParams>>,
    pub(super) blackboard: Mutex<Vec<BlackboardEntry>>,
    pub(super) pg_batch_reads: Mutex<u64>,
    pub(super) redis_kv: Mutex<HashMap<String, (String, u64)>>,
    pub(super) redis_del_log: Mutex<Vec<String>>,
    pub(super) fail_pg_error: Mutex<Option<String>>,
    pub(super) fail_redis_error: Mutex<Option<String>>,
}

impl PgBackendOps for FakePgAndRedis {
    fn upsert_memory(
        &self,
        record: MemoryRecord,
        vector_literal: String,
    ) -> MemoryFuture<'_, MemoryRecord> {
        Box::pin(async move {
            if let Some(err) = self.fail_pg_error.lock().expect("lock").clone() {
                return Err(MemoryError::Postgres(err));
            }
            self.memories
                .lock()
                .expect("lock")
                .push((record.clone(), vector_literal));
            Ok(record)
        })
    }

    fn search_memories(&self, params: PgSearchParams) -> MemoryFuture<'_, Vec<ScoredMemory>> {
        Box::pin(async move {
            if let Some(err) = self.fail_pg_error.lock().expect("lock").clone() {
                return Err(MemoryError::Postgres(err));
            }
            *self.last_search.lock().expect("lock") = Some(params.clone());
            let guard = self.memories.lock().expect("lock");
            let hits = guard
                .iter()
                .filter(|(m, _)| {
                    params
                        .allowed_classifications
                        .iter()
                        .any(|c| c == m.classification.as_header_value())
                })
                .map(|(m, _)| ScoredMemory {
                    record: m.clone(),
                    score: 0.9,
                    lexical_score: 0.9,
                    vector_score: 0.9,
                })
                .collect();
            Ok(hits)
        })
    }

    fn mark_stale<'a>(&'a self, _memory_ids: &'a [String], _now_ms: i64) -> MemoryFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn list_anchors(&self) -> MemoryFuture<'_, Vec<MemoryAnchorCandidate>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn upsert_blackboard(&self, entry: BlackboardEntry) -> MemoryFuture<'_, BlackboardEntry> {
        Box::pin(async move {
            self.blackboard.lock().expect("lock").push(entry.clone());
            Ok(entry)
        })
    }

    fn fetch_active_batch_blackboard<'a>(
        &'a self,
        batch_id: &'a str,
        now_ms: i64,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async move {
            *self.pg_batch_reads.lock().expect("lock") += 1;
            let guard = self.blackboard.lock().expect("lock");
            Ok(guard
                .iter()
                .filter(|e| e.batch_id == batch_id && !e.archived && e.expires_at_ms > now_ms)
                .cloned()
                .collect())
        })
    }

    fn query_blackboard<'a>(
        &'a self,
        _query: &'a BlackboardQuery,
        _allowed_classifications: Vec<String>,
    ) -> MemoryFuture<'a, Vec<BlackboardEntry>> {
        Box::pin(async { Ok(Vec::new()) })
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
            let mut guard = self.blackboard.lock().expect("lock");
            let mut count = 0_u64;
            let mut batches = Vec::new();
            for entry in guard.iter_mut() {
                if !entry.archived
                    && (entry.expires_at_ms <= now_ms
                        || worktrees.contains(&entry.worktree_id)
                        || entry
                            .branch_name
                            .as_ref()
                            .is_some_and(|b| branches.contains(b)))
                {
                    entry.archived = true;
                    count += 1;
                    batches.push(entry.batch_id.clone());
                }
            }
            Ok((count, batches))
        })
    }

    fn stats(&self, _now_ms: i64) -> MemoryFuture<'_, MemoryStats> {
        Box::pin(async { Ok(MemoryStats::default()) })
    }
}

impl BlackboardRedisCache for FakePgAndRedis {
    fn get_json<'a>(&'a self, key: &'a str) -> MemoryFuture<'a, Option<String>> {
        Box::pin(async move {
            if let Some(err) = self.fail_redis_error.lock().expect("lock").clone() {
                return Err(MemoryError::Redis(err));
            }
            Ok(self
                .redis_kv
                .lock()
                .expect("lock")
                .get(key)
                .map(|(v, _)| v.clone()))
        })
    }

    fn psetex_json<'a>(
        &'a self,
        key: &'a str,
        ttl_ms: u64,
        payload: &'a str,
    ) -> MemoryFuture<'a, ()> {
        Box::pin(async move {
            self.redis_kv
                .lock()
                .expect("lock")
                .insert(key.to_string(), (payload.to_string(), ttl_ms));
            Ok(())
        })
    }

    fn del_keys<'a>(&'a self, keys: &'a [String]) -> MemoryFuture<'a, ()> {
        let ks = keys.to_vec();
        Box::pin(async move {
            let mut kv = self.redis_kv.lock().expect("lock");
            let mut log = self.redis_del_log.lock().expect("lock");
            for k in ks {
                kv.remove(&k);
                log.push(k);
            }
            Ok(())
        })
    }
}

pub(super) fn wrap_fake_store(fake: Arc<FakePgAndRedis>, secret: &str) -> Arc<dyn MemoryBackend> {
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register_secret(secret).expect("register secret");
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(DeterministicHashEmbedder::default());
    Arc::new(PostgresRedisMemoryStore::with_backends(
        Arc::clone(&fake) as Arc<dyn PgBackendOps>,
        Some(fake as Arc<dyn BlackboardRedisCache>),
        redactor,
        embedder,
    ))
}

pub(super) fn build_fake_store() -> (Arc<FakePgAndRedis>, Arc<dyn MemoryBackend>) {
    let fake = Arc::new(FakePgAndRedis::default());
    let store = wrap_fake_store(Arc::clone(&fake), "dummy-pg-secret-999");
    (fake, store)
}
