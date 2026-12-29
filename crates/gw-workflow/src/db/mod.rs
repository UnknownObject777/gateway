mod queries;
mod schema;
mod transitions;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gw_core::WorkflowScene;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

use crate::error::{KanbanError, LeaseError};
use crate::lease::{generate_lease_token, hash_lease_token, validate_lease_ttl_ms};
use crate::model::{
    AskBlocker, AskResolution, BlockCardInput, BoardSnapshot, CardLeaseContext, CardPublicView,
    ClaimCardInput, CompleteCardInput, CreateCardInput, KanbanColumn, MoveCardInput,
    ReadyCardsList, ResolveBlockInput, DEFAULT_MAX_REVIEW_REJECTIONS,
};

use self::queries::{
    are_deps_done, auto_promote_dependents, fetch_all_cards, fetch_card_opt, fetch_card_required,
    load_column_states, normalize_depends_on, validate_dependencies_and_cycles,
};
use self::schema::{
    normalize_optional_text, row_to_card_record, storage_err, CARDS_SCHEMA_SQL, SELECT_CARD_COLUMNS,
};
use self::transitions::{
    build_rejection_cap_blocker, enforce_transition_lease, evaluate_lease_record,
};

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

        enforce_transition_lease(
            &tx,
            &card,
            input.lease_token.as_deref(),
            input.operator_override,
            matches!(
                card.column_state,
                KanbanColumn::InProgress | KanbanColumn::AiReview
            ),
            now_ms,
        )?;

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

        enforce_transition_lease(
            &tx,
            &card,
            input.lease_token.as_deref(),
            input.operator_override,
            matches!(
                card.column_state,
                KanbanColumn::InProgress | KanbanColumn::AiReview
            ) || card.has_unrevoked_lease_record(),
            now_ms,
        )?;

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

        enforce_transition_lease(
            &tx,
            &card,
            lease_token.as_deref(),
            operator_override,
            card.column_state == KanbanColumn::AiReview || card.has_unrevoked_lease_record(),
            now_ms,
        )?;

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
