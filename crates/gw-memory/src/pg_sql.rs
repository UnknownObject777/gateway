use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use tokio_postgres::Row;

use crate::domain::{fuse_hybrid_score, BlackboardEntry, MemoryKind, MemoryRecord, ScoredMemory};
use crate::error::MemoryError;

pub(crate) const POSTGRES_MEMORY_SCHEMA_SQL: &str = r"
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE IF NOT EXISTS memories (
    id                 TEXT PRIMARY KEY,
    project_id         TEXT NOT NULL DEFAULT 'default',
    classification     TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    kind               TEXT NOT NULL CHECK (kind IN ('pitfall', 'dicl_exemplar', 'tutor_profile')),
    scene              TEXT CHECK (scene IS NULL OR scene IN ('ask', 'tutor', 'refactor', 'review', 'migration')),
    title              TEXT NOT NULL,
    trigger_condition  TEXT NOT NULL,
    error_pattern      TEXT NOT NULL DEFAULT '',
    recommended_fix    TEXT NOT NULL,
    negative_snippet   TEXT,
    positive_snippet   TEXT,
    anchor_paths_json  JSONB NOT NULL DEFAULT '[]'::jsonb,
    stale              BOOLEAN NOT NULL DEFAULT FALSE,
    embedding_dim      INTEGER NOT NULL CHECK (embedding_dim > 0),
    embedding          vector NOT NULL,
    created_at_ms      BIGINT NOT NULL,
    updated_at_ms      BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pg_memories_sluice
    ON memories (project_id, classification, stale, kind, embedding_dim, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_pg_memories_fts
    ON memories USING GIN (
        to_tsvector(
            'simple',
            coalesce(title, '') || ' ' ||
            coalesce(trigger_condition, '') || ' ' ||
            coalesce(error_pattern, '') || ' ' ||
            coalesce(recommended_fix, '')
        )
    );

CREATE TABLE IF NOT EXISTS blackboard_entries (
    id                  TEXT PRIMARY KEY,
    batch_id            TEXT NOT NULL DEFAULT 'default',
    worktree_id         TEXT NOT NULL,
    branch_name         TEXT,
    classification      TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    summary             TEXT NOT NULL,
    affected_paths_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    archived            BOOLEAN NOT NULL DEFAULT FALSE,
    expires_at_ms       BIGINT NOT NULL,
    created_at_ms       BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pg_blackboard_active
    ON blackboard_entries (batch_id, archived, expires_at_ms DESC);
";

pub(crate) const PG_HYBRID_SEARCH_SQL: &str = r"
SELECT id, project_id, classification, kind, scene, title,
       trigger_condition, error_pattern, recommended_fix,
       negative_snippet, positive_snippet, anchor_paths_json,
       stale, embedding_dim, created_at_ms, updated_at_ms,
       raw_lex, vector_score
FROM (
    SELECT id, project_id, classification, kind, scene, title,
           trigger_condition, error_pattern, recommended_fix,
           negative_snippet, positive_snippet, anchor_paths_json,
           stale, embedding_dim, created_at_ms, updated_at_ms,
           (CASE WHEN $4 = '' THEN 0.0::float8 ELSE (
               ts_rank(
                   to_tsvector('simple',
                       coalesce(title, '') || ' ' ||
                       coalesce(trigger_condition, '') || ' ' ||
                       coalesce(error_pattern, '') || ' ' ||
                       coalesce(recommended_fix, '')
                   ),
                   to_tsquery('simple', $4)
               )::float8
           ) END) AS raw_lex,
           GREATEST(0.0::float8, 1.0::float8 - (embedding <=> $3::text::vector)) AS vector_score
    FROM memories
    WHERE classification = ANY($1::text[])
      AND embedding_dim = $2
      AND ($5::text IS NULL OR project_id = $5)
      AND ($6::bool OR NOT stale)
      AND ($7::text[] IS NULL OR kind = ANY($7::text[]))
      AND ($8::text IS NULL OR scene IS NULL OR scene = $8)
) AS scored
ORDER BY (
    0.55::float8 * (
        CASE WHEN raw_lex > 0.0::float8
            THEN raw_lex / (1.0::float8 + raw_lex)
            ELSE 0.0::float8
        END
    ) + 0.45::float8 * vector_score
) DESC, updated_at_ms DESC, id ASC
LIMIT $9
";

pub(crate) const PG_CHRONOLOGICAL_SEARCH_SQL: &str = r"
SELECT id, project_id, classification, kind, scene, title,
       trigger_condition, error_pattern, recommended_fix,
       negative_snippet, positive_snippet, anchor_paths_json,
       stale, embedding_dim, created_at_ms, updated_at_ms,
       0.0::float8 AS raw_lex,
       0.0::float8 AS vector_score
FROM memories
WHERE classification = ANY($1::text[])
  AND ($2::text IS NULL OR project_id = $2)
  AND ($3::bool OR NOT stale)
  AND ($4::text[] IS NULL OR kind = ANY($4::text[]))
  AND ($5::text IS NULL OR scene IS NULL OR scene = $5)
ORDER BY updated_at_ms DESC, id ASC
LIMIT $6
";

#[derive(Debug, Clone)]
pub(crate) struct PgSearchParams {
    pub allowed_classifications: Vec<String>,
    pub query_dim: Option<i32>,
    pub vector_literal: Option<String>,
    pub tsquery: String,
    pub project_id: Option<String>,
    pub include_stale: bool,
    pub kinds: Option<Vec<String>>,
    pub scene: Option<String>,
    pub limit: i64,
}

pub(crate) fn pg_try_get<'a, T>(
    row: &'a Row,
    idx: usize,
    field: &str,
    redactor: &SecretRedactor,
) -> Result<T, MemoryError>
where
    T: tokio_postgres::types::FromSql<'a>,
{
    row.try_get(idx).map_err(|err| {
        let scrubbed = redactor.redact(&err.to_string());
        MemoryError::Postgres(format!(
            "failed decoding postgres column '{field}' (index {idx}): {scrubbed}"
        ))
    })
}

pub(crate) fn decode_pg_scored_memory(
    row: &Row,
    is_hybrid: bool,
    redactor: &SecretRedactor,
) -> Result<ScoredMemory, MemoryError> {
    let cls_raw: String = pg_try_get(row, 2, "classification", redactor)?;
    let kind_raw: String = pg_try_get(row, 3, "kind", redactor)?;
    let scene_raw: Option<String> = pg_try_get(row, 4, "scene", redactor)?;
    let anchors_val: serde_json::Value = pg_try_get(row, 11, "anchor_paths_json", redactor)?;
    let dim_i32: i32 = pg_try_get(row, 13, "embedding_dim", redactor)?;
    let raw_lex: f64 = pg_try_get(row, 16, "raw_lex", redactor)?;
    let vector_score: f64 = pg_try_get(row, 17, "vector_score", redactor)?;

    let classification = ProjectClassification::parse_header(&cls_raw)
        .map_err(|err| MemoryError::Postgres(redactor.redact(&err.to_string())))?;
    let kind = MemoryKind::parse_str(&redactor.redact(&kind_raw))?;
    let scene = match scene_raw {
        Some(ref s) => Some(
            WorkflowScene::parse_header(s)
                .map_err(|err| MemoryError::Postgres(redactor.redact(&err.to_string())))?,
        ),
        None => None,
    };
    let anchor_paths: Vec<String> = serde_json::from_value(anchors_val)
        .map_err(|err| MemoryError::Serialization(redactor.redact(&err.to_string())))?;
    let embedding_dim = usize::try_from(dim_i32)
        .map_err(|_| MemoryError::Postgres("negative embedding_dim in postgres".to_string()))?;

    let lexical_score = if raw_lex > 0.0 {
        raw_lex / (1.0 + raw_lex)
    } else {
        0.0
    };
    let clamped_vec = vector_score.max(0.0);
    let score = if is_hybrid {
        fuse_hybrid_score(lexical_score, clamped_vec)
    } else {
        1.0
    };

    Ok(ScoredMemory {
        record: MemoryRecord {
            id: pg_try_get(row, 0, "id", redactor)?,
            project_id: pg_try_get(row, 1, "project_id", redactor)?,
            classification,
            kind,
            scene,
            title: pg_try_get(row, 5, "title", redactor)?,
            trigger_condition: pg_try_get(row, 6, "trigger_condition", redactor)?,
            error_pattern: pg_try_get(row, 7, "error_pattern", redactor)?,
            recommended_fix: pg_try_get(row, 8, "recommended_fix", redactor)?,
            negative_snippet: pg_try_get(row, 9, "negative_snippet", redactor)?,
            positive_snippet: pg_try_get(row, 10, "positive_snippet", redactor)?,
            anchor_paths,
            stale: pg_try_get(row, 12, "stale", redactor)?,
            embedding_dim,
            created_at_ms: pg_try_get(row, 14, "created_at_ms", redactor)?,
            updated_at_ms: pg_try_get(row, 15, "updated_at_ms", redactor)?,
        },
        score,
        lexical_score,
        vector_score: clamped_vec,
    })
}

pub(crate) fn decode_pg_blackboard(
    row: &Row,
    redactor: &SecretRedactor,
) -> Result<BlackboardEntry, MemoryError> {
    let cls_raw: String = pg_try_get(row, 4, "classification", redactor)?;
    let paths_val: serde_json::Value = pg_try_get(row, 6, "affected_paths_json", redactor)?;
    let classification = ProjectClassification::parse_header(&cls_raw)
        .map_err(|err| MemoryError::Postgres(redactor.redact(&err.to_string())))?;
    let affected_paths: Vec<String> = serde_json::from_value(paths_val)
        .map_err(|err| MemoryError::Serialization(redactor.redact(&err.to_string())))?;

    Ok(BlackboardEntry {
        id: pg_try_get(row, 0, "id", redactor)?,
        batch_id: pg_try_get(row, 1, "batch_id", redactor)?,
        worktree_id: pg_try_get(row, 2, "worktree_id", redactor)?,
        branch_name: pg_try_get(row, 3, "branch_name", redactor)?,
        classification,
        summary: pg_try_get(row, 5, "summary", redactor)?,
        affected_paths,
        archived: pg_try_get(row, 7, "archived", redactor)?,
        expires_at_ms: pg_try_get(row, 8, "expires_at_ms", redactor)?,
        created_at_ms: pg_try_get(row, 9, "created_at_ms", redactor)?,
    })
}
