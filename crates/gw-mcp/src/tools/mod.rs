mod kanban;
mod logs_and_skills;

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
