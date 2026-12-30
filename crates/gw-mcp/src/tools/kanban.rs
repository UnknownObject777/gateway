use gw_core::WorkflowScene;
use gw_workflow::{
    AskChoice, BlockCardInput, ClaimCardInput, CompleteCardInput, KanbanColumn, KanbanError,
    KanbanStore, LeaseError, MoveCardInput, ReadyCardsList,
};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;
use serde_json::json;

use super::ControlPlaneService;

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(crate = "rmcp::schemars")]
pub(crate) enum McpWorkflowScene {
    Ask,
    Tutor,
    Refactor,
    Review,
    Migration,
}

impl From<McpWorkflowScene> for WorkflowScene {
    fn from(value: McpWorkflowScene) -> Self {
        match value {
            McpWorkflowScene::Ask => Self::Ask,
            McpWorkflowScene::Tutor => Self::Tutor,
            McpWorkflowScene::Refactor => Self::Refactor,
            McpWorkflowScene::Review => Self::Review,
            McpWorkflowScene::Migration => Self::Migration,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(crate = "rmcp::schemars")]
pub(crate) enum McpKanbanColumn {
    BacklogAsk,
    Ready,
    InProgress,
    AiReview,
    HumanGate,
    Done,
}

impl From<McpKanbanColumn> for KanbanColumn {
    fn from(value: McpKanbanColumn) -> Self {
        match value {
            McpKanbanColumn::BacklogAsk => Self::BacklogAsk,
            McpKanbanColumn::Ready => Self::Ready,
            McpKanbanColumn::InProgress => Self::InProgress,
            McpKanbanColumn::AiReview => Self::AiReview,
            McpKanbanColumn::HumanGate => Self::HumanGate,
            McpKanbanColumn::Done => Self::Done,
        }
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct McpAskChoice {
    #[schemars(length(min = 1))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}

impl From<McpAskChoice> for AskChoice {
    fn from(value: McpAskChoice) -> Self {
        Self {
            id: value.id,
            label: value.label,
            description: value.description,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BoardListReadyArgs {
    #[serde(default)]
    pub include_blocked: Option<bool>,
    #[serde(default)]
    pub scene: Option<McpWorkflowScene>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BoardClaimArgs {
    #[schemars(length(min = 1))]
    pub card_id: String,
    #[schemars(length(min = 1))]
    pub worktree_id: String,
    #[serde(default)]
    pub origin_model_family: Option<String>,
    #[serde(default)]
    pub lease_ttl_ms: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BoardMoveArgs {
    #[schemars(length(min = 1))]
    pub card_id: String,
    pub target_column: McpKanbanColumn,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub origin_model_family: Option<String>,
    #[serde(default)]
    pub review_rejected: Option<bool>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BoardBlockArgs {
    #[schemars(length(min = 1))]
    pub card_id: String,
    #[schemars(length(min = 1))]
    pub question: String,
    #[serde(default)]
    pub choices: Vec<McpAskChoice>,
    #[serde(default)]
    pub allow_freeform: Option<bool>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BoardCompleteArgs {
    #[schemars(length(min = 1))]
    pub card_id: String,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

impl ControlPlaneService {
    pub(super) fn kanban_router() -> ToolRouter<Self> {
        Self::kanban_tool_router()
    }
}

#[tool_router(router = kanban_tool_router)]
impl ControlPlaneService {
    #[tool(
        name = "board_list_ready",
        description = "List claimable ready cards (all dependencies done) from Thin Kanban, optionally including blocked cards or filtering by scene."
    )]
    async fn board_list_ready(
        &self,
        Parameters(args): Parameters<BoardListReadyArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Thin Kanban store is not attached",
            ));
        };
        let scene = args.scene.map(WorkflowScene::from);
        let include_blocked = args.include_blocked.unwrap_or(false);
        let res = tokio::task::spawn_blocking(move || {
            store.list_ready(scene, include_blocked, KanbanStore::current_time_ms())
        })
        .await;

        Ok(match res {
            Ok(Ok(list)) => {
                let redactor = self.control_plane.redactor();
                let scrubbed = ReadyCardsList {
                    cards: list.cards.iter().map(|c| c.scrubbed(redactor)).collect(),
                    blocked_count: list.blocked_count,
                    blocked_cards: list
                        .blocked_cards
                        .iter()
                        .map(|c| c.scrubbed(redactor))
                        .collect(),
                };
                match serde_json::to_value(scrubbed) {
                    Ok(val) => CallToolResult::structured(val),
                    Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
                }
            }
            Ok(Err(err)) => self.structured_tool_error(kanban_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }

    #[tool(
        name = "board_claim",
        description = "Claim an unblocked ready Thin Kanban card, returning the card and a one-time Card Lease token."
    )]
    async fn board_claim(
        &self,
        Parameters(args): Parameters<BoardClaimArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Thin Kanban store is not attached",
            ));
        };
        let input = ClaimCardInput {
            card_id: args.card_id,
            worktree_id: args.worktree_id,
            origin_model_family: args.origin_model_family,
            lease_ttl_ms: args.lease_ttl_ms,
        };
        let res = tokio::task::spawn_blocking(move || {
            store.claim_card(input, KanbanStore::current_time_ms())
        })
        .await;

        Ok(match res {
            Ok(Ok((card, raw_lease_token))) => {
                let redactor = self.control_plane.redactor();
                // CRITICAL SecretRedactor ordering (SPEC §3.1):
                // 1. Scrub all non-token card fields before assembling payload.
                let scrubbed_card = card.scrubbed(redactor);
                // 2. Construct and serialize the one-time response payload containing the raw token.
                let payload = json!({
                    "card": scrubbed_card,
                    "lease_token": raw_lease_token,
                });
                let serialized_ok = serde_json::to_string(&payload);
                // 3. Register raw_lease_token with SecretRedactor immediately after building response.
                if let Err(err) = redactor.register_secret(&raw_lease_token) {
                    tracing::warn!(error = %err, "failed to register issued lease token in SecretRedactor");
                }
                match serialized_ok {
                    Ok(_) => CallToolResult::structured(payload),
                    Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
                }
            }
            Ok(Err(err)) => self.structured_tool_error(kanban_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }

    #[tool(
        name = "board_move",
        description = "Move a Thin Kanban card between columns (requires lease_token when moving out of in_progress or ai_review)."
    )]
    async fn board_move(
        &self,
        Parameters(args): Parameters<BoardMoveArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Thin Kanban store is not attached",
            ));
        };
        let was_review_rejected = args.review_rejected.unwrap_or(false);
        let raw_reason = args.reason.clone();
        let input = MoveCardInput {
            card_id: args.card_id,
            target_column: KanbanColumn::from(args.target_column),
            lease_token: args.lease_token,
            origin_model_family: args.origin_model_family,
            review_rejected: was_review_rejected,
            reason: args.reason,
            operator_override: false,
        };
        let res = tokio::task::spawn_blocking(move || {
            let now = KanbanStore::current_time_ms();
            let prev_wt = store
                .get_card(&input.card_id, now)
                .ok()
                .and_then(|c| c.lease_worktree_id);
            store.move_card(input, now).map(|card| (card, prev_wt))
        })
        .await;

        Ok(match res {
            Ok(Ok((card, prev_wt))) => {
                if was_review_rejected {
                    self.emit_kanban_review_rejected(&card, raw_reason.as_deref());
                } else if card.column_state == KanbanColumn::Done {
                    self.emit_kanban_card_completed(
                        &card,
                        prev_wt.as_deref(),
                        raw_reason.as_deref(),
                    );
                }
                let scrubbed = card.scrubbed(self.control_plane.redactor());
                match serde_json::to_value(json!({ "card": scrubbed })) {
                    Ok(val) => CallToolResult::structured(val),
                    Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
                }
            }
            Ok(Err(err)) => self.structured_tool_error(kanban_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }

    #[tool(
        name = "board_block",
        description = "Move a Thin Kanban card to backlog_ask with a structured AskBlocker prompt and revoke any active lease."
    )]
    async fn board_block(
        &self,
        Parameters(args): Parameters<BoardBlockArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Thin Kanban store is not attached",
            ));
        };
        let input = BlockCardInput {
            card_id: args.card_id,
            question: args.question,
            choices: args.choices.into_iter().map(AskChoice::from).collect(),
            allow_freeform: args.allow_freeform.unwrap_or(false),
            reason: args.reason,
            lease_token: args.lease_token,
            operator_override: false,
        };
        let res = tokio::task::spawn_blocking(move || {
            store.block_card(input, KanbanStore::current_time_ms())
        })
        .await;

        Ok(match res {
            Ok(Ok(card)) => {
                let scrubbed = card.scrubbed(self.control_plane.redactor());
                match serde_json::to_value(json!({ "card": scrubbed })) {
                    Ok(val) => CallToolResult::structured(val),
                    Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
                }
            }
            Ok(Err(err)) => self.structured_tool_error(kanban_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }

    #[tool(
        name = "board_complete",
        description = "Complete a Thin Kanban card into done, revoking its Card Lease immediately and promoting unblocked dependents."
    )]
    async fn board_complete(
        &self,
        Parameters(args): Parameters<BoardCompleteArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Thin Kanban store is not attached",
            ));
        };
        let summary = args
            .summary
            .as_deref()
            .map(|s| self.control_plane.redact_str(s));
        let input = CompleteCardInput {
            card_id: args.card_id,
            lease_token: args.lease_token,
            operator_override: false,
        };
        let res = tokio::task::spawn_blocking(move || {
            let now = KanbanStore::current_time_ms();
            let prev_wt = store
                .get_card(&input.card_id, now)
                .ok()
                .and_then(|c| c.lease_worktree_id);
            store.complete_card(input, now).map(|card| (card, prev_wt))
        })
        .await;

        Ok(match res {
            Ok(Ok((card, prev_wt))) => {
                self.emit_kanban_card_completed(&card, prev_wt.as_deref(), summary.as_deref());
                let scrubbed = card.scrubbed(self.control_plane.redactor());
                let mut obj = json!({ "card": scrubbed });
                if let Some(sum) = summary {
                    if let Some(map) = obj.as_object_mut() {
                        map.insert("summary".to_string(), json!(sum));
                    }
                }
                CallToolResult::structured(obj)
            }
            Ok(Err(err)) => self.structured_tool_error(kanban_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }
}

const fn kanban_error_kind(err: &KanbanError) -> &'static str {
    match err {
        KanbanError::InvalidInput(_)
        | KanbanError::SelfDependency(_)
        | KanbanError::UnknownDependency(_)
        | KanbanError::CycleDetected(_) => "invalid_input",
        KanbanError::NotFound(_) => "not_found",
        KanbanError::DuplicateCard(_) | KanbanError::ActiveLeaseExists(_) => "conflict",
        KanbanError::TerminalState(_)
        | KanbanError::IllegalTransition { .. }
        | KanbanError::ActiveBlocker(_)
        | KanbanError::DependencyBlocked(_) => "invalid_state",
        KanbanError::LeaseRequired => "lease_required",
        KanbanError::Lease(lease_err) => match lease_err {
            LeaseError::Invalid => "lease_invalid",
            LeaseError::Revoked => "lease_revoked",
            LeaseError::Expired => "lease_expired",
            LeaseError::CardMismatch { .. } => "lease_mismatch",
            LeaseError::Storage(_) => "storage_error",
        },
        KanbanError::HeterogeneousReviewUnavailable { .. } => "heterogeneous_review_unavailable",
        KanbanError::Storage(_) => "storage_error",
        KanbanError::Serialization(_) => "serialization_error",
    }
}
