//! Dual-tier hybrid cognitive memory, cross-worktree `Blackboard`, asynchronous `Sleep Cycle`
//! distillation, and `Classification Sluice` enforcement (`gw-memory`).

mod domain;
mod embedder;
mod error;
mod pg_ops;
mod pg_sql;
mod postgres_redis;
mod redis_cache;
mod sleep_worker;
mod sqlite;
mod sqlite_queries;

pub use domain::{
    BlackboardEntry, BlackboardQuery, MemoryAnchorCandidate, MemoryBackend, MemoryFuture,
    MemoryKind, MemoryRecord, MemorySearchQuery, MemoryStats, PostBlackboardInput,
    RecordMemoryInput, ScoredMemory, SluiceWatermark,
};
pub use embedder::{DeterministicHashEmbedder, EmbeddingProvider, HttpOpenAiEmbedder};
pub use error::MemoryError;
pub use postgres_redis::PostgresRedisMemoryStore;
pub use sleep_worker::{DistillationEvent, SleepCycleWorker};
pub use sqlite::SqliteMemoryStore;
