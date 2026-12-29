use std::collections::HashMap;

use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};

use crate::domain::{
    fuse_hybrid_score, scrub_blackboard_entry, scrub_memory_record, BlackboardEntry,
    BlackboardQuery, MemoryKind, MemoryRecord, MemorySearchQuery, ScoredMemory,
};
use crate::embedder::{cosine_similarity, decode_f32_le_blob};
use crate::error::MemoryError;

pub(crate) const SQLITE_MEMORY_SCHEMA_SQL: &str = r"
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
    anchor_paths_json  TEXT NOT NULL DEFAULT '[]',
    stale              INTEGER NOT NULL DEFAULT 0,
    embedding_dim      INTEGER NOT NULL CHECK (embedding_dim > 0),
    embedding_blob     BLOB NOT NULL,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
    memory_id UNINDEXED,
    title,
    trigger_condition,
    error_pattern,
    recommended_fix
);

CREATE TABLE IF NOT EXISTS blackboard_entries (
    id                  TEXT PRIMARY KEY,
    batch_id            TEXT NOT NULL DEFAULT 'default',
    worktree_id         TEXT NOT NULL,
    branch_name         TEXT,
    classification      TEXT NOT NULL CHECK (classification IN ('public_L1', 'internal_L2', 'secret_L3')),
    summary             TEXT NOT NULL,
    affected_paths_json TEXT NOT NULL DEFAULT '[]',
    archived            INTEGER NOT NULL DEFAULT 0,
    expires_at_ms       INTEGER NOT NULL,
    created_at_ms       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_memories_sluice
    ON memories (classification, stale, kind, updated_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_blackboard_active
    ON blackboard_entries (batch_id, archived, expires_at_ms DESC);
";

pub(crate) fn execute_sqlite_upsert_memory(
    conn: &mut Connection,
    mut record: MemoryRecord,
    dim_i64: i64,
    blob: &[u8],
    anchors_json: &str,
    redactor: &SecretRedactor,
) -> Result<MemoryRecord, MemoryError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| MemoryError::Sqlite(format!("begin immediate tx: {err}")))?;

    let existing_created: Option<i64> = tx
        .query_row(
            "SELECT created_at_ms FROM memories WHERE id = ?1",
            params![record.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| MemoryError::Sqlite(format!("lookup created_at_ms: {err}")))?;
    if let Some(orig) = existing_created {
        record.created_at_ms = orig;
    }

    tx.execute(
        "INSERT INTO memories (
            id, project_id, classification, kind, scene, title,
            trigger_condition, error_pattern, recommended_fix,
            negative_snippet, positive_snippet, anchor_paths_json,
            stale, embedding_dim, embedding_blob, created_at_ms, updated_at_ms
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6,
            ?7, ?8, ?9,
            ?10, ?11, ?12,
            0, ?13, ?14, ?15, ?16
         )
         ON CONFLICT(id) DO UPDATE SET
            project_id = excluded.project_id,
            classification = excluded.classification,
            kind = excluded.kind,
            scene = excluded.scene,
            title = excluded.title,
            trigger_condition = excluded.trigger_condition,
            error_pattern = excluded.error_pattern,
            recommended_fix = excluded.recommended_fix,
            negative_snippet = excluded.negative_snippet,
            positive_snippet = excluded.positive_snippet,
            anchor_paths_json = excluded.anchor_paths_json,
            stale = 0,
            embedding_dim = excluded.embedding_dim,
            embedding_blob = excluded.embedding_blob,
            updated_at_ms = excluded.updated_at_ms",
        params![
            record.id,
            record.project_id,
            record.classification.as_header_value(),
            record.kind.as_str(),
            record.scene.map(WorkflowScene::as_header_value),
            record.title,
            record.trigger_condition,
            record.error_pattern,
            record.recommended_fix,
            record.negative_snippet,
            record.positive_snippet,
            anchors_json,
            dim_i64,
            blob,
            record.created_at_ms,
            record.updated_at_ms,
        ],
    )
    .map_err(|err| MemoryError::Sqlite(format!("upsert memory: {err}")))?;

    tx.execute(
        "DELETE FROM memories_fts WHERE memory_id = ?1",
        params![record.id],
    )
    .map_err(|err| MemoryError::Sqlite(format!("delete fts row: {err}")))?;

    tx.execute(
        "INSERT INTO memories_fts (memory_id, title, trigger_condition, error_pattern, recommended_fix)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            record.id,
            record.title,
            record.trigger_condition,
            record.error_pattern,
            record.recommended_fix,
        ],
    )
    .map_err(|err| MemoryError::Sqlite(format!("insert fts row: {err}")))?;

    tx.commit()
        .map_err(|err| MemoryError::Sqlite(format!("commit memory tx: {err}")))?;

    Ok(scrub_memory_record(record, redactor))
}

fn allowed_sql_triple(allowed: &[ProjectClassification]) -> [&'static str; 3] {
    let fallback = allowed
        .first()
        .copied()
        .map_or("public_L1", ProjectClassification::as_header_value);
    [
        allowed
            .first()
            .copied()
            .map_or(fallback, ProjectClassification::as_header_value),
        allowed
            .get(1)
            .copied()
            .map_or(fallback, ProjectClassification::as_header_value),
        allowed
            .get(2)
            .copied()
            .map_or(fallback, ProjectClassification::as_header_value),
    ]
}

fn query_fts5_lexical_scores(
    conn: &Connection,
    fts_expr: Option<&str>,
) -> Result<HashMap<String, f64>, MemoryError> {
    let mut scores = HashMap::new();
    let Some(expr) = fts_expr else {
        return Ok(scores);
    };
    let mut stmt = conn
        .prepare(
            "SELECT memory_id, bm25(memories_fts, 3.0, 2.0, 1.5, 1.0)
             FROM memories_fts WHERE memories_fts MATCH ?1",
        )
        .map_err(|err| MemoryError::Sqlite(format!("prepare fts5 match: {err}")))?;
    let rows = stmt
        .query_map(params![expr], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
        })
        .map_err(|err| MemoryError::Sqlite(format!("execute fts5 match: {err}")))?;
    for item in rows {
        let (mem_id, raw_bm25) =
            item.map_err(|err| MemoryError::Sqlite(format!("read fts5 row: {err}")))?;
        let pos = (-raw_bm25).max(0.0);
        scores.insert(mem_id, pos / (1.0 + pos));
    }
    Ok(scores)
}

struct RawSqliteMemoryRow {
    record: MemoryRecord,
    blob: Vec<u8>,
}

fn decode_raw_sqlite_memory_row(row: &Row<'_>) -> rusqlite::Result<RawSqliteMemoryRow> {
    let cls_raw: String = row.get(2)?;
    let kind_raw: String = row.get(3)?;
    let scene_raw: Option<String> = row.get(4)?;
    let anchors_raw: String = row.get(11)?;
    let stale_i64: i64 = row.get(12)?;
    let dim_i64: i64 = row.get(13)?;

    let classification = ProjectClassification::parse_header(&cls_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let kind = MemoryKind::parse_str(&kind_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let scene = match scene_raw {
        Some(ref s) => Some(WorkflowScene::parse_header(s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
        })?),
        None => None,
    };
    let anchor_paths: Vec<String> = serde_json::from_str(&anchors_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let embedding_dim = usize::try_from(dim_i64).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(13, rusqlite::types::Type::Integer, Box::new(e))
    })?;

    Ok(RawSqliteMemoryRow {
        record: MemoryRecord {
            id: row.get(0)?,
            project_id: row.get(1)?,
            classification,
            kind,
            scene,
            title: row.get(5)?,
            trigger_condition: row.get(6)?,
            error_pattern: row.get(7)?,
            recommended_fix: row.get(8)?,
            negative_snippet: row.get(9)?,
            positive_snippet: row.get(10)?,
            anchor_paths,
            stale: stale_i64 != 0,
            embedding_dim,
            created_at_ms: row.get(15)?,
            updated_at_ms: row.get(16)?,
        },
        blob: row.get(14)?,
    })
}

pub(crate) fn execute_sqlite_search(
    conn: &Connection,
    query: &MemorySearchQuery,
    allowed: &[ProjectClassification],
    query_vec: Option<&[f32]>,
    fts_expr: Option<&str>,
    redactor: &SecretRedactor,
) -> Result<Vec<ScoredMemory>, MemoryError> {
    let lexical_scores = query_fts5_lexical_scores(conn, fts_expr)?;
    let [c1, c2, c3] = allowed_sql_triple(allowed);
    let include_stale_flag = i64::from(query.include_stale);
    let scene_str = query.scene.map(WorkflowScene::as_header_value);
    let mut stmt = conn
        .prepare(
            "SELECT id, project_id, classification, kind, scene, title,
                    trigger_condition, error_pattern, recommended_fix,
                    negative_snippet, positive_snippet, anchor_paths_json,
                    stale, embedding_dim, embedding_blob, created_at_ms, updated_at_ms
             FROM memories
             WHERE classification IN (?1, ?2, ?3)
               AND (?4 IS NULL OR project_id = ?4)
               AND (?5 = 1 OR stale = 0)
               AND (?6 IS NULL OR scene IS NULL OR scene = ?6)
             ORDER BY updated_at_ms DESC, id ASC",
        )
        .map_err(|err| MemoryError::Sqlite(format!("prepare memory select: {err}")))?;

    let rows = stmt
        .query_map(
            params![
                c1,
                c2,
                c3,
                query.project_id.as_deref(),
                include_stale_flag,
                scene_str
            ],
            decode_raw_sqlite_memory_row,
        )
        .map_err(|err| MemoryError::Sqlite(format!("query memories: {err}")))?;

    let mut scored = Vec::new();
    for item in rows {
        let raw = item.map_err(|err| MemoryError::Sqlite(format!("decode memory row: {err}")))?;
        if !query.watermark.allows(raw.record.classification) {
            continue;
        }
        if let Some(allowed_kinds) = query.kinds.as_ref() {
            if !allowed_kinds.contains(&raw.record.kind) {
                continue;
            }
        }
        let record = scrub_memory_record(raw.record, redactor);
        if let Some(qvec) = query_vec {
            let lexical_score = lexical_scores.get(&record.id).copied().unwrap_or(0.0);
            let vector_score = if record.embedding_dim == qvec.len() {
                decode_f32_le_blob(&raw.blob, record.embedding_dim)
                    .map_or(0.0, |rvec| cosine_similarity(qvec, &rvec).max(0.0))
            } else {
                0.0
            };
            scored.push(ScoredMemory {
                record,
                score: fuse_hybrid_score(lexical_score, vector_score),
                lexical_score,
                vector_score,
            });
        } else {
            scored.push(ScoredMemory {
                record,
                score: 1.0,
                lexical_score: 0.0,
                vector_score: 0.0,
            });
            if scored.len() >= query.limit {
                break;
            }
        }
    }

    if query_vec.is_some() {
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.record.updated_at_ms.cmp(&a.record.updated_at_ms))
                .then_with(|| a.record.id.cmp(&b.record.id))
        });
        scored.truncate(query.limit);
    }
    Ok(scored)
}

pub(crate) fn execute_sqlite_list_blackboard(
    conn: &Connection,
    query: &BlackboardQuery,
    allowed: &[ProjectClassification],
    redactor: &SecretRedactor,
) -> Result<Vec<BlackboardEntry>, MemoryError> {
    let [c1, c2, c3] = allowed_sql_triple(allowed);
    let include_archived_flag = i64::from(query.include_archived);
    let mut stmt = conn
        .prepare(
            "SELECT id, batch_id, worktree_id, branch_name, classification,
                    summary, affected_paths_json, archived, expires_at_ms, created_at_ms
             FROM blackboard_entries
             WHERE classification IN (?1, ?2, ?3)
               AND (?4 IS NULL OR batch_id = ?4)
               AND (?5 IS NULL OR worktree_id != ?5)
               AND (?6 = 1 OR (archived = 0 AND expires_at_ms > ?7))
             ORDER BY created_at_ms DESC, id ASC",
        )
        .map_err(|err| MemoryError::Sqlite(format!("prepare list blackboard: {err}")))?;

    let rows = stmt
        .query_map(
            params![
                c1,
                c2,
                c3,
                query.batch_id.as_deref(),
                query.exclude_worktree_id.as_deref(),
                include_archived_flag,
                query.now_ms,
            ],
            |row| {
                let cls_raw: String = row.get(4)?;
                let paths_raw: String = row.get(6)?;
                let archived_i64: i64 = row.get(7)?;
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    cls_raw,
                    row.get::<_, String>(5)?,
                    paths_raw,
                    archived_i64 != 0,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            },
        )
        .map_err(|err| MemoryError::Sqlite(format!("query blackboard: {err}")))?;

    let mut entries = Vec::new();
    for item in rows {
        let (
            id,
            batch_id,
            worktree_id,
            branch_name,
            cls_raw,
            summary,
            paths_raw,
            archived,
            exp,
            cr,
        ) = item.map_err(|err| MemoryError::Sqlite(format!("decode blackboard row: {err}")))?;
        let classification = ProjectClassification::parse_header(&cls_raw)
            .map_err(|err| MemoryError::Sqlite(err.to_string()))?;
        if !query.watermark.allows(classification) {
            continue;
        }
        let affected_paths: Vec<String> = serde_json::from_str(&paths_raw)
            .map_err(|err| MemoryError::Serialization(err.to_string()))?;
        entries.push(scrub_blackboard_entry(
            BlackboardEntry {
                id,
                batch_id,
                worktree_id,
                branch_name,
                classification,
                summary,
                affected_paths,
                archived,
                expires_at_ms: exp,
                created_at_ms: cr,
            },
            redactor,
        ));
    }
    Ok(entries)
}
