use std::path::PathBuf;
use std::sync::Arc;

use gw_core::{GatewayConfig, TrackHealthRegistry};
use gw_vault::{
    CredentialBroker, CredentialBrokerOptions, KeyringSecretProvider, SecretProvider,
    SecretRedactor, VaultUri,
};

/// Builds `CredentialBrokerOptions` from `GatewayConfig` (`vault.allow_env_fallback`,
/// `vault.env_mappings`, and local `.env` fallback).
#[must_use]
pub(crate) fn broker_options_from_config(config: &GatewayConfig) -> CredentialBrokerOptions {
    CredentialBrokerOptions {
        allow_env_fallback: config.vault.allow_env_fallback,
        env_mappings: config.vault.env_mappings.clone(),
        dotenv_path: Some(PathBuf::from(".env")),
    }
}

/// Bootstraps a shared `(Arc<SecretRedactor>, Arc<CredentialBroker>)` for `gw-cli` subcommands
/// (`serve`, `report`, `bot`, `bench`), pre-resolving all configured `tracks[*].api_key_ref`,
/// M3 `vault://` references (`memory.*` and `enterprise.*`), and `vault.env_mappings` keys.
#[must_use]
pub(crate) fn bootstrap_cli_vault(
    config: &GatewayConfig,
    health_registry: Option<&TrackHealthRegistry>,
) -> (Arc<SecretRedactor>, Arc<CredentialBroker>) {
    bootstrap_cli_vault_with_provider(
        config,
        Arc::new(KeyringSecretProvider::new()),
        Some(PathBuf::from(".env")),
        health_registry,
    )
}

#[must_use]
pub(crate) fn bootstrap_cli_vault_with_provider(
    config: &GatewayConfig,
    provider: Arc<dyn SecretProvider>,
    dotenv_path: Option<PathBuf>,
    health_registry: Option<&TrackHealthRegistry>,
) -> (Arc<SecretRedactor>, Arc<CredentialBroker>) {
    let redactor = Arc::new(SecretRedactor::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions {
            allow_env_fallback: config.vault.allow_env_fallback,
            env_mappings: config.vault.env_mappings.clone(),
            dotenv_path,
        },
    ));

    let track_refs: Vec<(&str, &str)> = config
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.api_key_ref.as_str()))
        .collect();
    for (track_id, outcome) in broker.register_tracks(track_refs) {
        if let Some(registry) = health_registry {
            registry.set_configured(&track_id, outcome.is_ok());
        }
    }

    let m3_refs = [
        config.memory.postgres_dsn_ref.as_deref(),
        config.memory.redis_url_ref.as_deref(),
        config.memory.embedding_api_key_ref.as_deref(),
        config.enterprise.oidc.hmac_secret_ref.as_deref(),
        config.enterprise.casbin.redis_url_ref.as_deref(),
    ];
    for maybe_ref in m3_refs.into_iter().flatten() {
        let trimmed = maybe_ref.trim();
        if !trimmed.is_empty() {
            let _ = broker.resolve_with_source(trimmed);
        }
    }

    for key_name in config.vault.env_mappings.keys() {
        if let Ok(uri) = VaultUri::parse(&format!("vault://{key_name}")) {
            let _ = broker.resolve_with_source(&uri.to_string());
        }
    }

    (redactor, broker)
}

#[cfg(test)]
mod tests {
    use gw_core::{ActiveTier, RouteTrustLevel, StreamOptionsMode, TrackConfig};
    use gw_vault::InMemorySecretProvider;

    use super::*;

    #[test]
    fn bootstrap_with_provider_marks_track_readiness_and_registers_all_m3_refs() {
        let provider = Arc::new(InMemorySecretProvider::new());
        provider
            .set_secret("track_ok", "dummy-provider-track-secret-11")
            .expect("set track");
        provider
            .set_secret("oidc_hmac", "dummy-provider-oidc-secret-22")
            .expect("set oidc");

        let mut cfg = GatewayConfig::default();
        cfg.vault.allow_env_fallback = false;
        cfg.tracks.push(TrackConfig {
            id: "t_ok".to_string(),
            provider: "nvidia_nim".to_string(),
            base_url: "http://127.0.0.1:9999/v1".to_string(),
            api_key_ref: "vault://track_ok".to_string(),
            trust_level: RouteTrustLevel::Verified3rd,
            tier: ActiveTier::FlagshipMinimal,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 1,
            baseline_track: None,
        });
        cfg.tracks.push(TrackConfig {
            id: "t_missing".to_string(),
            provider: "nvidia_nim".to_string(),
            base_url: "http://127.0.0.1:9999/v1".to_string(),
            api_key_ref: "vault://track_missing".to_string(),
            trust_level: RouteTrustLevel::Verified3rd,
            tier: ActiveTier::FlagshipMinimal,
            stream_options_mode: StreamOptionsMode::Never,
            priority: 2,
            baseline_track: None,
        });
        cfg.enterprise.oidc.hmac_secret_ref = Some("vault://oidc_hmac".to_string());

        let registry = TrackHealthRegistry::from_tracks(&cfg.tracks);
        let (redactor, _broker) =
            bootstrap_cli_vault_with_provider(&cfg, provider, None, Some(&registry));

        assert!(registry.get("t_ok").expect("t_ok").configured);
        assert!(!registry.get("t_missing").expect("t_missing").configured);
        assert_eq!(
            redactor.redact("a=dummy-provider-track-secret-11 b=dummy-provider-oidc-secret-22"),
            "a=[GATEWAY_REDACTED_SECRET] b=[GATEWAY_REDACTED_SECRET]"
        );
    }
}
