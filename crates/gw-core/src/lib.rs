//! Core IR, `Workflow Scene` policy contracts, `GatewayConfig`, `TrackHealthRegistry`,
//! `ModelPricingCatalog`, `TelemetrySink`, and reserved Tower middleware hooks.

mod config;
mod config_m3;
mod config_m3_validate;
mod domain;
mod error;
mod health;
mod ir;
mod middleware;
mod pricing;
mod telemetry;

pub use config::{
    GatewayConfig, GuardConfig, MiddlewareConfig, ModelAliasConfig, ModelOverrideConfig,
    ServerConfig, StorageConfig, TrackConfig, VaultConfig,
};
pub use config_m3::{
    BotsConfig, EmbeddingProviderKind, EnterpriseCasbinConfig, EnterpriseConfig,
    EnterpriseOidcConfig, EnterpriseOtelConfig, EnterprisePseudonymizationConfig,
    MemoryBackendKind, MemoryConfig, QuotaBackendKind, QuotaRuleConfig,
};
pub use domain::{
    ActiveTier, HarnessPolicy, HealthStatus, ProjectClassification, PseudonymRuleKind,
    RouteTrustLevel, StreamOptionsMode, WorkflowScene,
};
pub use error::CoreError;
pub use health::{
    TrackCircuitState, TrackHealth, TrackHealthRegistry, DEFAULT_COOLDOWN_MS,
    DEFAULT_FAILURE_THRESHOLD,
};
pub use ir::{ChatMessageIr, ChatRequestIr, StreamChunkIr, ToolCallDeltaIr, UsageIr};
pub use middleware::{
    GatewayMiddlewareHook, InboundRequestHook, MiddlewareContext, NoopMiddlewareHook,
    OutboundStreamHook,
};
pub use pricing::{
    calculate_cost_and_savings, CostEstimate, ModelPriceEntry, ModelPricingCatalog,
    ResolvedModelPricing,
};
pub use telemetry::{
    TelemetryEvent, TelemetrySink, TelemetrySnapshot, DEFAULT_TELEMETRY_CHANNEL_CAPACITY,
    TELEMETRY_SCHEMA_SQL,
};

#[cfg(test)]
mod tests;
