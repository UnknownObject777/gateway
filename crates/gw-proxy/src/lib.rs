//! `Compute Plane` HTTP router (`POST /v1/chat/completions`, `GET /v1/models`, `GET /healthz`, `GET /`, `GET /console`).

mod api;
mod completions;
mod console;
mod error;
mod headers;
mod models;
mod nim;
mod router;
mod sse;

use std::sync::Arc;

use axum::Router;
use gw_compiler::AdaptiveCompiler;
use gw_core::{
    GatewayConfig, GatewayMiddlewareHook, InboundRequestHook, ModelPricingCatalog,
    OutboundStreamHook, TelemetrySink, TrackHealthRegistry,
};
use gw_guards::{LogArchiveStore, ThrashingTracker};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use gw_workflow::KanbanStore;
use tokio::net::TcpListener;

pub use console::has_embedded_spa;
pub use error::ProxyError;

/// Explicit runtime dependencies required to construct a full [`ProxyState`].
#[derive(Clone)]
pub struct ProxyRuntime {
    pub bind_addr: String,
    pub config: Arc<GatewayConfig>,
    pub broker: Arc<CredentialBroker>,
    pub redactor: Arc<SecretRedactor>,
    pub health_registry: Arc<TrackHealthRegistry>,
    pub pricing_catalog: Arc<ModelPricingCatalog>,
    pub telemetry: Option<TelemetrySink>,
    pub http_client: reqwest::Client,
    pub kanban: Option<Arc<KanbanStore>>,
    pub log_archive: Option<Arc<LogArchiveStore>>,
    pub thrashing_tracker: Arc<ThrashingTracker>,
    pub compiler: AdaptiveCompiler,
}

impl std::fmt::Debug for ProxyRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyRuntime")
            .field("bind_addr", &self.bind_addr)
            .field("tracks_count", &self.config.tracks.len())
            .field("has_telemetry", &self.telemetry.is_some())
            .field("has_kanban", &self.kanban.is_some())
            .field("has_log_archive", &self.log_archive.is_some())
            .finish_non_exhaustive()
    }
}

impl ProxyRuntime {
    /// Creates a [`ProxyRuntime`] using `config.server.bind_addr` as the default bind address.
    #[must_use]
    pub fn new(
        config: Arc<GatewayConfig>,
        broker: Arc<CredentialBroker>,
        redactor: Arc<SecretRedactor>,
        health_registry: Arc<TrackHealthRegistry>,
        pricing_catalog: Arc<ModelPricingCatalog>,
        telemetry: Option<TelemetrySink>,
        http_client: reqwest::Client,
    ) -> Self {
        let bind_addr = config.server.bind_addr.clone();
        let thrashing_tracker = Arc::new(ThrashingTracker::with_capacity(
            config.guards.thrashing_lru_capacity,
        ));
        Self {
            bind_addr,
            config,
            broker,
            redactor,
            health_registry,
            pricing_catalog,
            telemetry,
            http_client,
            kanban: None,
            log_archive: None,
            thrashing_tracker,
            compiler: AdaptiveCompiler::new(),
        }
    }

    /// Overrides the advertised bind address on `/healthz`.
    #[must_use]
    pub fn with_bind_addr(mut self, bind_addr: impl Into<String>) -> Self {
        self.bind_addr = bind_addr.into();
        self
    }

    /// Attaches a shared [`KanbanStore`] for `X-Card-Lease` enforcement and `/api/kanban/cards*`.
    #[must_use]
    pub fn with_kanban(mut self, kanban: Arc<KanbanStore>) -> Self {
        self.kanban = Some(kanban);
        self
    }

    /// Attaches runtime guards (`LogArchiveStore` + `ThrashingTracker`).
    #[must_use]
    pub fn with_guards(
        mut self,
        log_archive: Arc<LogArchiveStore>,
        thrashing_tracker: Arc<ThrashingTracker>,
    ) -> Self {
        self.log_archive = Some(log_archive);
        self.thrashing_tracker = thrashing_tracker;
        self
    }

    /// Attaches an explicit [`AdaptiveCompiler`] instance.
    #[must_use]
    pub fn with_compiler(mut self, compiler: AdaptiveCompiler) -> Self {
        self.compiler = compiler;
        self
    }
}

/// Shared runtime state for the `Compute Plane` router.
#[derive(Clone)]
pub struct ProxyState {
    pub bind_addr: String,
    pub redactor: Arc<SecretRedactor>,
    pub(crate) config: Arc<GatewayConfig>,
    pub(crate) broker: Arc<CredentialBroker>,
    pub(crate) health_registry: Arc<TrackHealthRegistry>,
    pub(crate) pricing_catalog: Arc<ModelPricingCatalog>,
    pub(crate) telemetry: Option<TelemetrySink>,
    pub(crate) http_client: reqwest::Client,
    pub(crate) inbound_hooks: Vec<Arc<dyn InboundRequestHook>>,
    pub(crate) outbound_hooks: Vec<Arc<dyn OutboundStreamHook>>,
    pub(crate) kanban: Option<Arc<KanbanStore>>,
    pub(crate) log_archive: Option<Arc<LogArchiveStore>>,
    pub(crate) thrashing_tracker: Arc<ThrashingTracker>,
    pub(crate) compiler: AdaptiveCompiler,
}

impl std::fmt::Debug for ProxyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyState")
            .field("bind_addr", &self.bind_addr)
            .field("tracks_count", &self.config.tracks.len())
            .field("has_telemetry", &self.telemetry.is_some())
            .field("has_kanban", &self.kanban.is_some())
            .field("has_log_archive", &self.log_archive.is_some())
            .finish_non_exhaustive()
    }
}

impl ProxyState {
    /// Minimal backward-compatible constructor for health/console smoke tests.
    #[must_use]
    pub fn new(bind_addr: impl Into<String>, redactor: Arc<SecretRedactor>) -> Self {
        let bind_addr = bind_addr.into();
        let mut config = GatewayConfig::default();
        config.server.bind_addr.clone_from(&bind_addr);
        let broker = Arc::new(CredentialBroker::new(
            Arc::new(InMemorySecretProvider::new()),
            Arc::clone(&redactor),
            CredentialBrokerOptions::default(),
        ));
        let pricing_catalog = Arc::new(ModelPricingCatalog::from_embedded().unwrap_or_else(|_| {
            ModelPricingCatalog::from_json_str("{}").expect("empty pricing catalog")
        }));
        let thrashing_tracker = Arc::new(ThrashingTracker::with_capacity(
            config.guards.thrashing_lru_capacity,
        ));
        Self {
            bind_addr,
            redactor,
            config: Arc::new(config),
            broker,
            health_registry: Arc::new(TrackHealthRegistry::default()),
            pricing_catalog,
            telemetry: None,
            http_client: reqwest::Client::new(),
            inbound_hooks: Vec::new(),
            outbound_hooks: Vec::new(),
            kanban: None,
            log_archive: None,
            thrashing_tracker,
            compiler: AdaptiveCompiler::new(),
        }
    }

    /// Constructs a full [`ProxyState`] from explicit [`ProxyRuntime`] dependencies.
    #[must_use]
    pub fn from_runtime(runtime: ProxyRuntime) -> Self {
        for track in &runtime.config.tracks {
            if runtime.health_registry.get(&track.id).is_none() {
                runtime.health_registry.set_configured(&track.id, true);
            }
        }
        Self {
            bind_addr: runtime.bind_addr,
            redactor: runtime.redactor,
            config: runtime.config,
            broker: runtime.broker,
            health_registry: runtime.health_registry,
            pricing_catalog: runtime.pricing_catalog,
            telemetry: runtime.telemetry,
            http_client: runtime.http_client,
            inbound_hooks: Vec::new(),
            outbound_hooks: Vec::new(),
            kanban: runtime.kanban,
            log_archive: runtime.log_archive,
            thrashing_tracker: runtime.thrashing_tracker,
            compiler: runtime.compiler,
        }
    }

    /// Attaches a shared [`KanbanStore`] for `X-Card-Lease` enforcement and `/api/kanban/cards*`.
    #[must_use]
    pub fn with_kanban(mut self, kanban: Arc<KanbanStore>) -> Self {
        self.kanban = Some(kanban);
        self
    }

    /// Attaches runtime guards (`LogArchiveStore` + `ThrashingTracker`).
    #[must_use]
    pub fn with_guards(
        mut self,
        log_archive: Arc<LogArchiveStore>,
        thrashing_tracker: Arc<ThrashingTracker>,
    ) -> Self {
        self.log_archive = Some(log_archive);
        self.thrashing_tracker = thrashing_tracker;
        self
    }

    /// Attaches an explicit [`AdaptiveCompiler`] instance.
    #[must_use]
    pub fn with_compiler(mut self, compiler: AdaptiveCompiler) -> Self {
        self.compiler = compiler;
        self
    }

    /// Registers a reserved Tower onion middleware hook (`GatewayMiddlewareHook`).
    #[must_use]
    pub fn with_middleware_hook<H>(mut self, hook: Arc<H>) -> Self
    where
        H: GatewayMiddlewareHook + 'static,
    {
        let inbound: Arc<dyn InboundRequestHook> = hook.clone();
        let outbound: Arc<dyn OutboundStreamHook> = hook;
        self.inbound_hooks.push(inbound);
        self.outbound_hooks.push(outbound);
        self
    }

    #[must_use]
    pub fn config(&self) -> &Arc<GatewayConfig> {
        &self.config
    }

    #[must_use]
    pub fn health_registry(&self) -> &Arc<TrackHealthRegistry> {
        &self.health_registry
    }

    #[must_use]
    pub fn pricing_catalog(&self) -> &Arc<ModelPricingCatalog> {
        &self.pricing_catalog
    }

    #[must_use]
    pub fn telemetry(&self) -> Option<&TelemetrySink> {
        self.telemetry.as_ref()
    }
}

/// Builds the Axum `Router` for `gw-proxy`.
pub fn router(state: ProxyState) -> Router {
    router::build_router(state)
}

/// Binds `bind_addr` and serves the gateway using the shared `redactor` until Ctrl+C.
pub async fn serve(bind_addr: &str, redactor: Arc<SecretRedactor>) -> Result<(), ProxyError> {
    serve_with_state(bind_addr, ProxyState::new(bind_addr, redactor)).await
}

/// Binds `bind_addr` and serves the gateway with an explicit [`ProxyState`] until Ctrl+C.
pub async fn serve_with_state(bind_addr: &str, mut state: ProxyState) -> Result<(), ProxyError> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| ProxyError::Bind {
            addr: bind_addr.to_string(),
            source: err,
        })?;
    let actual_addr = listener
        .local_addr()
        .map_or_else(|_| bind_addr.to_string(), |addr| addr.to_string());
    state.bind_addr = actual_addr.clone();
    tracing::info!(bind = %actual_addr, "gateway listening");

    let app = router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(ProxyError::Serve)
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn healthz_returns_ok_json() {
        let app = router(ProxyState::new(
            "127.0.0.1:8787",
            Arc::new(SecretRedactor::new()),
        ));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("body bytes");
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["bind"], "127.0.0.1:8787");
    }

    #[tokio::test]
    async fn healthz_scrubs_registered_secrets() {
        let redactor = Arc::new(SecretRedactor::new());
        let dummy = "dummy-proxy-health-secret-9999";
        redactor.register_secret(dummy).expect("register secret");
        let app = router(ProxyState::new(format!("127.0.0.1:8787#{dummy}"), redactor));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("body bytes");
        let raw = String::from_utf8(body.to_vec()).expect("utf8");
        assert!(!raw.contains(dummy));
        assert!(raw.contains(gw_vault::REDACTION_MARKER));
    }

    #[tokio::test]
    async fn console_renders_open_webui_base_tokens_and_probe() {
        let app = router(ProxyState::new(
            "127.0.0.1:8787",
            Arc::new(SecretRedactor::new()),
        ));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/console")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("body bytes");
        let html = String::from_utf8(body.to_vec()).expect("utf8");
        if html_has_embedded_or_fallback(&html) {
            assert!(html.contains("/healthz") || html.contains("<div id=\"app\">"));
        } else {
            panic!("unexpected console html: {html}");
        }
    }

    fn html_has_embedded_or_fallback(html: &str) -> bool {
        if has_embedded_spa() {
            html.contains("<div id=\"app\">")
                && html.contains("classList.toggle('light', !isDark)")
                && html.contains("Agentic AI Gateway")
        } else {
            html.contains("--color-base-900")
                && html.contains("--cta-bg: var(--color-base-0)")
                && html.contains("--cta-fg: var(--color-base-1000)")
                && html.contains("/healthz")
                && html.contains("classList.toggle('light', !isDark)")
        }
    }
}
