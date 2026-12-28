//! `Control Plane` MCP server tools and stdio bridge contracts.

use gw_core::HealthStatus;
use gw_vault::SecretRedactor;
use serde_json::Value;
use thiserror::Error;

/// Minimal `Control Plane` handle backing `gateway_health` and future M1 MCP tools.
#[derive(Debug, Clone)]
pub struct ControlPlane {
    bind_addr: String,
    redactor: std::sync::Arc<SecretRedactor>,
}

impl ControlPlane {
    #[must_use]
    pub fn new(bind_addr: impl Into<String>, redactor: std::sync::Arc<SecretRedactor>) -> Self {
        Self {
            bind_addr: bind_addr.into(),
            redactor,
        }
    }

    /// Returns a scrubbed JSON health payload for the `gateway_health` tool.
    pub fn gateway_health(&self) -> Result<Value, McpError> {
        let payload = serde_json::to_string(&HealthStatus::ok(&self.bind_addr))
            .map_err(|err| McpError::Serialization(err.to_string()))?;
        let scrubbed = self.redactor.redact(&payload);
        serde_json::from_str(&scrubbed).map_err(|err| McpError::Serialization(err.to_string()))
    }
}

#[derive(Debug, Error)]
pub enum McpError {
    #[error("mcp serialization error: {0}")]
    Serialization(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_health_tool_returns_scrubbed_json() {
        let redactor = std::sync::Arc::new(SecretRedactor::new());
        let plane = ControlPlane::new("127.0.0.1:8787", redactor);
        let value = plane.gateway_health().expect("gateway_health");
        assert_eq!(value["status"], "ok");
        assert_eq!(value["bind"], "127.0.0.1:8787");
    }
}
