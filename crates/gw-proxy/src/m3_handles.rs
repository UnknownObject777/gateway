use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::Router;
use gw_bots::{BotEventBus, ForegroundActivityTracker, ProposalStore, ScavengerBotRuntime};
use gw_enterprise::{
    is_route_exempt_from_oidc, CasbinGovernor, OidcAuthenticator, OtelTracer, Principal,
    QuotaLedger, ReversiblePseudonymizer,
};
use serde_json::Value;

use crate::error::ApiError;
use crate::ProxyState;

/// Bundled `Scavenger Bot` runtime attachments for `gw-proxy`.
#[derive(Clone, Debug)]
pub struct BotsProxyHandle {
    pub event_bus: Arc<BotEventBus>,
    pub activity_tracker: ForegroundActivityTracker,
    pub proposal_store: ProposalStore,
    pub runtime: Arc<ScavengerBotRuntime>,
}

impl BotsProxyHandle {
    #[must_use]
    pub const fn new(
        event_bus: Arc<BotEventBus>,
        activity_tracker: ForegroundActivityTracker,
        proposal_store: ProposalStore,
        runtime: Arc<ScavengerBotRuntime>,
    ) -> Self {
        Self {
            event_bus,
            activity_tracker,
            proposal_store,
            runtime,
        }
    }
}

/// Bundled enterprise governance attachments (`OIDC`, `Casbin`, `QuotaLedger`,
/// `ReversiblePseudonymizer`, and `OtelTracer`) for `gw-proxy`.
#[derive(Clone, Debug, Default)]
pub struct EnterpriseProxyHandle {
    pub oidc: Option<Arc<OidcAuthenticator>>,
    pub casbin: Option<Arc<CasbinGovernor>>,
    pub quota_ledger: Option<Arc<QuotaLedger>>,
    pub pseudonymizer: Option<Arc<ReversiblePseudonymizer>>,
    pub otel_tracer: Option<Arc<OtelTracer>>,
}

impl EnterpriseProxyHandle {
    #[must_use]
    pub fn with_oidc(mut self, oidc: Arc<OidcAuthenticator>) -> Self {
        self.oidc = Some(oidc);
        self
    }

    #[must_use]
    pub fn with_casbin(mut self, casbin: Arc<CasbinGovernor>) -> Self {
        self.casbin = Some(casbin);
        self
    }

    #[must_use]
    pub fn with_quota_ledger(mut self, quota_ledger: Arc<QuotaLedger>) -> Self {
        self.quota_ledger = Some(quota_ledger);
        self
    }

    #[must_use]
    pub fn with_pseudonymizer(mut self, pseudonymizer: Arc<ReversiblePseudonymizer>) -> Self {
        self.pseudonymizer = Some(pseudonymizer);
        self
    }

    #[must_use]
    pub fn with_otel_tracer(mut self, otel_tracer: Arc<OtelTracer>) -> Self {
        self.otel_tracer = Some(otel_tracer);
        self
    }
}

/// Typed error returned by [`BenchRunnerHook::run_suite`] so invalid `suite` names map to
/// Fail-Closed HTTP `400 Bad Request` (`"invalid_argument"`) rather than `500 Internal Server Error`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BenchHookError {
    #[error("{0}")]
    InvalidSuite(String),
    #[error("{0}")]
    Execution(String),
}

/// Dyn-compatible benchmark runner seam backing `GET /api/bench/latest` and `POST /api/bench/run`.
pub trait BenchRunnerHook: Send + Sync {
    fn latest_report(&self) -> Option<Value>;

    fn run_suite(
        &self,
        suite: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, BenchHookError>> + Send + '_>>;
}

/// Evaluates whether `bind_addr` targets a loopback interface (`127.0.0.0/8`, `::1`, `localhost`).
#[must_use]
pub fn is_loopback_bind_addr(bind_addr: &str) -> bool {
    let clean = bind_addr.split('#').next().unwrap_or(bind_addr).trim();
    if let Ok(sock) = clean.parse::<SocketAddr>() {
        return sock.ip().is_loopback();
    }
    clean.starts_with("127.")
        || clean.starts_with("[::1]:")
        || clean == "::1"
        || clean.starts_with("localhost:")
        || clean == "localhost"
}

/// Wraps `router` with the idempotent OIDC Bearer JWT enforcement layer (`[C2]`).
///
/// Safe to apply on `gw_proxy::router` and again on a merged unified router (`/v1/*` + `/mcp`)
/// so non-loopback `/mcp` is protected without double-verifying already-authenticated requests.
pub fn apply_oidc_layer(router: Router, state: &ProxyState) -> Router {
    router.layer(middleware::from_fn_with_state(
        state.clone(),
        oidc_auth_middleware,
    ))
}

async fn oidc_auth_middleware(
    State(state): State<ProxyState>,
    mut req: Request,
    next: Next,
) -> Response {
    if !(state.config.enterprise.enabled && state.config.enterprise.oidc.enabled) {
        return next.run(req).await;
    }

    let is_loopback = is_loopback_bind_addr(&state.bind_addr);
    if is_route_exempt_from_oidc(req.method().as_str(), req.uri().path(), is_loopback) {
        return next.run(req).await;
    }

    if req.extensions().get::<Principal>().is_some() {
        return next.run(req).await;
    }

    let Some(ref auth) = state.enterprise.oidc else {
        return ApiError::service_unavailable(
            "oidc_authenticator_unavailable",
            "enterprise.oidc.enabled is true without an OidcAuthenticator attached",
        )
        .into_scrubbed_response(&state.redactor, state.telemetry.as_ref());
    };

    let auth_header = match req.headers().get(header::AUTHORIZATION) {
        None => None,
        Some(val) => match val.to_str() {
            Ok(s) => Some(s),
            Err(_) => {
                return ApiError::unauthorized(
                    "invalid_bearer_token",
                    "Authorization header must be valid UTF-8",
                )
                .into_scrubbed_response(&state.redactor, state.telemetry.as_ref());
            }
        },
    };

    match auth.authenticate_header(auth_header) {
        Ok(principal) => {
            req.extensions_mut().insert(principal);
            next.run(req).await
        }
        Err(err) => ApiError::unauthorized("oidc_unauthorized", err.to_string())
            .into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}
