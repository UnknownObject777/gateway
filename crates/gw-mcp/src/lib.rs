//! `Control Plane` MCP server (`/mcp` Streamable HTTP), M1–M3 tools, and `mcp-stdio` bridge.

mod error;
mod server;
mod skills;
mod stdio_bridge;
mod tools;

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use gw_bots::BotEventBus;
use gw_core::{
    HealthStatus, MemoryConfig, ProjectClassification, RouteTrustLevel, TelemetrySink,
    TelemetrySnapshot, TrackHealthRegistry,
};
use gw_guards::LogArchiveStore;
use gw_memory::{MemoryBackend, SleepCycleWorker};
use gw_vault::SecretRedactor;
use gw_workflow::KanbanStore;
use serde_json::Value;

pub use error::McpError;
pub use skills::{SkillSummary, SkillsListOutput, SkillsReadOutput, MAX_SKILL_BYTES};
pub use stdio_bridge::run_mcp_stdio;

/// `[C1]` `Classification Sluice` ceiling, write floor, and egress trust policy for `/mcp` memory tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryMcpPolicy {
    pub mcp_max_classification: ProjectClassification,
    pub mcp_min_write_classification: ProjectClassification,
    pub mcp_trust_level: RouteTrustLevel,
}

impl Default for MemoryMcpPolicy {
    fn default() -> Self {
        Self {
            mcp_max_classification: ProjectClassification::InternalL2,
            mcp_min_write_classification: ProjectClassification::InternalL2,
            mcp_trust_level: RouteTrustLevel::Verified3rd,
        }
    }
}

impl From<&MemoryConfig> for MemoryMcpPolicy {
    fn from(cfg: &MemoryConfig) -> Self {
        Self {
            mcp_max_classification: cfg.mcp_max_classification,
            mcp_min_write_classification: cfg.mcp_min_write_classification,
            mcp_trust_level: cfg.mcp_trust_level,
        }
    }
}

/// Shared `Control Plane` handle backing `/mcp` Streamable HTTP and M1–M3 governance tools.
#[derive(Clone)]
pub struct ControlPlane {
    bind_addr: String,
    skills_dirs: Vec<PathBuf>,
    track_health: Arc<TrackHealthRegistry>,
    telemetry: Option<TelemetrySink>,
    redactor: Arc<SecretRedactor>,
    kanban: Option<Arc<KanbanStore>>,
    log_archive: Option<Arc<LogArchiveStore>>,
    memory: Option<Arc<dyn MemoryBackend>>,
    memory_policy: MemoryMcpPolicy,
    bot_events: Option<Arc<BotEventBus>>,
    sleep_worker: Option<SleepCycleWorker>,
}

impl std::fmt::Debug for ControlPlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlPlane")
            .field("bind_addr", &self.bind_addr)
            .field("skills_dirs", &self.skills_dirs)
            .field("has_telemetry", &self.telemetry.is_some())
            .field("has_kanban", &self.kanban.is_some())
            .field("has_log_archive", &self.log_archive.is_some())
            .field("has_memory", &self.memory.is_some())
            .field("memory_policy", &self.memory_policy)
            .field("has_bot_events", &self.bot_events.is_some())
            .field("has_sleep_worker", &self.sleep_worker.is_some())
            .finish_non_exhaustive()
    }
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
            memory: None,
            memory_policy: MemoryMcpPolicy::default(),
            bot_events: None,
            sleep_worker: None,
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

    /// Attaches a [`MemoryBackend`] and [`MemoryMcpPolicy`] to enable the 4 M3 cognitive memory
    /// and `Blackboard` MCP tools (`memory_search`, `memory_record`, `blackboard_post`, `blackboard_list`).
    #[must_use]
    pub fn with_memory(mut self, memory: Arc<dyn MemoryBackend>, policy: MemoryMcpPolicy) -> Self {
        self.memory = Some(memory);
        self.memory_policy = policy;
        self
    }

    /// Attaches a non-blocking [`BotEventBus`] tap for Kanban review/completion events.
    #[must_use]
    pub fn with_bot_events(mut self, bus: Arc<BotEventBus>) -> Self {
        self.bot_events = Some(bus);
        self
    }

    /// Attaches a non-blocking [`SleepCycleWorker`] tap for Kanban review/completion distillation.
    #[must_use]
    pub fn with_sleep_worker(mut self, worker: SleepCycleWorker) -> Self {
        self.sleep_worker = Some(worker);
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
    pub fn memory(&self) -> Option<&Arc<dyn MemoryBackend>> {
        self.memory.as_ref()
    }

    #[must_use]
    pub const fn memory_policy(&self) -> MemoryMcpPolicy {
        self.memory_policy
    }

    #[must_use]
    pub fn bot_events(&self) -> Option<&Arc<BotEventBus>> {
        self.bot_events.as_ref()
    }

    #[must_use]
    pub fn sleep_worker(&self) -> Option<&SleepCycleWorker> {
        self.sleep_worker.as_ref()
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
