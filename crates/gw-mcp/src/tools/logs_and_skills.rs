use std::sync::Arc;

use gw_guards::GuardError;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::ControlPlaneService;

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

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct InspectArchivedLogArgs {
    #[schemars(length(min = 1))]
    pub blob_id: String,
    pub start_line: usize,
    pub end_line: usize,
}

impl ControlPlaneService {
    pub(super) fn base_router() -> ToolRouter<Self> {
        Self::base_tool_router()
    }

    pub(super) fn archive_router() -> ToolRouter<Self> {
        Self::archive_tool_router()
    }
}

#[tool_router(router = base_tool_router)]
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

#[tool_router(router = archive_tool_router)]
impl ControlPlaneService {
    #[tool(
        name = "inspect_archived_log",
        description = "Inspect a bounded 1-based line range from an archived tool output blob scrubbed through SecretRedactor."
    )]
    async fn inspect_archived_log(
        &self,
        Parameters(args): Parameters<InspectArchivedLogArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(archive) = self.control_plane.log_archive().cloned() else {
            return Ok(self.structured_tool_error(
                "service_unavailable",
                "Log archive store is not attached",
            ));
        };
        let redactor = Arc::clone(self.control_plane.redactor());
        let blob_id = args.blob_id;
        let start_line = args.start_line;
        let end_line = args.end_line;
        let res = tokio::task::spawn_blocking(move || {
            archive.inspect_log(&blob_id, start_line, end_line, &redactor)
        })
        .await;

        Ok(match res {
            Ok(Ok(page)) => match serde_json::to_value(page) {
                Ok(val) => CallToolResult::structured(val),
                Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
            },
            Ok(Err(err)) => self.structured_tool_error(guard_error_kind(&err), &err.to_string()),
            Err(err) => self.structured_tool_error("internal_error", &err.to_string()),
        })
    }
}

const fn guard_error_kind(err: &GuardError) -> &'static str {
    match err {
        GuardError::NotFound(_) => "not_found",
        GuardError::InvalidRange { .. } | GuardError::InvalidPolicy(_) => "invalid_input",
        GuardError::Storage(_) | GuardError::Io(_) => "storage_error",
    }
}
