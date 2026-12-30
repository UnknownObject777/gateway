use gw_core::{ProjectClassification, WorkflowScene};
use gw_memory::{MemoryKind, SluiceWatermark};
use gw_workflow::KanbanStore;
use rmcp::model::CallToolResult;
use serde::Serialize;
use serde_json::Value;

use super::ControlPlaneService;

impl ControlPlaneService {
    pub(super) async fn validate_optional_lease_classification(
        &self,
        lease_token: Option<&str>,
    ) -> Result<Option<ProjectClassification>, CallToolResult> {
        let Some(raw_token) = lease_token else {
            return Ok(None);
        };
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            return Err(self.structured_tool_error(
                "invalid_card_lease",
                "lease_token must not be empty when supplied",
            ));
        }
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Err(self.structured_tool_error(
                "invalid_card_lease",
                "Card Lease cannot be validated because Thin Kanban store is not attached",
            ));
        };
        let owned_token = trimmed.to_string();
        let res = tokio::task::spawn_blocking(move || {
            store.validate_lease(&owned_token, KanbanStore::current_time_ms())
        })
        .await;

        let lease = match res {
            Ok(Ok(ctx)) => ctx,
            Ok(Err(err)) => {
                return Err(self.structured_tool_error("invalid_card_lease", &err.to_string()));
            }
            Err(err) => {
                return Err(self.structured_tool_error("internal_error", &err.to_string()));
            }
        };

        if let Err(err) = self.control_plane.redactor().register_secret(trimmed) {
            tracing::warn!(error = %err, "failed to register validated MCP lease_token in SecretRedactor");
        }
        Ok(Some(lease.classification))
    }

    pub(super) fn parse_optional_classification(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<ProjectClassification>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => ProjectClassification::parse_header(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    pub(super) fn parse_optional_kind(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<MemoryKind>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => MemoryKind::parse_str(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    pub(super) fn parse_optional_scene(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<WorkflowScene>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => WorkflowScene::parse_header(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    pub(super) async fn resolve_read_watermark(
        &self,
        lease_token: Option<&str>,
        requested_raw: Option<&str>,
    ) -> Result<SluiceWatermark, CallToolResult> {
        let lease_cls = self
            .validate_optional_lease_classification(lease_token)
            .await?;
        let requested_cls = self.parse_optional_classification(requested_raw)?;
        let policy = self.control_plane.memory_policy();
        let ceiling = lease_cls.unwrap_or(policy.mcp_max_classification);
        if let Some(req) = requested_cls {
            if req > ceiling {
                return Err(self.structured_tool_error(
                    "classification_ceiling_exceeded",
                    &format!(
                        "requested project_classification `{}` exceeds MCP read ceiling `{}`",
                        req.as_header_value(),
                        ceiling.as_header_value()
                    ),
                ));
            }
        }
        Ok(SluiceWatermark::new(
            requested_cls.unwrap_or(ceiling),
            policy.mcp_trust_level,
        ))
    }

    pub(super) async fn resolve_write_classification(
        &self,
        lease_token: Option<&str>,
        requested_raw: Option<&str>,
    ) -> Result<ProjectClassification, CallToolResult> {
        let lease_cls = self
            .validate_optional_lease_classification(lease_token)
            .await?;
        let requested_cls = self.parse_optional_classification(requested_raw)?;
        let policy = self.control_plane.memory_policy();
        let floor = lease_cls.unwrap_or(policy.mcp_min_write_classification);
        if let Some(req) = requested_cls {
            if req < floor {
                return Err(self.structured_tool_error(
                    "classification_downgrade_denied",
                    &format!(
                        "requested project_classification `{}` is below MCP write floor `{}`",
                        req.as_header_value(),
                        floor.as_header_value()
                    ),
                ));
            }
        }
        Ok(requested_cls.unwrap_or(floor))
    }

    pub(super) fn scrubbed_structured_result<T: Serialize>(&self, payload: &T) -> CallToolResult {
        let raw = match serde_json::to_string(payload) {
            Ok(s) => s,
            Err(err) => return self.structured_tool_error("serialization_error", &err.to_string()),
        };
        let scrubbed = self.control_plane.redact_str(&raw);
        match serde_json::from_str::<Value>(&scrubbed) {
            Ok(val) => CallToolResult::structured(val),
            Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
        }
    }
}
