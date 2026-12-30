use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gw_bots::{
    BotEventBus, CanaryProbeTarget, ForegroundActivityTracker, ProposalStore,
    ReqwestCanaryTransport, ScavengerBotRuntime, ScavengerPolicy,
};
use gw_core::{
    EmbeddingProviderKind, GatewayConfig, MemoryBackendKind, QuotaBackendKind, RouteTrustLevel,
    TrackHealthRegistry,
};
use gw_enterprise::{
    CasbinGovernor, OidcAuthenticator, OidcConfig, OtelTracer, OtelTracerConfig, QuotaRule,
    RedisQuotaLedger, ReversiblePseudonymizer, SqliteQuotaLedger,
};
use gw_memory::{
    DeterministicHashEmbedder, EmbeddingProvider, HttpOpenAiEmbedder, MemoryBackend,
    PostgresRedisMemoryStore, SqliteMemoryStore,
};
use gw_proxy::EnterpriseProxyHandle;
use gw_vault::{CredentialBroker, SecretRedactor};
use tokio::sync::watch;

use crate::error::CliError;
use crate::m3_bot_adapters::{MemoryBackendBotAdapter, PseudonymizerRuleSink};

pub(crate) struct ScavengerWiringDeps<'a> {
    pub config: &'a GatewayConfig,
    pub event_bus: Arc<BotEventBus>,
    pub activity_tracker: ForegroundActivityTracker,
    pub proposal_store: ProposalStore,
    pub redactor: Arc<SecretRedactor>,
    pub health_registry: Arc<TrackHealthRegistry>,
    pub broker: &'a CredentialBroker,
    pub memory: Arc<dyn MemoryBackend>,
}

/// Builds the configured `MemoryBackend` (`SqliteMemoryStore` or `PostgresRedisMemoryStore`)
/// and `EmbeddingProvider` (`DeterministicHashEmbedder` or `HttpOpenAiEmbedder`).
pub(crate) async fn build_memory_backend(
    config: &GatewayConfig,
    sqlite_path: &Path,
    broker: &CredentialBroker,
    redactor: &Arc<SecretRedactor>,
    http_client: reqwest::Client,
) -> Result<Arc<dyn MemoryBackend>, CliError> {
    let embedder: Arc<dyn EmbeddingProvider> = match config.memory.embedding_provider {
        EmbeddingProviderKind::DeterministicHash => {
            Arc::new(DeterministicHashEmbedder::new(config.memory.embedding_dim)?)
        }
        EmbeddingProviderKind::HttpOpenai => {
            let url = config.memory.embedding_url.as_deref().ok_or_else(|| {
                CliError::InvalidArgument(
                    "memory.embedding_url is required for http_openai provider".to_string(),
                )
            })?;
            let model = config
                .memory
                .embedding_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("text-embedding-3-small");
            let api_key = match config.memory.embedding_api_key_ref.as_deref() {
                Some(key_ref) => Some(broker.resolve(key_ref)?),
                None => None,
            };
            Arc::new(HttpOpenAiEmbedder::new(
                http_client,
                url,
                model,
                api_key,
                config.memory.embedding_dim,
                Arc::clone(redactor),
            )?)
        }
    };

    match config.memory.backend {
        MemoryBackendKind::Sqlite => Ok(Arc::new(SqliteMemoryStore::open(
            sqlite_path,
            Arc::clone(redactor),
            embedder,
        )?)),
        MemoryBackendKind::PostgresRedis => {
            let dsn_ref = config.memory.postgres_dsn_ref.as_deref().ok_or_else(|| {
                CliError::InvalidArgument(
                    "memory.postgres_dsn_ref is required for postgres_redis backend".to_string(),
                )
            })?;
            let pg_dsn = broker.resolve(dsn_ref)?;
            let redis_url = match config.memory.redis_url_ref.as_deref() {
                Some(redis_ref) => Some(broker.resolve(redis_ref)?),
                None => None,
            };
            Ok(Arc::new(
                PostgresRedisMemoryStore::connect(
                    &pg_dsn,
                    redis_url.as_deref(),
                    Arc::clone(redactor),
                    embedder,
                )
                .await?,
            ))
        }
    }
}

/// Initializes `ReversiblePseudonymizer` and `ProposalStore`, wiring all 4 approval sinks and
/// replaying persisted `approved_route_overrides` and `approved_pseudonym_rules` on startup.
pub(crate) fn build_pseudonymizer_and_proposal_store(
    config: &GatewayConfig,
    sqlite_path: &Path,
    redactor: &Arc<SecretRedactor>,
    memory: Arc<dyn MemoryBackend>,
    health_registry: Arc<TrackHealthRegistry>,
) -> Result<(Arc<ReversiblePseudonymizer>, ProposalStore), CliError> {
    let pseudonymizer = if config.enterprise.enabled && config.enterprise.pseudonymization.enabled {
        Arc::new(ReversiblePseudonymizer::new(
            config
                .enterprise
                .pseudonymization
                .sensitive_literals
                .iter()
                .cloned(),
            config
                .enterprise
                .pseudonymization
                .sensitive_domains
                .iter()
                .cloned(),
        )?)
    } else {
        Arc::new(ReversiblePseudonymizer::empty())
    };

    let proposal_store = ProposalStore::open(sqlite_path, Arc::clone(redactor))?
        .with_skills_dirs(config.skills_dirs.clone())
        .with_dicl_sink(Arc::new(MemoryBackendBotAdapter(memory)))
        .with_pseudonym_sink(Arc::new(PseudonymizerRuleSink(Arc::clone(&pseudonymizer))));

    for route_ov in proposal_store.load_approved_route_overrides()? {
        health_registry.apply_route_override(
            &route_ov.track_id,
            route_ov.priority_override,
            route_ov.demoted,
        );
    }
    let proposal_store = proposal_store.with_health_registry(health_registry);
    for rule in proposal_store.load_approved_pseudonym_rules()? {
        pseudonymizer.register_rule(rule.rule_kind, &rule.pattern)?;
    }

    Ok((pseudonymizer, proposal_store))
}

/// Non-blocking single-tick reconciliation of SQLite `approved_route_overrides` and
/// `approved_pseudonym_rules` into the live `gw serve` runtime (`TrackHealthRegistry` +
/// `ReversiblePseudonymizer`) via `tokio::task::spawn_blocking`.
pub(crate) async fn refresh_approved_proposals_once(
    proposal_store: &ProposalStore,
    health_registry: &Arc<TrackHealthRegistry>,
    pseudonymizer: &Arc<ReversiblePseudonymizer>,
) -> Result<(), CliError> {
    let store = proposal_store.clone();
    let (route_overrides, pseudonym_rules) = tokio::task::spawn_blocking(move || {
        let routes = store.load_approved_route_overrides()?;
        let rules = store.load_approved_pseudonym_rules()?;
        Ok::<_, gw_bots::BotError>((routes, rules))
    })
    .await
    .map_err(|err| std::io::Error::other(format!("proposal sync blocking task failed: {err}")))??;

    health_registry.reconcile_route_overrides(
        route_overrides
            .into_iter()
            .map(|ov| (ov.track_id, ov.priority_override, ov.demoted)),
    );

    for rule in pseudonym_rules {
        pseudonymizer.register_rule(rule.rule_kind, &rule.pattern)?;
    }

    Ok(())
}

/// Spawns a non-blocking background polling loop that reconciles cross-process `gw bot approve`
/// changes from SQLite into `TrackHealthRegistry` and `ReversiblePseudonymizer` until shutdown.
pub(crate) fn spawn_approved_proposals_sync_loop(
    proposal_store: ProposalStore,
    health_registry: Arc<TrackHealthRegistry>,
    pseudonymizer: Arc<ReversiblePseudonymizer>,
    interval: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let poll_every = interval.max(Duration::from_millis(10));
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(poll_every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume immediate initial tick since startup already replayed persisted approvals.
        ticker.tick().await;

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    if let Err(err) = refresh_approved_proposals_once(
                        &proposal_store,
                        &health_registry,
                        &pseudonymizer,
                    )
                    .await
                    {
                        tracing::warn!(error = %err, "failed refreshing approved bot proposals");
                    }
                }
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    })
}

fn build_canary_targets(
    config: &GatewayConfig,
    broker: &CredentialBroker,
) -> Vec<CanaryProbeTarget> {
    let mut targets = Vec::new();
    for track in &config.tracks {
        if track.trust_level != RouteTrustLevel::UntrustedRelay {
            continue;
        }
        let Ok(token) = broker.resolve(&track.api_key_ref) else {
            continue;
        };
        let model = config
            .model_aliases
            .values()
            .find(|alias| alias.track == track.id)
            .map_or_else(
                || "canary".to_string(),
                |alias| alias.upstream_model.clone(),
            );
        let endpoint = format!("{}/chat/completions", track.base_url.trim_end_matches('/'));
        targets.push(
            CanaryProbeTarget::new(&track.id, endpoint, model)
                .with_bearer_token(token)
                .with_canary_prompt(config.bots.canary_prompt.clone()),
        );
    }
    targets
}

pub(crate) fn build_scavenger_runtime(deps: ScavengerWiringDeps<'_>) -> Arc<ScavengerBotRuntime> {
    let policy = ScavengerPolicy::new(deps.config.bots.idle_quiet_window_ms);
    let transport =
        Arc::new(ReqwestCanaryTransport::default().with_redactor(Arc::clone(&deps.redactor)));
    let targets = build_canary_targets(deps.config, deps.broker);
    let maintenance = Arc::new(MemoryBackendBotAdapter(deps.memory));

    Arc::new(
        ScavengerBotRuntime::new(
            deps.event_bus,
            deps.activity_tracker,
            policy,
            deps.proposal_store,
            deps.redactor,
        )
        .with_health_registry(deps.health_registry)
        .with_canary_transport(transport)
        .with_canary_targets(targets)
        .with_memory_maintenance(maintenance),
    )
}

/// Builds `EnterpriseProxyHandle`, failing closed at startup if any enabled enterprise feature
/// (`oidc`, `casbin`, `quotas`, `pseudonymization`, `otel`) has invalid credentials or files.
pub(crate) async fn build_enterprise_handle(
    config: &GatewayConfig,
    sqlite_path: &Path,
    broker: &CredentialBroker,
    redactor: &Arc<SecretRedactor>,
    http_client: &reqwest::Client,
    pseudonymizer: Arc<ReversiblePseudonymizer>,
) -> Result<EnterpriseProxyHandle, CliError> {
    let mut handle = EnterpriseProxyHandle::default().with_pseudonymizer(pseudonymizer);
    if !config.enterprise.enabled {
        return Ok(handle);
    }

    if config.enterprise.oidc.enabled {
        let oidc_cfg = OidcConfig {
            hmac_secret_ref: config.enterprise.oidc.hmac_secret_ref.clone(),
            public_key_pem_path: config.enterprise.oidc.public_key_pem_path.clone(),
            public_key_pem: None,
            jwks_json_path: config.enterprise.oidc.jwks_json_path.clone(),
            jwks_json: None,
            issuer: config.enterprise.oidc.issuer.clone(),
            audience: config.enterprise.oidc.audience.clone(),
            role_claim: config.enterprise.oidc.role_claim.clone(),
        };
        let auth = OidcAuthenticator::new(&oidc_cfg, Some(broker))?;
        handle = handle.with_oidc(Arc::new(auth));
    }

    if config.enterprise.casbin.enabled {
        let casbin = CasbinGovernor::from_files(
            &config.enterprise.casbin.model_path,
            &config.enterprise.casbin.policy_path,
        )
        .await?;
        handle = handle.with_casbin(Arc::new(casbin));

        let rules: Vec<QuotaRule> = config
            .enterprise
            .casbin
            .quotas
            .iter()
            .map(|q| QuotaRule {
                role: q.role.clone(),
                classification: q.classification,
                scene: q.workflow_scene,
                window_seconds: q.window_seconds,
                max_tokens: q.max_tokens,
                max_cost_usd: q.max_cost_usd,
            })
            .collect();

        let ledger = match config.enterprise.casbin.quota_backend {
            QuotaBackendKind::Sqlite => SqliteQuotaLedger::open(sqlite_path, rules)?,
            QuotaBackendKind::Redis => {
                let redis_ref = config
                    .enterprise
                    .casbin
                    .redis_url_ref
                    .as_deref()
                    .or(config.memory.redis_url_ref.as_deref())
                    .ok_or_else(|| {
                        CliError::InvalidArgument(
                            "redis_url_ref is required when enterprise.casbin.quota_backend is redis"
                                .to_string(),
                        )
                    })?;
                let redis_url = broker.resolve(redis_ref)?;
                RedisQuotaLedger::connect(&redis_url, "gw:quota", rules).await?
            }
        };
        handle = handle.with_quota_ledger(Arc::new(ledger));
    }

    if config.enterprise.otel.enabled {
        let tracer = OtelTracer::with_client(
            OtelTracerConfig {
                service_name: config.enterprise.otel.service_name.clone(),
                otlp_http_endpoint: Some(config.enterprise.otel.otlp_http_endpoint.clone()),
                ring_capacity: config.enterprise.otel.recent_ring_capacity,
                channel_capacity: config.enterprise.otel.channel_capacity,
                max_batch_size: 64,
            },
            (**redactor).clone(),
            http_client.clone(),
        );
        handle = handle.with_otel_tracer(Arc::new(tracer));
    }

    Ok(handle)
}
