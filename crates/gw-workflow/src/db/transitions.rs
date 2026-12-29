use gw_core::WorkflowScene;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{KanbanError, LeaseError};
use crate::lease::hash_lease_token;
use crate::model::{AskBlocker, AskChoice, CardLeaseContext, KanbanColumn};

use super::schema::{normalize_optional_text, storage_err, CardRecord};

pub(super) fn enforce_transition_lease(
    conn: &Connection,
    card: &CardRecord,
    lease_token: Option<&str>,
    operator_override: bool,
    requires_lease: bool,
    now_ms: i64,
) -> Result<(), KanbanError> {
    if operator_override {
        return Ok(());
    }
    if requires_lease {
        let raw = lease_token
            .filter(|s| !s.is_empty())
            .ok_or(KanbanError::LeaseRequired)?;
        verify_card_lease(conn, card, raw, now_ms)?;
    } else if let Some(raw) = lease_token {
        verify_card_lease(conn, card, raw, now_ms)?;
    }
    Ok(())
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

pub(super) fn evaluate_lease_record(
    card: &CardRecord,
    now_ms: i64,
) -> Result<CardLeaseContext, LeaseError> {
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

pub(super) fn build_rejection_cap_blocker(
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
