use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gw_core::{ProjectClassification, WorkflowScene};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use uuid::Uuid;

use crate::error::{KanbanError, LeaseError};
use crate::lease::{generate_lease_token, hash_lease_token, validate_lease_ttl_ms};
use crate::model::{
    AskBlocker, AskChoice, AskResolution, BlockCardInput, BoardSnapshot, CardLeaseContext,
    CardPublicView, ClaimCardInput, CompleteCardInput, CreateCardInput, KanbanColumn,
    MoveCardInput, ReadyCardsList, ResolveBlockInput, DEFAULT_MAX_REVIEW_REJECTIONS,
};

const CARDS_SCHEMA_SQL: &str = r"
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

const SELECT_CARD_COLUMNS: &str = "
    id, title, description, column_state, scene, classification,
    depends_on_json, review_rejections, max_review_rejections,
    ask_blocker_json, ask_resolution_json, origin_model_family,
    lease_token_hash, lease_worktree_id, lease_expires_at_ms,
    lease_revoked_at_ms, created_at_ms, updated_at_ms
";

#[derive(Debug, Clone)]
struct CardRecord {
    id: String,
    title: String,
    description: String,
    column_state: KanbanColumn,
    scene: WorkflowScene,
    classification: ProjectClassification,
    depends_on: Vec<String>,
    review_rejections: u32,
    max_review_rejections: u32,
    ask_blocker: Option<AskBlocker>,
    ask_resolution: Option<AskResolution>,
    origin_model_family: Option<String>,
    lease_token_hash: Option<String>,
    lease_worktree_id: Option<String>,
    lease_expires_at_ms: Option<i64>,
    lease_revoked_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl CardRecord {
    fn has_active_lease(&self, now_ms: i64) -> bool {
        self.lease_token_hash.is_some()
            && self.lease_revoked_at_ms.is_none()
            && self.column_state != KanbanColumn::Done
            && self.lease_expires_at_ms.is_some_and(|exp| exp > now_ms)
    }

    fn has_unrevoked_lease_record(&self) -> bool {
        self.lease_token_hash.is_some() && self.lease_revoked_at_ms.is_none()
    }

    fn into_public_view(self, is_unblocked: bool, now_ms: i64) -> CardPublicView {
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

/// Persistent SQLite-backed `Thin Kanban` state machine and `Card Lease` store.
#[derive(Clone)]
pub struct KanbanStore {
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for KanbanStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KanbanStore").finish_non_exhaustive()
    }
}

impl KanbanStore {
    /// Opens or initializes the `cards` table at `sqlite_path` in WAL mode.
    pub fn open(sqlite_path: &Path) -> Result<Self, KanbanError> {
        if let Some(parent) = sqlite_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    KanbanError::Storage(format!(
                        "failed to create sqlite directory '{}': {err}",
                        parent.display()
                    ))
                })?;
            }
        }
        let conn = Connection::open(sqlite_path).map_err(|err| {
            KanbanError::Storage(format!(
                "failed to open sqlite db '{}': {err}",
                sqlite_path.display()
            ))
        })?;
        Self::from_connection(conn)
    }

    /// Opens an isolated in-memory SQLite `KanbanStore` for deterministic unit tests.
    pub fn open_in_memory() -> Result<Self, KanbanError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            KanbanError::Storage(format!("failed to open in-memory sqlite: {err}"))
        })?;
        Self::from_connection(conn)
    }

    /// Returns current UTC Unix epoch timestamp in milliseconds.
    #[must_use]
    pub fn current_time_ms() -> i64 {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        i64::try_from(millis).unwrap_or(i64::MAX)
    }

    fn from_connection(conn: Connection) -> Result<Self, KanbanError> {
        // PRAGMA busy_timeout MUST precede journal_mode = WAL on shared databases.
        conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
            .map_err(|err| KanbanError::Storage(format!("sqlite pragma setup failed: {err}")))?;
        conn.execute_batch(CARDS_SCHEMA_SQL)
            .map_err(|err| KanbanError::Storage(format!("sqlite schema setup failed: {err}")))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, KanbanError> {
        self.conn.lock().map_err(|_| {
            KanbanError::Storage("kanban sqlite connection mutex poisoned".to_string())
        })
    }

    /// Creates a new card after validating title, initial column, dependencies, and acyclicity.
    pub fn create_card(
        &self,
        input: CreateCardInput,
        now_ms: i64,
    ) -> Result<CardPublicView, KanbanError> {
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(KanbanError::InvalidInput(
                "card title must not be empty".to_string(),
            ));
        }

        let card_id = match input.id {
            Some(raw_id) => {
                let trimmed = raw_id.trim().to_string();
                if trimmed.is_empty() {
                    return Err(KanbanError::InvalidInput(
                        "explicit card id must not be empty".to_string(),
                    ));
                }
                trimmed
            }
            None => format!("card_{}", Uuid::new_v4().simple()),
        };

        let column_state = input.column_state.unwrap_or(KanbanColumn::Ready);
        if !matches!(column_state, KanbanColumn::BacklogAsk | KanbanColumn::Ready) {
            return Err(KanbanError::InvalidInput(format!(
                "new card initial column_state must be 'backlog_ask' or 'ready' (got '{column_state}')"
            )));
        }

        let max_review_rejections = input
            .max_review_rejections
            .unwrap_or(DEFAULT_MAX_REVIEW_REJECTIONS);
        if max_review_rejections == 0 {
            return Err(KanbanError::InvalidInput(
                "max_review_rejections must be >= 1".to_string(),
            ));
        }

        let depends_on = normalize_depends_on(&input.depends_on)?;
        let origin_model_family = normalize_optional_text(input.origin_model_family);

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        if fetch_card_opt(&tx, &card_id)?.is_some() {
            return Err(KanbanError::DuplicateCard(card_id));
        }

        validate_dependencies_and_cycles(&tx, &card_id, &depends_on)?;
        let depends_on_json = serde_json::to_string(&depends_on)
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;

        tx.execute(
            "INSERT INTO cards (
                id, title, description, column_state, scene, classification,
                depends_on_json, review_rejections, max_review_rejections,
                ask_blocker_json, ask_resolution_json, origin_model_family,
                lease_token_hash, lease_worktree_id, lease_expires_at_ms,
                lease_revoked_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, 0, ?8,
                NULL, NULL, ?9,
                NULL, NULL, NULL,
                NULL, ?10, ?10
             )",
            params![
                card_id,
                title,
                input.description,
                column_state.as_str(),
                input.scene.as_header_value(),
                input.classification.as_header_value(),
                depends_on_json,
                i64::from(max_review_rejections),
                origin_model_family,
                now_ms,
            ],
        )
        .map_err(|err| storage_err(&err))?;

        let record = fetch_card_required(&tx, &card_id)?;
        let states = load_column_states(&tx)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        let unblocked = are_deps_done(&record.depends_on, &states);
        Ok(record.into_public_view(unblocked, now_ms))
    }

    /// Fetches a single card's sanitized public view.
    pub fn get_card(&self, card_id: &str, now_ms: i64) -> Result<CardPublicView, KanbanError> {
        let conn = self.lock_conn()?;
        let record = fetch_card_required(&conn, card_id)?;
        let states = load_column_states(&conn)?;
        let unblocked = are_deps_done(&record.depends_on, &states);
        Ok(record.into_public_view(unblocked, now_ms))
    }

    /// Returns `true` iff the card is in `ready` and every prerequisite in `depends_on` is `done`.
    pub fn is_ready_unblocked(&self, card_id: &str) -> Result<bool, KanbanError> {
        let conn = self.lock_conn()?;
        let record = fetch_card_required(&conn, card_id)?;
        if record.column_state != KanbanColumn::Ready {
            return Ok(false);
        }
        let states = load_column_states(&conn)?;
        Ok(are_deps_done(&record.depends_on, &states))
    }

    /// Lists claimable `ready` cards (dependencies all `done`), optionally filtered by `scene`
    /// and optionally including blocked `ready` cards alongside `blocked_count`.
    pub fn list_ready(
        &self,
        scene: Option<WorkflowScene>,
        include_blocked: bool,
        now_ms: i64,
    ) -> Result<ReadyCardsList, KanbanError> {
        let conn = self.lock_conn()?;
        let all_cards = fetch_all_cards(&conn)?;
        let states: HashMap<String, KanbanColumn> = all_cards
            .iter()
            .map(|c| (c.id.clone(), c.column_state))
            .collect();

        let mut cards = Vec::new();
        let mut blocked_cards = Vec::new();
        let mut blocked_count = 0usize;

        for card in all_cards {
            if card.column_state != KanbanColumn::Ready {
                continue;
            }
            if let Some(filter_scene) = scene {
                if card.scene != filter_scene {
                    continue;
                }
            }
            let unblocked = are_deps_done(&card.depends_on, &states);
            if unblocked {
                cards.push(card.into_public_view(true, now_ms));
            } else {
                blocked_count += 1;
                if include_blocked {
                    blocked_cards.push(card.into_public_view(false, now_ms));
                }
            }
        }

        Ok(ReadyCardsList {
            cards,
            blocked_count,
            blocked_cards,
        })
    }

    /// Returns all cards in sanitized form alongside per-column counts.
    pub fn board_snapshot(&self, now_ms: i64) -> Result<BoardSnapshot, KanbanError> {
        let conn = self.lock_conn()?;
        let all_cards = fetch_all_cards(&conn)?;
        let states: HashMap<String, KanbanColumn> = all_cards
            .iter()
            .map(|c| (c.id.clone(), c.column_state))
            .collect();

        let mut counts: BTreeMap<KanbanColumn, usize> =
            KanbanColumn::ALL.into_iter().map(|col| (col, 0)).collect();
        let mut views = Vec::with_capacity(all_cards.len());

        for card in all_cards {
            if let Some(slot) = counts.get_mut(&card.column_state) {
                *slot += 1;
            }
            let unblocked = are_deps_done(&card.depends_on, &states);
            views.push(card.into_public_view(unblocked, now_ms));
        }

        Ok(BoardSnapshot {
            cards: views,
            counts,
        })
    }

    /// Atomically claims a `ready` unblocked card, moves it to `in_progress`, stores only the
    /// SHA-256 hash of the generated lease token, and returns `(CardPublicView, raw_lease_token)`.
    pub fn claim_card(
        &self,
        input: ClaimCardInput,
        now_ms: i64,
    ) -> Result<(CardPublicView, String), KanbanError> {
        let worktree_id = input.worktree_id.trim().to_string();
        if worktree_id.is_empty() {
            return Err(KanbanError::InvalidInput(
                "worktree_id must not be empty".to_string(),
            ));
        }
        let ttl_ms = validate_lease_ttl_ms(input.lease_ttl_ms)?;
        let origin_override = normalize_optional_text(input.origin_model_family);

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        let card = fetch_card_required(&tx, input.card_id.trim())?;
        if card.column_state == KanbanColumn::Done {
            return Err(KanbanError::TerminalState(card.id));
        }
        if card.column_state != KanbanColumn::Ready {
            return Err(KanbanError::IllegalTransition {
                from: card.column_state.as_str().to_string(),
                to: KanbanColumn::InProgress.as_str().to_string(),
            });
        }
        if card.has_active_lease(now_ms) {
            return Err(KanbanError::ActiveLeaseExists(card.id));
        }

        let states = load_column_states(&tx)?;
        if !are_deps_done(&card.depends_on, &states) {
            return Err(KanbanError::DependencyBlocked(card.id));
        }

        let raw_token = generate_lease_token();
        let token_hash = hash_lease_token(&raw_token);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let origin_model_family = origin_override.or(card.origin_model_family);

        tx.execute(
            "UPDATE cards
             SET column_state = 'in_progress',
                 origin_model_family = ?2,
                 lease_token_hash = ?3,
                 lease_worktree_id = ?4,
                 lease_expires_at_ms = ?5,
                 lease_revoked_at_ms = NULL,
                 updated_at_ms = ?6
             WHERE id = ?1",
            params![
                card.id,
                origin_model_family,
                token_hash,
                worktree_id,
                expires_at_ms,
                now_ms,
            ],
        )
        .map_err(|err| storage_err(&err))?;

        let updated = fetch_card_required(&tx, &card.id)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        Ok((updated.into_public_view(true, now_ms), raw_token))
    }

    /// Validates a raw `Card Lease` token via SHA-256 hash lookup.
    pub fn validate_lease(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> Result<CardLeaseContext, LeaseError> {
        if raw_token.is_empty() {
            return Err(LeaseError::Invalid);
        }
        let token_hash = hash_lease_token(raw_token);
        let conn = self.conn.lock().map_err(|_| {
            LeaseError::Storage("kanban sqlite connection mutex poisoned".to_string())
        })?;

        let sql = format!("SELECT {SELECT_CARD_COLUMNS} FROM cards WHERE lease_token_hash = ?1");
        let record = conn
            .query_row(&sql, params![token_hash], row_to_card_record)
            .optional()
            .map_err(|err| LeaseError::Storage(err.to_string()))?
            .ok_or(LeaseError::Invalid)?;

        evaluate_lease_record(&record, now_ms)
    }

    /// Transitions a card between columns, enforcing legal transitions, lease checks,
    /// `max_review_rejections` escalation, `done` lease revocation, and dependent promotion.
    pub fn move_card(
        &self,
        input: MoveCardInput,
        now_ms: i64,
    ) -> Result<CardPublicView, KanbanError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        let card = fetch_card_required(&tx, input.card_id.trim())?;
        if card.column_state == KanbanColumn::Done {
            return Err(KanbanError::TerminalState(card.id));
        }
        if !card.column_state.is_legal_transition(input.target_column) {
            return Err(KanbanError::IllegalTransition {
                from: card.column_state.as_str().to_string(),
                to: input.target_column.as_str().to_string(),
            });
        }
        if card.column_state == KanbanColumn::BacklogAsk
            && input.target_column == KanbanColumn::Ready
            && card.ask_blocker.is_some()
        {
            return Err(KanbanError::ActiveBlocker(card.id));
        }

        if !input.operator_override {
            let requires_lease = matches!(
                card.column_state,
                KanbanColumn::InProgress | KanbanColumn::AiReview
            );
            if requires_lease {
                let raw = input
                    .lease_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or(KanbanError::LeaseRequired)?;
                verify_card_lease(&tx, &card, raw, now_ms)?;
            } else if let Some(raw) = input.lease_token.as_deref() {
                verify_card_lease(&tx, &card, raw, now_ms)?;
            }
        }

        let origin_model_family =
            normalize_optional_text(input.origin_model_family).or(card.origin_model_family.clone());

        let is_review_rejection = card.column_state == KanbanColumn::AiReview
            && input.target_column == KanbanColumn::InProgress;

        let mut next_column = input.target_column;
        let mut next_rejections = card.review_rejections;
        let mut next_blocker = card.ask_blocker.clone();
        let mut next_revoked_at = card.lease_revoked_at_ms;

        if is_review_rejection {
            let _ = input.review_rejected;
            next_rejections = next_rejections.saturating_add(1);
            if next_rejections >= card.max_review_rejections {
                next_column = KanbanColumn::BacklogAsk;
                next_blocker = Some(build_rejection_cap_blocker(
                    next_rejections,
                    card.max_review_rejections,
                    input.reason,
                    now_ms,
                ));
                if card.has_unrevoked_lease_record() {
                    next_revoked_at = Some(now_ms);
                }
            }
        } else if matches!(
            next_column,
            KanbanColumn::Done | KanbanColumn::Ready | KanbanColumn::BacklogAsk
        ) && card.has_unrevoked_lease_record()
        {
            next_revoked_at = Some(now_ms);
        }

        let blocker_json = next_blocker
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;

        tx.execute(
            "UPDATE cards
             SET column_state = ?2,
                 review_rejections = ?3,
                 ask_blocker_json = ?4,
                 origin_model_family = ?5,
                 lease_revoked_at_ms = ?6,
                 updated_at_ms = ?7
             WHERE id = ?1",
            params![
                card.id,
                next_column.as_str(),
                i64::from(next_rejections),
                blocker_json,
                origin_model_family,
                next_revoked_at,
                now_ms,
            ],
        )
        .map_err(|err| storage_err(&err))?;

        if next_column == KanbanColumn::Done {
            auto_promote_dependents(&tx, now_ms)?;
        }

        let updated = fetch_card_required(&tx, &card.id)?;
        let states = load_column_states(&tx)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        let unblocked = are_deps_done(&updated.depends_on, &states);
        Ok(updated.into_public_view(unblocked, now_ms))
    }

    /// Moves a card to `backlog_ask` with a structured `AskBlocker` and revokes any active lease.
    pub fn block_card(
        &self,
        input: BlockCardInput,
        now_ms: i64,
    ) -> Result<CardPublicView, KanbanError> {
        let question = input.question.trim().to_string();
        if question.is_empty() {
            return Err(KanbanError::InvalidInput(
                "block_card question must not be empty".to_string(),
            ));
        }
        if input.choices.is_empty() && !input.allow_freeform {
            return Err(KanbanError::InvalidInput(
                "block_card must provide at least one choice or set allow_freeform = true"
                    .to_string(),
            ));
        }
        for choice in &input.choices {
            if choice.id.trim().is_empty() || choice.label.trim().is_empty() {
                return Err(KanbanError::InvalidInput(
                    "ask blocker choice id and label must not be empty".to_string(),
                ));
            }
        }

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        let card = fetch_card_required(&tx, input.card_id.trim())?;
        if card.column_state == KanbanColumn::Done {
            return Err(KanbanError::TerminalState(card.id));
        }
        if !card
            .column_state
            .is_legal_transition(KanbanColumn::BacklogAsk)
        {
            return Err(KanbanError::IllegalTransition {
                from: card.column_state.as_str().to_string(),
                to: KanbanColumn::BacklogAsk.as_str().to_string(),
            });
        }

        if !input.operator_override {
            if card.has_active_lease(now_ms) {
                let raw = input
                    .lease_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or(KanbanError::LeaseRequired)?;
                verify_card_lease(&tx, &card, raw, now_ms)?;
            } else if let Some(raw) = input.lease_token.as_deref() {
                verify_card_lease(&tx, &card, raw, now_ms)?;
            }
        }

        let blocker = AskBlocker {
            question,
            choices: input.choices,
            allow_freeform: input.allow_freeform,
            reason: normalize_optional_text(input.reason),
            created_at_ms: now_ms,
        };
        let blocker_json = serde_json::to_string(&blocker)
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;

        let next_revoked_at = if card.has_unrevoked_lease_record() {
            Some(now_ms)
        } else {
            card.lease_revoked_at_ms
        };

        tx.execute(
            "UPDATE cards
             SET column_state = 'backlog_ask',
                 ask_blocker_json = ?2,
                 lease_revoked_at_ms = ?3,
                 updated_at_ms = ?4
             WHERE id = ?1",
            params![card.id, blocker_json, next_revoked_at, now_ms],
        )
        .map_err(|err| storage_err(&err))?;

        let updated = fetch_card_required(&tx, &card.id)?;
        let states = load_column_states(&tx)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        let unblocked = are_deps_done(&updated.depends_on, &states);
        Ok(updated.into_public_view(unblocked, now_ms))
    }

    /// Clears an active `AskBlocker`, records `AskResolution`, moves to `target_column` (default `ready`),
    /// and resets `review_rejections = 0` when resolving `"reset_and_retry"`.
    pub fn resolve_block(
        &self,
        input: ResolveBlockInput,
        now_ms: i64,
    ) -> Result<CardPublicView, KanbanError> {
        let selected_choice_id = normalize_optional_text(input.selected_choice_id);
        let freeform_answer = normalize_optional_text(input.freeform_answer);
        if selected_choice_id.is_none() && freeform_answer.is_none() {
            return Err(KanbanError::InvalidInput(
                "resolve_block requires selected_choice_id or freeform_answer".to_string(),
            ));
        }

        let target_column = input.target_column.unwrap_or(KanbanColumn::Ready);
        if !matches!(
            target_column,
            KanbanColumn::Ready | KanbanColumn::HumanGate | KanbanColumn::Done
        ) {
            return Err(KanbanError::IllegalTransition {
                from: KanbanColumn::BacklogAsk.as_str().to_string(),
                to: target_column.as_str().to_string(),
            });
        }

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        let card = fetch_card_required(&tx, input.card_id.trim())?;
        if card.column_state == KanbanColumn::Done {
            return Err(KanbanError::TerminalState(card.id));
        }
        if card.column_state != KanbanColumn::BacklogAsk {
            return Err(KanbanError::IllegalTransition {
                from: card.column_state.as_str().to_string(),
                to: target_column.as_str().to_string(),
            });
        }

        if let Some(ref blocker) = card.ask_blocker {
            if let Some(ref choice_id) = selected_choice_id {
                if !blocker.choices.is_empty()
                    && !blocker.choices.iter().any(|c| c.id == *choice_id)
                {
                    return Err(KanbanError::InvalidInput(format!(
                        "unknown choice id '{choice_id}' for card '{}'",
                        card.id
                    )));
                }
            } else if !blocker.allow_freeform {
                return Err(KanbanError::InvalidInput(
                    "freeform_answer is disabled for this ask blocker".to_string(),
                ));
            }
        }

        let resolution = AskResolution {
            selected_choice_id: selected_choice_id.clone(),
            freeform_answer,
            resolved_at_ms: now_ms,
        };
        let resolution_json = serde_json::to_string(&resolution)
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;

        let next_rejections = if selected_choice_id.as_deref() == Some("reset_and_retry") {
            0
        } else {
            card.review_rejections
        };
        let next_revoked_at =
            if target_column == KanbanColumn::Done && card.has_unrevoked_lease_record() {
                Some(now_ms)
            } else {
                card.lease_revoked_at_ms
            };

        tx.execute(
            "UPDATE cards
             SET column_state = ?2,
                 review_rejections = ?3,
                 ask_blocker_json = NULL,
                 ask_resolution_json = ?4,
                 lease_revoked_at_ms = ?5,
                 updated_at_ms = ?6
             WHERE id = ?1",
            params![
                card.id,
                target_column.as_str(),
                i64::from(next_rejections),
                resolution_json,
                next_revoked_at,
                now_ms,
            ],
        )
        .map_err(|err| storage_err(&err))?;

        if target_column == KanbanColumn::Done {
            auto_promote_dependents(&tx, now_ms)?;
        }

        let updated = fetch_card_required(&tx, &card.id)?;
        let states = load_column_states(&tx)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        let unblocked = are_deps_done(&updated.depends_on, &states);
        Ok(updated.into_public_view(unblocked, now_ms))
    }

    /// Completes a card from `ai_review` or `human_gate` to `done`, immediately revoking any lease
    /// and auto-promoting unblocked `backlog_ask` dependents.
    pub fn complete_card(
        &self,
        input: CompleteCardInput,
        now_ms: i64,
    ) -> Result<CardPublicView, KanbanError> {
        let CompleteCardInput {
            card_id,
            lease_token,
            operator_override,
        } = input;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| storage_err(&err))?;

        let card = fetch_card_required(&tx, card_id.trim())?;
        if card.column_state == KanbanColumn::Done {
            return Err(KanbanError::TerminalState(card.id));
        }
        if !card.column_state.is_legal_transition(KanbanColumn::Done) {
            return Err(KanbanError::IllegalTransition {
                from: card.column_state.as_str().to_string(),
                to: KanbanColumn::Done.as_str().to_string(),
            });
        }

        if !operator_override {
            if card.has_active_lease(now_ms) {
                let raw = lease_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or(KanbanError::LeaseRequired)?;
                verify_card_lease(&tx, &card, raw, now_ms)?;
            } else if let Some(raw) = lease_token.as_deref() {
                verify_card_lease(&tx, &card, raw, now_ms)?;
            }
        }

        let next_revoked_at = if card.has_unrevoked_lease_record() {
            Some(now_ms)
        } else {
            card.lease_revoked_at_ms
        };

        tx.execute(
            "UPDATE cards
             SET column_state = 'done',
                 lease_revoked_at_ms = ?2,
                 updated_at_ms = ?3
             WHERE id = ?1",
            params![card.id, next_revoked_at, now_ms],
        )
        .map_err(|err| storage_err(&err))?;

        auto_promote_dependents(&tx, now_ms)?;

        let updated = fetch_card_required(&tx, &card.id)?;
        let states = load_column_states(&tx)?;
        tx.commit().map_err(|err| storage_err(&err))?;

        let unblocked = are_deps_done(&updated.depends_on, &states);
        Ok(updated.into_public_view(unblocked, now_ms))
    }
}

fn storage_err(err: &rusqlite::Error) -> KanbanError {
    KanbanError::Storage(err.to_string())
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn normalize_depends_on(raw: &[String]) -> Result<Vec<String>, KanbanError> {
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(raw.len());
    for dep in raw {
        let trimmed = dep.trim();
        if trimmed.is_empty() {
            return Err(KanbanError::InvalidInput(
                "depends_on entries must not be empty".to_string(),
            ));
        }
        if seen.insert(trimmed.to_string()) {
            deduped.push(trimmed.to_string());
        }
    }
    Ok(deduped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DfsMark {
    Visiting,
    Visited,
}

fn dfs_cycle_check(
    node: &str,
    graph: &HashMap<String, Vec<String>>,
    marks: &mut HashMap<String, DfsMark>,
) -> Result<(), KanbanError> {
    match marks.get(node).copied() {
        Some(DfsMark::Visiting) => return Err(KanbanError::CycleDetected(node.to_string())),
        Some(DfsMark::Visited) => return Ok(()),
        None => {}
    }
    marks.insert(node.to_string(), DfsMark::Visiting);
    if let Some(neighbors) = graph.get(node) {
        for next in neighbors {
            dfs_cycle_check(next, graph, marks)?;
        }
    }
    marks.insert(node.to_string(), DfsMark::Visited);
    Ok(())
}

fn validate_dependencies_and_cycles(
    conn: &Connection,
    card_id: &str,
    depends_on: &[String],
) -> Result<(), KanbanError> {
    for dep in depends_on {
        if dep == card_id {
            return Err(KanbanError::SelfDependency(card_id.to_string()));
        }
    }

    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT id, depends_on_json FROM cards")
        .map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let deps_raw: String = row.get(1)?;
            Ok((id, deps_raw))
        })
        .map_err(|err| storage_err(&err))?;

    for item in rows {
        let (id, deps_raw) = item.map_err(|err| storage_err(&err))?;
        let deps: Vec<String> = serde_json::from_str(&deps_raw)
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;
        graph.insert(id, deps);
    }

    for dep in depends_on {
        if !graph.contains_key(dep) {
            return Err(KanbanError::UnknownDependency(dep.clone()));
        }
    }

    graph.insert(card_id.to_string(), depends_on.to_vec());

    let mut marks = HashMap::new();
    dfs_cycle_check(card_id, &graph, &mut marks)
}

fn verify_card_lease(
    conn: &Connection,
    card: &CardRecord,
    raw_token: &str,
    now_ms: i64,
) -> Result<(), KanbanError> {
    if raw_token.is_empty() {
        return Err(KanbanError::Lease(LeaseError::Invalid));
    }
    let presented_hash = hash_lease_token(raw_token);
    if card.lease_token_hash.as_deref() == Some(presented_hash.as_str()) {
        evaluate_lease_record(card, now_ms)?;
        return Ok(());
    }

    let owner_id: Option<String> = conn
        .query_row(
            "SELECT id FROM cards WHERE lease_token_hash = ?1",
            params![presented_hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| storage_err(&err))?;

    if let Some(actual_card_id) = owner_id {
        return Err(KanbanError::Lease(LeaseError::CardMismatch {
            expected_card_id: card.id.clone(),
            actual_card_id,
        }));
    }
    Err(KanbanError::Lease(LeaseError::Invalid))
}

fn evaluate_lease_record(card: &CardRecord, now_ms: i64) -> Result<CardLeaseContext, LeaseError> {
    if card.lease_revoked_at_ms.is_some() || card.column_state == KanbanColumn::Done {
        return Err(LeaseError::Revoked);
    }
    if card.lease_expires_at_ms.is_none_or(|exp| exp <= now_ms) {
        return Err(LeaseError::Expired);
    }
    let effective_scene = if card.column_state == KanbanColumn::AiReview {
        WorkflowScene::Review
    } else {
        card.scene
    };
    Ok(CardLeaseContext {
        card_id: card.id.clone(),
        column_state: card.column_state,
        effective_scene,
        classification: card.classification,
        worktree_id: card.lease_worktree_id.clone().unwrap_or_default(),
        origin_model_family: card.origin_model_family.clone(),
    })
}

fn build_rejection_cap_blocker(
    rejections: u32,
    max_rejections: u32,
    reason: Option<String>,
    now_ms: i64,
) -> AskBlocker {
    AskBlocker {
        question: format!(
            "Max AI review rejections reached ({rejections}/{max_rejections}); human decision required"
        ),
        choices: vec![
            AskChoice {
                id: "reset_and_retry".to_string(),
                label: "Reset rejections and retry".to_string(),
                description: Some(
                    "Reset review_rejections to 0 and move card back to ready.".to_string(),
                ),
            },
            AskChoice {
                id: "move_to_human_gate".to_string(),
                label: "Move to human gate".to_string(),
                description: Some(
                    "Route card directly to human_gate for manual inspection.".to_string(),
                ),
            },
            AskChoice {
                id: "archive".to_string(),
                label: "Archive card".to_string(),
                description: Some("Mark card done/archived without further retries.".to_string()),
            },
        ],
        allow_freeform: true,
        reason: normalize_optional_text(reason),
        created_at_ms: now_ms,
    }
}

fn auto_promote_dependents(conn: &Connection, now_ms: i64) -> Result<(), KanbanError> {
    let all_cards = fetch_all_cards(conn)?;
    let states: HashMap<String, KanbanColumn> = all_cards
        .iter()
        .map(|c| (c.id.clone(), c.column_state))
        .collect();

    for card in all_cards {
        if card.column_state == KanbanColumn::BacklogAsk
            && card.ask_blocker.is_none()
            && !card.depends_on.is_empty()
            && are_deps_done(&card.depends_on, &states)
        {
            conn.execute(
                "UPDATE cards SET column_state = 'ready', updated_at_ms = ?2 WHERE id = ?1",
                params![card.id, now_ms],
            )
            .map_err(|err| storage_err(&err))?;
        }
    }
    Ok(())
}

fn are_deps_done(depends_on: &[String], states: &HashMap<String, KanbanColumn>) -> bool {
    depends_on
        .iter()
        .all(|dep_id| states.get(dep_id).copied() == Some(KanbanColumn::Done))
}

fn load_column_states(conn: &Connection) -> Result<HashMap<String, KanbanColumn>, KanbanError> {
    let mut stmt = conn
        .prepare("SELECT id, column_state FROM cards")
        .map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let col_raw: String = row.get(1)?;
            Ok((id, col_raw))
        })
        .map_err(|err| storage_err(&err))?;

    let mut map = HashMap::new();
    for item in rows {
        let (id, col_raw) = item.map_err(|err| storage_err(&err))?;
        map.insert(id, KanbanColumn::parse(&col_raw)?);
    }
    Ok(map)
}

fn fetch_card_opt(conn: &Connection, card_id: &str) -> Result<Option<CardRecord>, KanbanError> {
    let sql = format!("SELECT {SELECT_CARD_COLUMNS} FROM cards WHERE id = ?1");
    conn.query_row(&sql, params![card_id], row_to_card_record)
        .optional()
        .map_err(|err| storage_err(&err))
}

fn fetch_card_required(conn: &Connection, card_id: &str) -> Result<CardRecord, KanbanError> {
    fetch_card_opt(conn, card_id)?.ok_or_else(|| KanbanError::NotFound(card_id.to_string()))
}

fn fetch_all_cards(conn: &Connection) -> Result<Vec<CardRecord>, KanbanError> {
    let sql = format!(
        "SELECT {SELECT_CARD_COLUMNS} FROM cards ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], row_to_card_record)
        .map_err(|err| storage_err(&err))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|err| storage_err(&err))?);
    }
    Ok(out)
}

fn row_to_card_record(row: &Row<'_>) -> Result<CardRecord, rusqlite::Error> {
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
