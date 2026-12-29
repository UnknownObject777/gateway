//! Enterprise governance seams: 5-tuple `CasbinGovernor`, decoupled `QuotaLedger`,
//! streaming `ReversiblePseudonymizer`, `OidcAuthenticator`, and non-blocking OTLP `OtelTracer`.

mod casbin_gov;
mod error;
mod oidc;
mod otel;
mod otel_export;
mod pseudonym;
mod pseudonym_session;
mod quota;
mod quota_redis;
mod quota_sqlite;

pub use casbin_gov::{
    resolve_sub_role, AccessDecision, AccessRequest, CasbinGovernor, EgressMode, EgressModeInput,
};
pub use error::EnterpriseError;
pub use gw_core::PseudonymRuleKind;
pub use oidc::{is_route_exempt_from_oidc, OidcAuthenticator, OidcConfig, Principal};
pub use otel::{
    GatewaySpan, OtelTracer, OtelTracerConfig, OtelTracesSnapshot, TraceContext,
    OTEL_ATTR_CASBIN_VERDICT, OTEL_ATTR_CLASSIFICATION, OTEL_ATTR_EGRESS_MODE,
    OTEL_ATTR_PSEUDONYM_REPLACEMENTS, OTEL_ATTR_ROLE, OTEL_ATTR_SCENE, OTEL_ATTR_TIER,
    OTEL_ATTR_TRACK_ID,
};
pub use pseudonym::ReversiblePseudonymizer;
pub use pseudonym_session::{PseudonymSession, StreamingPseudonymRestorer};
pub use quota::{
    BoxQuotaFuture, QuotaBackend, QuotaLedger, QuotaRule, QuotaUsageEntry, QuotaUsageStatus,
};
pub use quota_redis::RedisQuotaLedger;
pub use quota_sqlite::SqliteQuotaLedger;
