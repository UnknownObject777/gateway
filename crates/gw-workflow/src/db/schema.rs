use gw_core::{ProjectClassification, WorkflowScene};
use rusqlite::Row;

use crate::error::KanbanError;
use crate::model::{AskBlocker, AskResolution, CardPublicView, KanbanColumn};

pub(super) const CARDS_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS cards (
    id                    TEXT PRIMARY KEY,
    title                 TEXT NOT NULL,
    description           TEXT NOT NULL DEFAULT '',
    column_state          TEXT NOT NULL CHECK (column_state IN (
                              'backlog_ask', 'ready', 'in_progress', 'ai_review', 'human_gate', 'done'
                          )),
    scene                 TEXT NOT NULL CHECK (scene IN (
                              'ask', 'tutor', 'refactor', 'review', 'migration'
                          )),
    classification        TEXT NOT NULL CHECK (classification IN (
                              'public_L1', 'internal_L2', 'secret_L3'
                          )),
    depends_on_json       TEXT NOT NULL DEFAULT '[]',
    review_rejections     INTEGER NOT NULL DEFAULT 0,
    max_review_rejections INTEGER NOT NULL DEFAULT 3,
    ask_blocker_json      TEXT,
    ask_resolution_json   TEXT,
    origin_model_family   TEXT,
    lease_token_hash      TEXT,
    lease_worktree_id     TEXT,
    lease_expires_at_ms   INTEGER,
    lease_revoked_at_ms   INTEGER,
    created_at_ms         INTEGER NOT NULL,
    updated_at_ms         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cards_column_state ON cards (column_state, updated_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_cards_lease_hash ON cards (lease_token_hash);
";

pub(super) const SELECT_CARD_COLUMNS: &str = "
    id, title, description, column_state, scene, classification,
    depends_on_json, review_rejections, max_review_rejections,
    ask_blocker_json, ask_resolution_json, origin_model_family,
    lease_token_hash, lease_worktree_id, lease_expires_at_ms,
    lease_revoked_at_ms, created_at_ms, updated_at_ms
";

#[derive(Debug, Clone)]
pub(super) struct CardRecord {
    pub id: String,
    pub title: String,
    pub description: String,
    pub column_state: KanbanColumn,
    pub scene: WorkflowScene,
    pub classification: ProjectClassification,
    pub depends_on: Vec<String>,
    pub review_rejections: u32,
    pub max_review_rejections: u32,
    pub ask_blocker: Option<AskBlocker>,
    pub ask_resolution: Option<AskResolution>,
    pub origin_model_family: Option<String>,
    pub lease_token_hash: Option<String>,
    pub lease_worktree_id: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub lease_revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl CardRecord {
    pub(super) fn has_active_lease(&self, now_ms: i64) -> bool {
        self.lease_token_hash.is_some()
            && self.lease_revoked_at_ms.is_none()
            && self.column_state != KanbanColumn::Done
            && self.lease_expires_at_ms.is_some_and(|exp| exp > now_ms)
    }

    pub(super) fn has_unrevoked_lease_record(&self) -> bool {
        self.lease_token_hash.is_some() && self.lease_revoked_at_ms.is_none()
    }

    pub(super) fn into_public_view(self, is_unblocked: bool, now_ms: i64) -> CardPublicView {
        let has_active_lease = self.has_active_lease(now_ms);
        CardPublicView {
            id: self.id,
            title: self.title,
            description: self.description,
            column_state: self.column_state,
            scene: self.scene,
            classification: self.classification,
            depends_on: self.depends_on,
            is_unblocked,
            review_rejections: self.review_rejections,
            max_review_rejections: self.max_review_rejections,
            ask_blocker: self.ask_blocker,
            ask_resolution: self.ask_resolution,
            origin_model_family: self.origin_model_family,
            has_active_lease,
            lease_worktree_id: self.lease_worktree_id,
            lease_expires_at_ms: self.lease_expires_at_ms,
            lease_revoked_at_ms: self.lease_revoked_at_ms,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

pub(super) fn storage_err(err: &rusqlite::Error) -> KanbanError {
    KanbanError::Storage(err.to_string())
}

pub(super) fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

pub(super) fn row_to_card_record(row: &Row<'_>) -> Result<CardRecord, rusqlite::Error> {
    let col_raw: String = row.get(3)?;
    let scene_raw: String = row.get(4)?;
    let class_raw: String = row.get(5)?;
    let deps_raw: String = row.get(6)?;
    let rejections_i64: i64 = row.get(7)?;
    let max_rejections_i64: i64 = row.get(8)?;
    let blocker_raw: Option<String> = row.get(9)?;
    let resolution_raw: Option<String> = row.get(10)?;

    let column_state = KanbanColumn::parse(&col_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let scene = WorkflowScene::parse_header(&scene_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let classification = ProjectClassification::parse_header(&class_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let depends_on: Vec<String> = serde_json::from_str(&deps_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let ask_blocker: Option<AskBlocker> = blocker_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(err))
        })?;
    let ask_resolution: Option<AskResolution> = resolution_raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                10,
                rusqlite::types::Type::Text,
                Box::new(err),
            )
        })?;

    Ok(CardRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        column_state,
        scene,
        classification,
        depends_on,
        review_rejections: u32::try_from(rejections_i64.max(0)).unwrap_or(u32::MAX),
        max_review_rejections: u32::try_from(max_rejections_i64.max(1)).unwrap_or(u32::MAX),
        ask_blocker,
        ask_resolution,
        origin_model_family: row.get(11)?,
        lease_token_hash: row.get(12)?,
        lease_worktree_id: row.get(13)?,
        lease_expires_at_ms: row.get(14)?,
        lease_revoked_at_ms: row.get(15)?,
        created_at_ms: row.get(16)?,
        updated_at_ms: row.get(17)?,
    })
}
