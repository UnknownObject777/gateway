use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use gw_bots::{
    AnchoredMemoryItem, ApprovedPseudonymRule, BotError, BotEventBus, CanaryProbeTarget,
    CompletedWorktreeScope, DiclPromotionPayload, DiclPromotionSink, ForegroundActivityTracker,
    MemoryMaintenanceTarget, ProposalStore, PseudonymRuleSink, ReqwestCanaryTransport,
    ScavengerBotRuntime, ScavengerPolicy,
};
use gw_core::{
    EmbeddingProviderKind, GatewayConfig, MemoryBackendKind, ProjectClassification,
    QuotaBackendKind, RouteTrustLevel, TrackHealthRegistry,
};
use gw_enterprise::{
    CasbinGovernor, OidcAuthenticator, OidcConfig, OtelTracer, OtelTracerConfig, QuotaRule,
    RedisQuotaLedger, ReversiblePseudonymizer, SqliteQuotaLedger,
};
use gw_memory::{
    DeterministicHashEmbedder, EmbeddingProvider, HttpOpenAiEmbedder, MemoryBackend, MemoryError,
    MemoryKind, PostgresRedisMemoryStore, RecordMemoryInput, SqliteMemoryStore,
};
use gw_proxy::EnterpriseProxyHandle;
use gw_vault::{CredentialBroker, SecretRedactor};

use crate::error::CliError;

type BoxStaticMemoryResult<T> = Pin<Box<dyn Future<Output = Result<T, MemoryError>> + Send>>;

fn run_memory_sync<T, F>(backend: Arc<dyn MemoryBackend>, op: F) -> Result<T, BotError>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn MemoryBackend>) -> BoxStaticMemoryResult<T> + Send + 'static,
{
    let outer_multi_handle = tokio::runtime::Handle::try_current()
        .ok()
        .filter(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);

    std::thread::spawn(move || {
        if let Some(handle) = outer_multi_handle {
            handle
                .block_on(op(backend))
                .map_err(|err| BotError::SinkFailed(err.to_string()))
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| {
                    BotError::SinkFailed(format!("tokio helper runtime failed: {err}"))
                })?;
            rt.block_on(op(backend))
                .map_err(|err| BotError::SinkFailed(err.to_string()))
        }
    })
    .join()
    .map_err(|_| BotError::SinkFailed("memory sync worker thread panicked".to_string()))?
}

/// Bridges synchronous `gw-bots` traits (`DiclPromotionSink` & `MemoryMaintenanceTarget`)
/// onto the async `gw-memory` `MemoryBackend`.
pub(crate) struct MemoryBackendBotAdapter(pub(crate) Arc<dyn MemoryBackend>);

impl DiclPromotionSink for MemoryBackendBotAdapter {
    fn promote_dicl(
        &self,
        proposal_id: &str,
        payload: &DiclPromotionPayload,
        approved_at_ms: i64,
    ) -> Result<(), BotError> {
        let input = RecordMemoryInput {
            id: Some(format!("mem_dicl_{proposal_id}")),
            project_id: payload.project_id.clone(),
            classification: payload.classification,
            kind: MemoryKind::DiclExemplar,
            scene: payload.scene,
            title: payload.title.clone(),
            trigger_condition: payload.trigger_condition.clone(),
            error_pattern: payload.error_pattern.clone(),
            recommended_fix: payload.recommended_fix.clone(),
            negative_snippet: Some(payload.negative_snippet.clone()),
            positive_snippet: Some(payload.positive_snippet.clone()),
            anchor_paths: payload.anchor_paths.clone(),
            now_ms: approved_at_ms,
        };
        run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.record_memory(input).await.map(|_| ()) })
        })
    }
}

impl MemoryMaintenanceTarget for MemoryBackendBotAdapter {
    fn list_active_memory_anchors(&self) -> Result<Vec<AnchoredMemoryItem>, BotError> {
        let candidates = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.list_anchor_candidates().await })
        })?;
        Ok(candidates
            .into_iter()
            .map(|c| AnchoredMemoryItem {
                memory_id: c.id,
                title: String::new(),
                classification: ProjectClassification::InternalL2,
                anchor_paths: c.anchor_paths,
            })
            .collect())
    }

    fn mark_memories_stale(&self, memory_ids: &[String], now_ms: i64) -> Result<usize, BotError> {
        let ids = memory_ids.to_vec();
        let marked = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.mark_stale_memories(&ids, now_ms).await })
        })?;
        Ok(usize::try_from(marked).unwrap_or(usize::MAX))
    }

    fn prune_blackboard(
        &self,
        now_ms: i64,
        completed_scopes: &[CompletedWorktreeScope],
    ) -> Result<usize, BotError> {
        let branches: Vec<String> = completed_scopes
            .iter()
            .filter_map(|scope| scope.branch_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let pruned = run_memory_sync(Arc::clone(&self.0), move |backend| {
            Box::pin(async move { backend.prune_blackboard(now_ms, &branches).await })
        })?;
        Ok(usize::try_from(pruned).unwrap_or(usize::MAX))
    }
}

/// Hot-reloads approved `pseudonym_rule` proposals into `ReversiblePseudonymizer`.
pub(crate) struct PseudonymizerRuleSink(pub(crate) Arc<ReversiblePseudonymizer>);

impl PseudonymRuleSink for PseudonymizerRuleSink {
    fn on_pseudonym_rule_approved(&self, rule: &ApprovedPseudonymRule) -> Result<(), BotError> {
        self.0
            .register_rule(rule.rule_kind, &rule.pattern)
            .map_err(|err| BotError::SinkFailed(err.to_string()))
    }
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_scavenger_runtime(
    config: &GatewayConfig,
    event_bus: Arc<BotEventBus>,
    activity_tracker: ForegroundActivityTracker,
    proposal_store: ProposalStore,
    redactor: Arc<SecretRedactor>,
    health_registry: Arc<TrackHealthRegistry>,
    broker: &CredentialBroker,
    memory: Arc<dyn MemoryBackend>,
) -> Arc<ScavengerBotRuntime> {
    let policy = ScavengerPolicy::new(config.bots.idle_quiet_window_ms);
    let transport =
        Arc::new(ReqwestCanaryTransport::default().with_redactor(Arc::clone(&redactor)));
    let targets = build_canary_targets(config, broker);
    let maintenance = Arc::new(MemoryBackendBotAdapter(memory));

    Arc::new(
        ScavengerBotRuntime::new(
            event_bus,
            activity_tracker,
            policy,
            proposal_store,
            redactor,
        )
        .with_health_registry(health_registry)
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
                max_tokens: q.max_tokens.unwrap_or(u64::MAX),
                max_cost_usd: q.max_cost_usd.unwrap_or(f64::MAX),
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
