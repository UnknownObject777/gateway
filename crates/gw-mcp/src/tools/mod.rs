mod kanban;
mod logs_and_skills;
mod memory;
mod memory_sluice;

use gw_bots::GatewayRuntimeEvent;
use gw_memory::DistillationEvent;
use gw_workflow::CardPublicView;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    CallToolResult, Implementation, ProtocolVersion, ServerCapabilities, ServerInfo,
};
use rmcp::{tool_handler, ServerHandler};
use serde_json::json;

use crate::ControlPlane;

#[derive(Debug, Clone)]
pub(crate) struct ControlPlaneService {
    control_plane: ControlPlane,
    tool_router: ToolRouter<Self>,
}

impl ControlPlaneService {
    pub(crate) fn new(control_plane: ControlPlane) -> Self {
        let mut tool_router = Self::base_router();
        if control_plane.kanban().is_some() {
            tool_router.merge(Self::kanban_router());
        }
        if control_plane.log_archive().is_some() {
            tool_router.merge(Self::archive_router());
        }
        if control_plane.memory().is_some() {
            tool_router.merge(Self::memory_router());
        }
        Self {
            control_plane,
            tool_router,
        }
    }

    pub(super) fn structured_tool_error(&self, kind: &str, message: &str) -> CallToolResult {
        let scrubbed = self.control_plane.redact_str(message);
        CallToolResult::structured_error(json!({
            "error": scrubbed,
            "kind": kind,
        }))
    }

    pub(super) fn emit_kanban_review_rejected(
        &self,
        card: &CardPublicView,
        raw_reason: Option<&str>,
    ) {
        let redactor = self.control_plane.redactor();
        if let Some(bus) = self.control_plane.bot_events() {
            bus.publish_non_blocking(GatewayRuntimeEvent::kanban_review_rejected(
                &card.id,
                card.classification,
                card.review_rejections,
                raw_reason,
                redactor,
            ));
        }
        if let Some(worker) = self.control_plane.sleep_worker() {
            let _ = worker.enqueue_non_blocking(DistillationEvent::kanban_review_rejected(
                card.classification,
                card.scene,
                &card.title,
                raw_reason,
                card.updated_at_ms,
                redactor,
            ));
        }
    }

    pub(super) fn emit_kanban_card_completed(
        &self,
        card: &CardPublicView,
        worktree_id: Option<&str>,
        summary: Option<&str>,
    ) {
        let redactor = self.control_plane.redactor();
        let resolved_wt = worktree_id.or(card.lease_worktree_id.as_deref());
        if let Some(bus) = self.control_plane.bot_events() {
            bus.publish_non_blocking(GatewayRuntimeEvent::kanban_card_completed(
                &card.id,
                resolved_wt,
                card.classification,
                redactor,
            ));
        }
        if let Some(worker) = self.control_plane.sleep_worker() {
            let _ = worker.enqueue_non_blocking(DistillationEvent::kanban_card_completed(
                card.classification,
                card.scene,
                &card.title,
                summary,
                card.updated_at_ms,
                redactor,
            ));
        }
    }
}

#[allow(clippy::unused_async_trait_impl)]
#[tool_handler]
impl ServerHandler for ControlPlaneService {
    fn get_info(&self) -> ServerInfo {
        let mut exposed = vec!["gateway_health", "skills_list", "skills_read"];
        if self.control_plane.kanban().is_some() {
            exposed.extend([
                "board_list_ready",
                "board_claim",
                "board_move",
                "board_block",
                "board_complete",
            ]);
        }
        if self.control_plane.log_archive().is_some() {
            exposed.push("inspect_archived_log");
        }
        if self.control_plane.memory().is_some() {
            exposed.extend([
                "memory_search",
                "memory_record",
                "blackboard_post",
                "blackboard_list",
            ]);
        }
        ServerInfo {
            protocol_version: ProtocolVersion::LATEST,
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            server_info: Implementation {
                name: "agentic-ai-gateway".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            },
            instructions: Some(format!(
                "Agentic AI Gateway Control Plane exposing: {}.",
                exposed.join(", ")
            )),
        }
    }
}
