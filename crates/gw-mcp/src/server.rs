use std::sync::Arc;

use axum::Router;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::tools::ControlPlaneService;
use crate::ControlPlane;

/// Builds an Axum [`Router`] exposing the stateful Streamable HTTP `/mcp` endpoint.
pub(crate) fn mcp_router(control_plane: ControlPlane) -> Router {
    let session_manager = Arc::new(LocalSessionManager::default());
    let config = StreamableHttpServerConfig {
        stateful_mode: true,
        ..Default::default()
    };
    let service = StreamableHttpService::new(
        move || Ok(ControlPlaneService::new(control_plane.clone())),
        session_manager,
        config,
    );

    Router::new().nest_service("/mcp", service)
}
