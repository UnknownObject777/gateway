use gw_vault::VaultUri;

use crate::config_m3::{
    BotsConfig, EmbeddingProviderKind, EnterpriseConfig, MemoryBackendKind, MemoryConfig,
    QuotaBackendKind, QuotaRuleConfig,
};
use crate::error::CoreError;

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
