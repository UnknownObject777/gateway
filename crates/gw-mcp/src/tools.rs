use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, Implementation, ProtocolVersion, ServerCapabilities, ServerInfo,
};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_handler, tool_router, ServerHandler};
use serde::Deserialize;
use serde_json::json;

use crate::ControlPlane;

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct GatewayHealthArgs {}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct SkillsListArgs {
    /// Optional case-insensitive substring filter applied to skill name and description.
    #[serde(default)]
    pub filter: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct SkillsReadArgs {
    /// Canonical skill directory name (e.g., 'tdd').
    #[schemars(length(min = 1))]
    pub name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ControlPlaneService {
    control_plane: ControlPlane,
    tool_router: ToolRouter<Self>,
}

impl ControlPlaneService {
    pub(crate) fn new(control_plane: ControlPlane) -> Self {
        Self {
            control_plane,
            tool_router: Self::tool_router(),
        }
    }

    fn structured_tool_error(&self, kind: &str, message: &str) -> CallToolResult {
        let scrubbed = self.control_plane.redact_str(message);
        CallToolResult::structured_error(json!({
            "error": scrubbed,
            "kind": kind,
        }))
    }
}

#[tool_router]
impl ControlPlaneService {
    #[tool(
        name = "gateway_health",
        description = "Return live gateway track health, circuit breaker states, and cumulative telemetry."
    )]
    async fn gateway_health(
        &self,
        _args: Parameters<GatewayHealthArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        Ok(match self.control_plane.gateway_health() {
            Ok(payload) => CallToolResult::structured(payload),
            Err(err) => self.structured_tool_error(err.kind(), &err.to_string()),
        })
    }

    #[tool(
        name = "skills_list",
        description = "List available SKILL.md entries under configured skills_dirs with optional case-insensitive filter."
    )]
    async fn skills_list(
        &self,
        Parameters(args): Parameters<SkillsListArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let output = self.control_plane.skills_list(args.filter.as_deref());
        Ok(match serde_json::to_value(output) {
            Ok(val) => CallToolResult::structured(val),
            Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
        })
    }

    #[tool(
        name = "skills_read",
        description = "Read a named SKILL.md under configured skills_dirs with path-traversal protection and secret scrubbing."
    )]
    async fn skills_read(
        &self,
        Parameters(args): Parameters<SkillsReadArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        Ok(match self.control_plane.skills_read(&args.name) {
            Ok(output) => match serde_json::to_value(output) {
                Ok(val) => CallToolResult::structured(val),
                Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
            },
            Err(err) => self.structured_tool_error(err.kind(), &err.to_string()),
        })
    }
}

#[allow(clippy::unused_async_trait_impl)]
#[tool_handler]
impl ServerHandler for ControlPlaneService {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            protocol_version: ProtocolVersion::LATEST,
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            server_info: Implementation {
                name: "agentic-ai-gateway".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            },
            instructions: Some(
                "Agentic AI Gateway Control Plane exposing gateway_health, skills_list, and skills_read."
                    .to_string(),
            ),
        }
    }
}
