//! `Control Plane` MCP server (`/mcp` Streamable HTTP), M1 tools, and `mcp-stdio` bridge.

mod error;
mod server;
mod skills;
mod stdio_bridge;
mod tools;

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use gw_core::{HealthStatus, TelemetrySink, TelemetrySnapshot, TrackHealthRegistry};
use gw_guards::LogArchiveStore;
use gw_vault::SecretRedactor;
use gw_workflow::KanbanStore;
use serde_json::Value;

pub use error::McpError;
pub use skills::{SkillSummary, SkillsListOutput, SkillsReadOutput, MAX_SKILL_BYTES};
pub use stdio_bridge::run_mcp_stdio;

/// Shared `Control Plane` handle backing `/mcp` Streamable HTTP and M1/M2 governance tools.
#[derive(Debug, Clone)]
pub struct ControlPlane {
    bind_addr: String,
    skills_dirs: Vec<PathBuf>,
    track_health: Arc<TrackHealthRegistry>,
    telemetry: Option<TelemetrySink>,
    redactor: Arc<SecretRedactor>,
    kanban: Option<Arc<KanbanStore>>,
    log_archive: Option<Arc<LogArchiveStore>>,
}

impl ControlPlane {
    /// Creates a standalone `ControlPlane` handle with default `.agents/skills` discovery.
    #[must_use]
    pub fn new(bind_addr: impl Into<String>, redactor: Arc<SecretRedactor>) -> Self {
        Self::from_runtime(
            bind_addr,
            vec![PathBuf::from(".agents/skills")],
            Arc::new(TrackHealthRegistry::default()),
            None,
            redactor,
        )
    }

    /// Creates a runtime-wired `ControlPlane` sharing `TrackHealthRegistry`, `TelemetrySink`,
    /// configured `skills_dirs`, and `SecretRedactor`.
    #[must_use]
    pub fn from_runtime(
        bind_addr: impl Into<String>,
        skills_dirs: Vec<PathBuf>,
        track_health: Arc<TrackHealthRegistry>,
        telemetry: Option<TelemetrySink>,
        redactor: Arc<SecretRedactor>,
    ) -> Self {
        Self {
            bind_addr: bind_addr.into(),
            skills_dirs,
            track_health,
            telemetry,
            redactor,
            kanban: None,
            log_archive: None,
        }
    }

    /// Attaches a shared [`KanbanStore`] to enable the 5 `Thin Kanban` MCP tools (`board_*`).
    #[must_use]
    pub fn with_kanban(mut self, kanban: Arc<KanbanStore>) -> Self {
        self.kanban = Some(kanban);
        self
    }

    /// Attaches a shared [`LogArchiveStore`] to enable the `inspect_archived_log` MCP tool.
    #[must_use]
    pub fn with_log_archive(mut self, log_archive: Arc<LogArchiveStore>) -> Self {
        self.log_archive = Some(log_archive);
        self
    }

    #[must_use]
    pub fn kanban(&self) -> Option<&Arc<KanbanStore>> {
        self.kanban.as_ref()
    }

    #[must_use]
    pub fn log_archive(&self) -> Option<&Arc<LogArchiveStore>> {
        self.log_archive.as_ref()
    }

    #[must_use]
    pub fn redactor(&self) -> &Arc<SecretRedactor> {
        &self.redactor
    }

    /// Builds an Axum [`Router`] hosting the stateful Streamable HTTP `/mcp` service.
    pub fn mcp_router(&self) -> Router {
        server::mcp_router(self.clone())
    }

    /// Returns a scrubbed JSON health payload for the `gateway_health` tool.
    pub fn gateway_health(&self) -> Result<Value, McpError> {
        let tracks = self.track_health.snapshot();
        let telemetry = self.telemetry.as_ref().map_or_else(
            || TelemetrySnapshot {
                tracks: tracks.clone(),
                ..Default::default()
            },
            TelemetrySink::snapshot,
        );
        let status = HealthStatus::with_runtime(&self.bind_addr, tracks, telemetry);
        let payload = serde_json::to_string(&status)
            .map_err(|err| McpError::Serialization(self.redact_str(&err.to_string())))?;
        let scrubbed = self.redact_str(&payload);
        serde_json::from_str(&scrubbed)
            .map_err(|err| McpError::Serialization(self.redact_str(&err.to_string())))
    }

    /// Lists discovered `SKILL.md` entries under configured `skills_dirs` sorted deterministically.
    #[must_use]
    pub fn skills_list(&self, filter: Option<&str>) -> SkillsListOutput {
        skills::list_skills(
            &self.skills_dirs,
            filter,
            &self.redactor,
            self.telemetry.as_ref(),
        )
    }

    /// Reads a named `SKILL.md` under configured `skills_dirs` with path-traversal protection,
    /// bounded byte cap, and secret scrubbing.
    pub fn skills_read(&self, name: &str) -> Result<SkillsReadOutput, McpError> {
        skills::read_skill(
            &self.skills_dirs,
            name,
            &self.redactor,
            self.telemetry.as_ref(),
        )
    }

    pub(crate) fn redact_str(&self, input: &str) -> String {
        let (scrubbed, count) = self.redactor.redact_and_count(input);
        if count > 0 {
            if let Some(sink) = &self.telemetry {
                sink.increment_redactions(count);
            }
        }
        scrubbed
    }
}

/// Builds an Axum [`Router`] hosting the stateful Streamable HTTP `/mcp` service for `control_plane`.
pub fn mcp_router(control_plane: &ControlPlane) -> Router {
    control_plane.mcp_router()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_health_tool_returns_scrubbed_json() {
        let redactor = Arc::new(SecretRedactor::new());
        let plane = ControlPlane::new("127.0.0.1:8787", redactor);
        let value = plane.gateway_health().expect("gateway_health");
        assert_eq!(value["status"], "ok");
        assert_eq!(value["bind"], "127.0.0.1:8787");
    }
}
