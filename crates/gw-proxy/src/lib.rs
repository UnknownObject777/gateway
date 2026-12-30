//! `Compute Plane` HTTP router (`POST /v1/chat/completions`, `GET /v1/models`, `GET /healthz`,
//! `GET /`, `GET /console`, and M2–M3 loopback management `/api/*` endpoints).

mod api;
mod api_governance;
mod api_memory;
mod completions;
mod console;
mod error;
mod headers;
mod m3_handles;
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
use gw_memory::{MemoryBackend, SleepCycleWorker};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use gw_workflow::KanbanStore;
use tokio::net::TcpListener;

pub use console::has_embedded_spa;
pub use error::ProxyError;
pub use m3_handles::{
    apply_oidc_layer, is_loopback_bind_addr, BenchHookError, BenchRunnerHook, BotsProxyHandle,
    EnterpriseProxyHandle,
};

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
    pub memory: Option<Arc<dyn MemoryBackend>>,
    pub sleep_worker: Option<SleepCycleWorker>,
    pub bots: Option<BotsProxyHandle>,
    pub enterprise: EnterpriseProxyHandle,
    pub bench_runner: Option<Arc<dyn BenchRunnerHook>>,
}

impl std::fmt::Debug for ProxyRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyRuntime")
            .field("bind_addr", &self.bind_addr)
            .field("tracks_count", &self.config.tracks.len())
            .field("has_telemetry", &self.telemetry.is_some())
            .field("has_kanban", &self.kanban.is_some())
            .field("has_log_archive", &self.log_archive.is_some())
            .field("has_memory", &self.memory.is_some())
            .field("has_sleep_worker", &self.sleep_worker.is_some())
            .field("has_bots", &self.bots.is_some())
            .field("has_bench_runner", &self.bench_runner.is_some())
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
            memory: None,
            sleep_worker: None,
            bots: None,
            enterprise: EnterpriseProxyHandle::default(),
            bench_runner: None,
        }
    }

    #[must_use]
    pub fn with_bind_addr(mut self, bind_addr: impl Into<String>) -> Self {
        self.bind_addr = bind_addr.into();
        self
    }

    #[must_use]
    pub fn with_kanban(mut self, kanban: Arc<KanbanStore>) -> Self {
        self.kanban = Some(kanban);
        self
    }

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

    #[must_use]
    pub fn with_compiler(mut self, compiler: AdaptiveCompiler) -> Self {
        self.compiler = compiler;
        self
    }

    #[must_use]
    pub fn with_memory(mut self, memory: Arc<dyn MemoryBackend>) -> Self {
        self.memory = Some(memory);
        self
    }

    #[must_use]
    pub fn with_sleep_worker(mut self, worker: SleepCycleWorker) -> Self {
        self.sleep_worker = Some(worker);
        self
    }

    #[must_use]
    pub fn with_bots(mut self, bots: BotsProxyHandle) -> Self {
        self.bots = Some(bots);
        self
    }

    #[must_use]
    pub fn with_enterprise(mut self, enterprise: EnterpriseProxyHandle) -> Self {
        self.enterprise = enterprise;
        self
    }

    #[must_use]
    pub fn with_bench_runner(mut self, bench_runner: Arc<dyn BenchRunnerHook>) -> Self {
        self.bench_runner = Some(bench_runner);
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
    pub(crate) memory: Option<Arc<dyn MemoryBackend>>,
    pub(crate) sleep_worker: Option<SleepCycleWorker>,
    pub(crate) bots: Option<BotsProxyHandle>,
    pub(crate) enterprise: EnterpriseProxyHandle,
    pub(crate) bench_runner: Option<Arc<dyn BenchRunnerHook>>,
}

impl std::fmt::Debug for ProxyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyState")
            .field("bind_addr", &self.bind_addr)
            .field("tracks_count", &self.config.tracks.len())
            .field("has_telemetry", &self.telemetry.is_some())
            .field("has_kanban", &self.kanban.is_some())
            .field("has_log_archive", &self.log_archive.is_some())
            .field("has_memory", &self.memory.is_some())
            .field("has_bots", &self.bots.is_some())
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
        let pricing_catalog = Arc::new(ModelPricingCatalog::from_embedded().unwrap_or_default());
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
            memory: None,
            sleep_worker: None,
            bots: None,
            enterprise: EnterpriseProxyHandle::default(),
            bench_runner: None,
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
            memory: runtime.memory,
            sleep_worker: runtime.sleep_worker,
            bots: runtime.bots,
            enterprise: runtime.enterprise,
            bench_runner: runtime.bench_runner,
        }
    }

    #[must_use]
    pub fn with_kanban(mut self, kanban: Arc<KanbanStore>) -> Self {
        self.kanban = Some(kanban);
        self
    }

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

    #[must_use]
    pub fn with_compiler(mut self, compiler: AdaptiveCompiler) -> Self {
        self.compiler = compiler;
        self
    }

    #[must_use]
    pub fn with_memory(mut self, memory: Arc<dyn MemoryBackend>) -> Self {
        self.memory = Some(memory);
        self
    }

    #[must_use]
    pub fn with_sleep_worker(mut self, worker: SleepCycleWorker) -> Self {
        self.sleep_worker = Some(worker);
        self
    }

    #[must_use]
    pub fn with_bots(mut self, bots: BotsProxyHandle) -> Self {
        self.bots = Some(bots);
        self
    }

    #[must_use]
    pub fn with_enterprise(mut self, enterprise: EnterpriseProxyHandle) -> Self {
        self.enterprise = enterprise;
        self
    }

    #[must_use]
    pub fn with_bench_runner(mut self, bench_runner: Arc<dyn BenchRunnerHook>) -> Self {
        self.bench_runner = Some(bench_runner);
        self
    }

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

    /// Returns the attached `BotEventBus` iff `config.bots.enabled == true`.
    #[must_use]
    pub(crate) fn active_bot_events(&self) -> Option<&Arc<gw_bots::BotEventBus>> {
        self.bots
            .as_ref()
            .filter(|_| self.config.bots.enabled)
            .map(|b| &b.event_bus)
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
mod smoke_tests;
