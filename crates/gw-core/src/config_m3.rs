use std::path::PathBuf;

use gw_vault::VaultUri;
use serde::{Deserialize, Serialize};

use crate::domain::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use crate::error::CoreError;

/// Storage backend selection for `gw-memory` (`core-ir-and-pipeline.md` §2.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryBackendKind {
    #[default]
    Sqlite,
    PostgresRedis,
}

/// Embedding provider selection for `gw-memory` (`core-ir-and-pipeline.md` §2.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingProviderKind {
    #[default]
    DeterministicHash,
    HttpOpenai,
}

/// M3 cognitive memory, `Blackboard`, and MCP sluice configuration (`#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryConfig {
    #[serde(default)]
    pub backend: MemoryBackendKind,
    #[serde(default)]
    pub postgres_dsn_ref: Option<String>,
    #[serde(default)]
    pub redis_url_ref: Option<String>,
    #[serde(default)]
    pub embedding_provider: EmbeddingProviderKind,
    #[serde(default = "default_embedding_dim")]
    pub embedding_dim: usize,
    #[serde(default)]
    pub embedding_url: Option<String>,
    #[serde(default)]
    pub embedding_api_key_ref: Option<String>,
    #[serde(default)]
    pub embedding_model: Option<String>,
    #[serde(default = "default_memory_top_k")]
    pub top_k: usize,
    #[serde(default = "default_internal_l2")]
    pub mcp_max_classification: ProjectClassification,
    #[serde(default = "default_internal_l2")]
    pub mcp_min_write_classification: ProjectClassification,
    #[serde(default = "default_verified_3rd")]
    pub mcp_trust_level: RouteTrustLevel,
    #[serde(default = "default_sleep_queue_capacity")]
    pub sleep_queue_capacity: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            backend: MemoryBackendKind::Sqlite,
            postgres_dsn_ref: None,
            redis_url_ref: None,
            embedding_provider: EmbeddingProviderKind::DeterministicHash,
            embedding_dim: default_embedding_dim(),
            embedding_url: None,
            embedding_api_key_ref: None,
            embedding_model: None,
            top_k: default_memory_top_k(),
            mcp_max_classification: default_internal_l2(),
            mcp_min_write_classification: default_internal_l2(),
            mcp_trust_level: default_verified_3rd(),
            sleep_queue_capacity: default_sleep_queue_capacity(),
        }
    }
}

/// M3 `Scavenger Bot` runtime configuration (`#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotsConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_event_bus_capacity")]
    pub event_bus_capacity: usize,
    #[serde(default = "default_idle_quiet_window_ms")]
    pub idle_quiet_window_ms: u64,
    #[serde(default = "default_canary_prompt")]
    pub canary_prompt: String,
}

impl Default for BotsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            event_bus_capacity: default_event_bus_capacity(),
            idle_quiet_window_ms: default_idle_quiet_window_ms(),
            canary_prompt: default_canary_prompt(),
        }
    }
}

/// Storage backend for `QuotaLedger` (`core-ir-and-pipeline.md` §2.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaBackendKind {
    #[default]
    Sqlite,
    Redis,
}

/// Rolling budget rule configuration for `(role, classification, workflow_scene?)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaRuleConfig {
    pub role: String,
    pub classification: ProjectClassification,
    #[serde(default, alias = "scene")]
    pub workflow_scene: Option<WorkflowScene>,
    pub window_seconds: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
}

/// Enterprise OIDC / Bearer JWT verifier configuration (`#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnterpriseOidcConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub issuer: Option<String>,
    #[serde(default)]
    pub audience: Option<String>,
    #[serde(default)]
    pub hmac_secret_ref: Option<String>,
    #[serde(default)]
    pub public_key_pem_path: Option<PathBuf>,
    #[serde(default)]
    pub jwks_json_path: Option<PathBuf>,
    #[serde(default = "default_role_claim")]
    pub role_claim: String,
}

impl Default for EnterpriseOidcConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            issuer: None,
            audience: None,
            hmac_secret_ref: None,
            public_key_pem_path: None,
            jwks_json_path: None,
            role_claim: default_role_claim(),
        }
    }
}

/// Enterprise 5-tuple `Casbin` and `QuotaLedger` configuration (`#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseCasbinConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_casbin_role")]
    pub default_role: String,
    #[serde(default = "default_casbin_model_path")]
    pub model_path: PathBuf,
    #[serde(default = "default_casbin_policy_path")]
    pub policy_path: PathBuf,
    #[serde(default)]
    pub quota_backend: QuotaBackendKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redis_url_ref: Option<String>,
    #[serde(default)]
    pub quotas: Vec<QuotaRuleConfig>,
}

impl Default for EnterpriseCasbinConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_role: default_casbin_role(),
            model_path: default_casbin_model_path(),
            policy_path: default_casbin_policy_path(),
            quota_backend: QuotaBackendKind::Sqlite,
            redis_url_ref: None,
            quotas: Vec::new(),
        }
    }
}

/// Enterprise `Reversible Pseudonymization` configuration (`#[serde(default)]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnterprisePseudonymizationConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub sensitive_literals: Vec<String>,
    #[serde(default)]
    pub sensitive_domains: Vec<String>,
}

/// Enterprise non-blocking OTLP/HTTP trace exporter configuration (`#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnterpriseOtelConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_otlp_http_endpoint")]
    pub otlp_http_endpoint: String,
    #[serde(default = "default_otel_service_name")]
    pub service_name: String,
    #[serde(default = "default_otel_channel_capacity")]
    pub channel_capacity: usize,
    #[serde(default = "default_otel_recent_ring_capacity")]
    pub recent_ring_capacity: usize,
}

impl Default for EnterpriseOtelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            otlp_http_endpoint: default_otlp_http_endpoint(),
            service_name: default_otel_service_name(),
            channel_capacity: default_otel_channel_capacity(),
            recent_ring_capacity: default_otel_recent_ring_capacity(),
        }
    }
}

/// Top-level enterprise governance configuration (`enabled: false` master kill-switch by default).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub oidc: EnterpriseOidcConfig,
    #[serde(default)]
    pub casbin: EnterpriseCasbinConfig,
    #[serde(default)]
    pub pseudonymization: EnterprisePseudonymizationConfig,
    #[serde(default)]
    pub otel: EnterpriseOtelConfig,
}

pub(crate) fn validate_m3_config(
    memory: &MemoryConfig,
    bots: &BotsConfig,
    enterprise: &EnterpriseConfig,
) -> Result<(), CoreError> {
    validate_memory_config(memory)?;
    validate_bots_config(bots)?;
    validate_enterprise_config(enterprise, memory)?;
    Ok(())
}

fn validate_optional_vault_ref(label: &str, value: Option<&str>) -> Result<(), CoreError> {
    if let Some(raw) = value {
        VaultUri::parse(raw).map_err(|err| {
            CoreError::InvalidConfig(format!("{label} must be a valid vault:// URI: {err}"))
        })?;
    }
    Ok(())
}

fn validate_memory_config(memory: &MemoryConfig) -> Result<(), CoreError> {
    if memory.embedding_dim == 0 {
        return Err(CoreError::InvalidConfig(
            "memory.embedding_dim must be >= 1".to_string(),
        ));
    }
    if memory.top_k == 0 {
        return Err(CoreError::InvalidConfig(
            "memory.top_k must be >= 1".to_string(),
        ));
    }
    if memory.sleep_queue_capacity == 0 {
        return Err(CoreError::InvalidConfig(
            "memory.sleep_queue_capacity must be >= 1".to_string(),
        ));
    }
    validate_optional_vault_ref(
        "memory.postgres_dsn_ref",
        memory.postgres_dsn_ref.as_deref(),
    )?;
    validate_optional_vault_ref("memory.redis_url_ref", memory.redis_url_ref.as_deref())?;
    validate_optional_vault_ref(
        "memory.embedding_api_key_ref",
        memory.embedding_api_key_ref.as_deref(),
    )?;

    if memory.backend == MemoryBackendKind::PostgresRedis && memory.postgres_dsn_ref.is_none() {
        return Err(CoreError::InvalidConfig(
            "memory.postgres_dsn_ref is required when memory.backend == 'postgres_redis'"
                .to_string(),
        ));
    }
    if memory.embedding_provider == EmbeddingProviderKind::HttpOpenai {
        let valid_url = memory
            .embedding_url
            .as_deref()
            .map(str::trim)
            .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"));
        if !valid_url {
            return Err(CoreError::InvalidConfig(
                "memory.embedding_url must start with http:// or https:// when memory.embedding_provider == 'http_openai'".to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_bots_config(bots: &BotsConfig) -> Result<(), CoreError> {
    if bots.event_bus_capacity == 0 {
        return Err(CoreError::InvalidConfig(
            "bots.event_bus_capacity must be >= 1".to_string(),
        ));
    }
    if bots.canary_prompt.trim().is_empty() {
        return Err(CoreError::InvalidConfig(
            "bots.canary_prompt must not be empty".to_string(),
        ));
    }
    Ok(())
}

fn validate_enterprise_config(
    enterprise: &EnterpriseConfig,
    memory: &MemoryConfig,
) -> Result<(), CoreError> {
    validate_optional_vault_ref(
        "enterprise.oidc.hmac_secret_ref",
        enterprise.oidc.hmac_secret_ref.as_deref(),
    )?;
    validate_optional_vault_ref(
        "enterprise.casbin.redis_url_ref",
        enterprise.casbin.redis_url_ref.as_deref(),
    )?;

    if enterprise.casbin.default_role.trim().is_empty() {
        return Err(CoreError::InvalidConfig(
            "enterprise.casbin.default_role must not be empty".to_string(),
        ));
    }
    if enterprise.otel.channel_capacity == 0 {
        return Err(CoreError::InvalidConfig(
            "enterprise.otel.channel_capacity must be >= 1".to_string(),
        ));
    }
    if enterprise.otel.recent_ring_capacity == 0 {
        return Err(CoreError::InvalidConfig(
            "enterprise.otel.recent_ring_capacity must be >= 1".to_string(),
        ));
    }

    for (idx, quota) in enterprise.casbin.quotas.iter().enumerate() {
        validate_quota_rule(idx, quota)?;
    }

    if enterprise.enabled && enterprise.oidc.enabled {
        if enterprise.oidc.role_claim.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "enterprise.oidc.role_claim must not be empty when OIDC is enabled".to_string(),
            ));
        }
        let has_hmac = enterprise
            .oidc
            .hmac_secret_ref
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_pem = enterprise
            .oidc
            .public_key_pem_path
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty());
        let has_jwks = enterprise
            .oidc
            .jwks_json_path
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty());
        if !(has_hmac || has_pem || has_jwks) {
            return Err(CoreError::InvalidConfig(
                "enterprise.oidc.enabled requires at least one of hmac_secret_ref, public_key_pem_path, or jwks_json_path".to_string(),
            ));
        }
    }

    if enterprise.enabled
        && enterprise.casbin.enabled
        && enterprise.casbin.quota_backend == QuotaBackendKind::Redis
        && enterprise.casbin.redis_url_ref.is_none()
        && memory.redis_url_ref.is_none()
    {
        return Err(CoreError::InvalidConfig(
            "enterprise.casbin.quota_backend == 'redis' requires memory.redis_url_ref or enterprise.casbin.redis_url_ref".to_string(),
        ));
    }

    Ok(())
}

fn validate_quota_rule(idx: usize, quota: &QuotaRuleConfig) -> Result<(), CoreError> {
    if quota.role.trim().is_empty() {
        return Err(CoreError::InvalidConfig(format!(
            "enterprise.casbin.quotas[{idx}].role must not be empty"
        )));
    }
    if quota.window_seconds == 0 {
        return Err(CoreError::InvalidConfig(format!(
            "enterprise.casbin.quotas[{idx}].window_seconds must be >= 1"
        )));
    }
    if let Some(cost) = quota.max_cost_usd {
        if !cost.is_finite() || cost < 0.0 {
            return Err(CoreError::InvalidConfig(format!(
                "enterprise.casbin.quotas[{idx}].max_cost_usd must be finite and >= 0.0"
            )));
        }
    }
    if quota.max_tokens.is_none() && quota.max_cost_usd.is_none() {
        return Err(CoreError::InvalidConfig(format!(
            "enterprise.casbin.quotas[{idx}] must specify at least one of max_tokens or max_cost_usd"
        )));
    }
    Ok(())
}

const fn default_embedding_dim() -> usize {
    64
}

const fn default_memory_top_k() -> usize {
    3
}

const fn default_internal_l2() -> ProjectClassification {
    ProjectClassification::InternalL2
}

const fn default_verified_3rd() -> RouteTrustLevel {
    RouteTrustLevel::Verified3rd
}

const fn default_sleep_queue_capacity() -> usize {
    512
}

const fn default_true() -> bool {
    true
}

const fn default_event_bus_capacity() -> usize {
    2048
}

const fn default_idle_quiet_window_ms() -> u64 {
    2000
}

fn default_canary_prompt() -> String {
    "Reply with exact token: GATEWAY_CANARY_OK".to_string()
}

fn default_role_claim() -> String {
    "role".to_string()
}

fn default_casbin_role() -> String {
    "developer".to_string()
}

fn default_casbin_model_path() -> PathBuf {
    PathBuf::from("configs/casbin_model.conf")
}

fn default_casbin_policy_path() -> PathBuf {
    PathBuf::from("configs/casbin_policy.csv")
}

fn default_otlp_http_endpoint() -> String {
    "http://127.0.0.1:4318/v1/traces".to_string()
}

fn default_otel_service_name() -> String {
    "agentic-ai-gateway".to_string()
}

const fn default_otel_channel_capacity() -> usize {
    1024
}

const fn default_otel_recent_ring_capacity() -> usize {
    128
}
