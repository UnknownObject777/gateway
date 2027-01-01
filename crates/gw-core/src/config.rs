use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use gw_vault::VaultUri;
use serde::{Deserialize, Serialize};

use crate::config_m3::{validate_m3_config, BotsConfig, EnterpriseConfig, MemoryConfig};
use crate::domain::{ActiveTier, RouteTrustLevel, StreamOptionsMode};
use crate::error::CoreError;

/// Top-level `gateway.yaml` configuration schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub vault: VaultConfig,
    #[serde(default = "default_pricing_catalog_path")]
    pub pricing_catalog_path: Option<PathBuf>,
    #[serde(default = "default_skills_dirs")]
    pub skills_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub tracks: Vec<TrackConfig>,
    #[serde(default)]
    pub model_aliases: BTreeMap<String, ModelAliasConfig>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelOverrideConfig>,
    #[serde(default)]
    pub guards: GuardConfig,
    #[serde(default)]
    pub middleware: MiddlewareConfig,
    #[serde(default)]
    pub memory: MemoryConfig,
    #[serde(default)]
    pub bots: BotsConfig,
    #[serde(default)]
    pub enterprise: EnterpriseConfig,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            storage: StorageConfig::default(),
            vault: VaultConfig::default(),
            pricing_catalog_path: default_pricing_catalog_path(),
            skills_dirs: default_skills_dirs(),
            tracks: Vec::new(),
            model_aliases: BTreeMap::new(),
            models: BTreeMap::new(),
            guards: GuardConfig::default(),
            middleware: MiddlewareConfig::default(),
            memory: MemoryConfig::default(),
            bots: BotsConfig::default(),
            enterprise: EnterpriseConfig::default(),
        }
    }
}

impl GatewayConfig {
    /// Loads and validates a YAML configuration file from disk.
    pub fn from_yaml_file(path: &Path) -> Result<Self, CoreError> {
        let raw = std::fs::read_to_string(path).map_err(|source| CoreError::ConfigIo {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_yaml_str(&raw)
    }

    /// Parses and validates a YAML configuration string.
    pub fn from_yaml_str(raw: &str) -> Result<Self, CoreError> {
        let cfg: Self = serde_yaml::from_str(raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates track definitions, `vault://` URIs, alias references, and numeric bounds.
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.server.bind_addr.trim().is_empty() || !self.server.bind_addr.contains(':') {
            return Err(CoreError::InvalidConfig(format!(
                "invalid server.bind_addr: '{}'",
                self.server.bind_addr
            )));
        }
        if self.storage.sqlite_path.as_os_str().is_empty() {
            return Err(CoreError::InvalidConfig(
                "storage.sqlite_path must not be empty".to_string(),
            ));
        }

        let seen_ids = validate_tracks(&self.tracks)?;
        validate_aliases(&self.model_aliases, &seen_ids)?;
        validate_model_overrides(&self.models)?;
        validate_guards(&self.guards)?;
        validate_m3_config(&self.memory, &self.bots, &self.enterprise)?;
        Ok(())
    }
}

fn validate_tracks(tracks: &[TrackConfig]) -> Result<HashSet<String>, CoreError> {
    let mut seen_ids = HashSet::new();
    for track in tracks {
        if track.id.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "track.id must not be empty".to_string(),
            ));
        }
        if !seen_ids.insert(track.id.clone()) {
            return Err(CoreError::InvalidConfig(format!(
                "duplicate track id: '{}'",
                track.id
            )));
        }
        if track.provider.trim().is_empty() {
            return Err(CoreError::InvalidConfig(format!(
                "track '{}' provider must not be empty",
                track.id
            )));
        }
        if !(track.base_url.starts_with("http://") || track.base_url.starts_with("https://")) {
            return Err(CoreError::InvalidConfig(format!(
                "track '{}' base_url must start with http:// or https://",
                track.id
            )));
        }
        VaultUri::parse(&track.api_key_ref).map_err(|err| {
            CoreError::InvalidConfig(format!("track '{}' api_key_ref: {err}", track.id))
        })?;
    }

    for track in tracks {
        if let Some(ref baseline) = track.baseline_track {
            if baseline == &track.id || !seen_ids.contains(baseline) {
                return Err(CoreError::InvalidConfig(format!(
                    "track '{}' references invalid baseline_track '{baseline}'",
                    track.id
                )));
            }
        }
    }
    Ok(seen_ids)
}

fn validate_aliases(
    aliases: &BTreeMap<String, ModelAliasConfig>,
    seen_ids: &HashSet<String>,
) -> Result<(), CoreError> {
    for (alias, entry) in aliases {
        if alias.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "model_aliases key must not be empty".to_string(),
            ));
        }
        if entry.upstream_model.trim().is_empty() {
            return Err(CoreError::InvalidConfig(format!(
                "model_aliases['{alias}'].upstream_model must not be empty"
            )));
        }
        if !seen_ids.contains(&entry.track) {
            return Err(CoreError::InvalidConfig(format!(
                "model_aliases['{alias}'] references unknown track '{}'",
                entry.track
            )));
        }
        validate_optional_rate(
            &format!("model_aliases.{alias}.input_cost_per_token"),
            entry.input_cost_per_token,
        )?;
        validate_optional_rate(
            &format!("model_aliases.{alias}.output_cost_per_token"),
            entry.output_cost_per_token,
        )?;
        validate_optional_rate(
            &format!("model_aliases.{alias}.cache_read_input_token_cost"),
            entry.cache_read_input_token_cost,
        )?;
        validate_optional_rate(
            &format!("model_aliases.{alias}.output_cost_per_reasoning_token"),
            entry.output_cost_per_reasoning_token,
        )?;
    }
    Ok(())
}

fn validate_model_overrides(
    models: &BTreeMap<String, ModelOverrideConfig>,
) -> Result<(), CoreError> {
    for (model_id, entry) in models {
        if model_id.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "models key must not be empty".to_string(),
            ));
        }
        validate_optional_rate(
            &format!("models.{model_id}.input_cost_per_token"),
            entry.input_cost_per_token,
        )?;
        validate_optional_rate(
            &format!("models.{model_id}.output_cost_per_token"),
            entry.output_cost_per_token,
        )?;
        validate_optional_rate(
            &format!("models.{model_id}.cache_read_input_token_cost"),
            entry.cache_read_input_token_cost,
        )?;
        validate_optional_rate(
            &format!("models.{model_id}.output_cost_per_reasoning_token"),
            entry.output_cost_per_reasoning_token,
        )?;
    }
    Ok(())
}

fn validate_optional_rate(label: &str, value: Option<f64>) -> Result<(), CoreError> {
    if let Some(rate) = value {
        if !rate.is_finite() || rate < 0.0 {
            return Err(CoreError::InvalidConfig(format!(
                "{label} must be finite and non-negative (got {rate})"
            )));
        }
    }
    Ok(())
}

fn validate_guards(guards: &GuardConfig) -> Result<(), CoreError> {
    if guards.fold_max_lines == 0 {
        return Err(CoreError::InvalidConfig(
            "guards.fold_max_lines must be >= 1".to_string(),
        ));
    }
    if guards.fold_max_bytes == 0 {
        return Err(CoreError::InvalidConfig(
            "guards.fold_max_bytes must be >= 1".to_string(),
        ));
    }
    if guards.max_archived_blobs == 0 {
        return Err(CoreError::InvalidConfig(
            "guards.max_archived_blobs must be >= 1".to_string(),
        ));
    }
    if guards.max_archived_bytes == 0 {
        return Err(CoreError::InvalidConfig(
            "guards.max_archived_bytes must be >= 1".to_string(),
        ));
    }
    if guards.thrashing_lru_capacity == 0 {
        return Err(CoreError::InvalidConfig(
            "guards.thrashing_lru_capacity must be >= 1".to_string(),
        ));
    }
    Ok(())
}

/// HTTP server bind settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind_addr")]
    pub bind_addr: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: default_bind_addr(),
        }
    }
}

/// Persistent SQLite storage settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    #[serde(default = "default_sqlite_path")]
    pub sqlite_path: PathBuf,
    /// Keep telemetry from the last N days. Omit for no age limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<NonZeroU32>,
    /// Keep at most N telemetry rows. Omit for no count limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<NonZeroU32>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            sqlite_path: default_sqlite_path(),
            retention_days: None,
            max_rows: None,
        }
    }
}

/// `Credential Broker` fallback configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultConfig {
    #[serde(default = "default_true")]
    pub allow_env_fallback: bool,
    #[serde(default)]
    pub env_mappings: BTreeMap<String, String>,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            allow_env_fallback: true,
            env_mappings: BTreeMap::new(),
        }
    }
}

/// Upstream `Compute Track` configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackConfig {
    pub id: String,
    pub provider: String,
    pub base_url: String,
    pub api_key_ref: String,
    pub trust_level: RouteTrustLevel,
    pub tier: ActiveTier,
    #[serde(default)]
    pub stream_options_mode: StreamOptionsMode,
    #[serde(default = "default_priority")]
    pub priority: u32,
    #[serde(default)]
    pub baseline_track: Option<String>,
}

/// Model alias mapping and Tier 1 pricing/context overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelAliasConfig {
    pub track: String,
    pub upstream_model: String,
    #[serde(default)]
    pub tier: Option<ActiveTier>,
    #[serde(default)]
    pub model_family: Option<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub input_cost_per_token: Option<f64>,
    #[serde(default)]
    pub output_cost_per_token: Option<f64>,
    #[serde(default)]
    pub cache_read_input_token_cost: Option<f64>,
    #[serde(default)]
    pub output_cost_per_reasoning_token: Option<f64>,
}

/// Runtime guard configuration for `Tool Output Folding` and `Spot Escalation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardConfig {
    #[serde(default = "default_fold_max_lines")]
    pub fold_max_lines: usize,
    #[serde(default = "default_fold_max_bytes")]
    pub fold_max_bytes: usize,
    #[serde(default = "default_max_archived_blobs")]
    pub max_archived_blobs: usize,
    #[serde(default = "default_max_archived_bytes")]
    pub max_archived_bytes: u64,
    #[serde(default = "default_thrashing_lru_capacity")]
    pub thrashing_lru_capacity: usize,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            fold_max_lines: default_fold_max_lines(),
            fold_max_bytes: default_fold_max_bytes(),
            max_archived_blobs: default_max_archived_blobs(),
            max_archived_bytes: default_max_archived_bytes(),
            thrashing_lru_capacity: default_thrashing_lru_capacity(),
        }
    }
}

/// Per-model Tier 1 pricing and capability overrides in `gateway.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelOverrideConfig {
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub input_cost_per_token: Option<f64>,
    #[serde(default)]
    pub output_cost_per_token: Option<f64>,
    #[serde(default)]
    pub cache_read_input_token_cost: Option<f64>,
    #[serde(default)]
    pub output_cost_per_reasoning_token: Option<f64>,
    #[serde(default)]
    pub supports_function_calling: Option<bool>,
    #[serde(default)]
    pub supports_reasoning: Option<bool>,
    #[serde(default)]
    pub supports_prompt_caching: Option<bool>,
    #[serde(default)]
    pub supports_logprobs: Option<bool>,
}

/// Reserved Tower middleware hook registration list (empty in M1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiddlewareConfig {
    #[serde(default)]
    pub reserved_hooks: Vec<String>,
}

fn default_bind_addr() -> String {
    "127.0.0.1:8787".to_string()
}

fn default_sqlite_path() -> PathBuf {
    PathBuf::from("./data/gateway.db")
}

#[allow(clippy::unnecessary_wraps)]
fn default_pricing_catalog_path() -> Option<PathBuf> {
    Some(PathBuf::from("configs/model_prices_trimmed.json"))
}

fn default_skills_dirs() -> Vec<PathBuf> {
    vec![PathBuf::from(".agents/skills")]
}

const fn default_true() -> bool {
    true
}

const fn default_priority() -> u32 {
    100
}

const fn default_fold_max_lines() -> usize {
    200
}

const fn default_fold_max_bytes() -> usize {
    16_384
}

const fn default_max_archived_blobs() -> usize {
    500
}

const fn default_max_archived_bytes() -> u64 {
    64 * 1024 * 1024
}

const fn default_thrashing_lru_capacity() -> usize {
    512
}
