use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub(crate) use crate::config_m3_validate::validate_m3_config;
use crate::domain::{ProjectClassification, RouteTrustLevel, WorkflowScene};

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
