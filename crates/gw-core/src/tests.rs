use std::collections::BTreeMap;
use std::sync::Arc;

use tempfile::TempDir;

use super::*;

#[test]
fn workflow_scene_maps_to_expected_harness_policy() {
    assert_eq!(
        WorkflowScene::Ask.harness_policy(),
        HarnessPolicy::LockFileEdit
    );
    assert_eq!(
        WorkflowScene::Tutor.harness_policy(),
        HarnessPolicy::LockFileEdit
    );
    assert_eq!(
        WorkflowScene::Review.harness_policy(),
        HarnessPolicy::LockFileEdit
    );
    assert_eq!(
        WorkflowScene::Refactor.harness_policy(),
        HarnessPolicy::AllowScopedWrite
    );
    assert_eq!(
        WorkflowScene::Migration.harness_policy(),
        HarnessPolicy::AllowScopedWrite
    );
}

#[test]
fn invalid_workflow_scene_and_classification_fail_closed() {
    assert_eq!(
        WorkflowScene::parse_header("ask").expect("ask"),
        WorkflowScene::Ask
    );
    assert!(WorkflowScene::parse_header("ASK").is_err());
    assert!(WorkflowScene::parse_header("unknown_mode").is_err());

    assert_eq!(
        ProjectClassification::parse_header("public_L1").expect("L1"),
        ProjectClassification::PublicL1
    );
    assert_eq!(
        ProjectClassification::parse_header("internal_L2").expect("L2"),
        ProjectClassification::InternalL2
    );
    assert_eq!(
        ProjectClassification::parse_header("secret_L3").expect("L3"),
        ProjectClassification::SecretL3
    );
    assert!(ProjectClassification::parse_header("internal_l2").is_err());
    assert!(ProjectClassification::parse_header("top_secret").is_err());
}

#[test]
fn classification_ordering_and_sluice_enforcement() {
    assert!(ProjectClassification::PublicL1 < ProjectClassification::InternalL2);
    assert!(ProjectClassification::InternalL2 < ProjectClassification::SecretL3);

    assert!(RouteTrustLevel::UntrustedRelay.allows(ProjectClassification::PublicL1));
    assert!(!RouteTrustLevel::UntrustedRelay.allows(ProjectClassification::InternalL2));
    assert!(!RouteTrustLevel::UntrustedRelay.allows(ProjectClassification::SecretL3));

    assert!(RouteTrustLevel::Verified3rd.allows(ProjectClassification::PublicL1));
    assert!(RouteTrustLevel::Verified3rd.allows(ProjectClassification::InternalL2));
    assert!(!RouteTrustLevel::Verified3rd.allows(ProjectClassification::SecretL3));

    assert!(RouteTrustLevel::IntranetPrivate.allows(ProjectClassification::PublicL1));
    assert!(RouteTrustLevel::IntranetPrivate.allows(ProjectClassification::InternalL2));
    assert!(RouteTrustLevel::IntranetPrivate.allows(ProjectClassification::SecretL3));
}

#[test]
fn gateway_config_loads_example_yaml_and_rejects_invalid_configs() {
    let example_yaml = include_str!("../../../configs/gateway.example.yaml");
    let cfg = GatewayConfig::from_yaml_str(example_yaml).expect("parse gateway.example.yaml");
    assert_eq!(cfg.server.bind_addr, "127.0.0.1:8787");
    assert_eq!(cfg.tracks.len(), 2);
    assert_eq!(cfg.tracks[0].id, "nvidia_nim");
    assert_eq!(cfg.tracks[0].stream_options_mode, StreamOptionsMode::Auto);
    assert_eq!(cfg.tracks[1].id, "openrouter");
    assert_eq!(cfg.model_aliases.len(), 4);
    assert_eq!(
        cfg.model_aliases
            .get("flagship-default")
            .and_then(|a| a.tier),
        Some(ActiveTier::FlagshipMinimal)
    );
    assert_eq!(cfg.guards, GuardConfig::default());
    assert_eq!(cfg.memory.backend, MemoryBackendKind::Sqlite);
    assert_eq!(
        cfg.memory.embedding_provider,
        EmbeddingProviderKind::DeterministicHash
    );
    assert_eq!(cfg.memory.embedding_dim, 64);
    assert_eq!(cfg.memory.top_k, 3);
    assert_eq!(
        cfg.memory.mcp_max_classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(
        cfg.memory.mcp_min_write_classification,
        ProjectClassification::InternalL2
    );
    assert_eq!(cfg.memory.mcp_trust_level, RouteTrustLevel::Verified3rd);
    assert_eq!(cfg.memory.sleep_queue_capacity, 512);
    assert!(cfg.bots.enabled);
    assert_eq!(cfg.bots.event_bus_capacity, 2048);
    assert_eq!(cfg.bots.idle_quiet_window_ms, 2000);
    assert_eq!(
        cfg.bots.canary_prompt,
        "Reply with exact token: GATEWAY_CANARY_OK"
    );
    assert!(!cfg.enterprise.enabled);
    assert!(!cfg.enterprise.oidc.enabled);
    assert!(!cfg.enterprise.casbin.enabled);
    assert_eq!(cfg.enterprise.casbin.default_role, "developer");
    assert_eq!(
        cfg.enterprise.casbin.quota_backend,
        QuotaBackendKind::Sqlite
    );

    // Invalid vault:// URI
    let bad_uri = example_yaml.replace("vault://nvidia_nim", "vault://../bad");
    assert!(GatewayConfig::from_yaml_str(&bad_uri).is_err());

    // Unknown track in alias
    let bad_alias = example_yaml.replace("track: \"openrouter\"", "track: \"missing_track\"");
    assert!(GatewayConfig::from_yaml_str(&bad_alias).is_err());

    // Negative override rate
    let bad_rate = example_yaml.replace(
        "models: {}",
        "models:\n  bad/model:\n    input_cost_per_token: -0.01",
    );
    assert!(GatewayConfig::from_yaml_str(&bad_rate).is_err());

    // Zero guard limits rejected
    let bad_fold_lines = example_yaml.replace("fold_max_lines: 200", "fold_max_lines: 0");
    assert!(GatewayConfig::from_yaml_str(&bad_fold_lines).is_err());
}

#[test]
fn gateway_config_m3_sections_backward_compat_and_memory_bots_validation() {
    let m2_minimal = "server:\n  bind_addr: \"127.0.0.1:8787\"\n";
    let parsed_minimal =
        GatewayConfig::from_yaml_str(m2_minimal).expect("m2 minimal backward compat");
    assert_eq!(parsed_minimal.memory, MemoryConfig::default());
    assert_eq!(parsed_minimal.bots, BotsConfig::default());
    assert_eq!(parsed_minimal.enterprise, EnterpriseConfig::default());

    for bad_ref_yaml in [
        "memory:\n  postgres_dsn_ref: \"postgres://user:pass@localhost/db\"",
        "memory:\n  redis_url_ref: \"redis://127.0.0.1:6379\"",
        "memory:\n  embedding_api_key_ref: \"plaintext-api-key\"",
        "enterprise:\n  oidc:\n    hmac_secret_ref: \"my-raw-hmac-secret\"",
    ] {
        assert!(
            GatewayConfig::from_yaml_str(bad_ref_yaml).is_err(),
            "plaintext ref must fail closed: {bad_ref_yaml}"
        );
    }

    assert!(GatewayConfig::from_yaml_str("memory:\n  backend: \"postgres_redis\"").is_err());
    assert!(GatewayConfig::from_yaml_str(
        "memory:\n  backend: \"postgres_redis\"\n  postgres_dsn_ref: \"vault://pg_dsn\""
    )
    .is_ok());

    assert!(
        GatewayConfig::from_yaml_str("memory:\n  embedding_provider: \"http_openai\"").is_err()
    );
    assert!(GatewayConfig::from_yaml_str(
        "memory:\n  embedding_provider: \"http_openai\"\n  embedding_url: \"ftp://bad\""
    )
    .is_err());
    assert!(GatewayConfig::from_yaml_str(
        "memory:\n  embedding_provider: \"http_openai\"\n  embedding_url: \"http://127.0.0.1:8080/v1/embeddings\""
    )
    .is_ok());

    for bad_cap_yaml in [
        "memory:\n  embedding_dim: 0",
        "memory:\n  top_k: 0",
        "memory:\n  sleep_queue_capacity: 0",
        "bots:\n  event_bus_capacity: 0",
        "bots:\n  canary_prompt: \"   \"",
        "enterprise:\n  casbin:\n    default_role: \"  \"",
        "enterprise:\n  otel:\n    channel_capacity: 0",
        "enterprise:\n  otel:\n    recent_ring_capacity: 0",
    ] {
        assert!(
            GatewayConfig::from_yaml_str(bad_cap_yaml).is_err(),
            "invalid M3 bound must fail closed: {bad_cap_yaml}"
        );
    }
}

#[test]
fn gateway_config_m3_enterprise_oidc_casbin_and_quota_fail_closed_validation() {
    let oidc_missing_key = "enterprise:\n  enabled: true\n  oidc:\n    enabled: true\n";
    assert!(GatewayConfig::from_yaml_str(oidc_missing_key).is_err());

    let oidc_empty_claim = r#"
enterprise:
  enabled: true
  oidc:
    enabled: true
    hmac_secret_ref: "vault://oidc_hmac"
    role_claim: "  "
"#;
    assert!(GatewayConfig::from_yaml_str(oidc_empty_claim).is_err());

    let oidc_valid_hmac = r#"
enterprise:
  enabled: true
  oidc:
    enabled: true
    hmac_secret_ref: "vault://oidc_hmac"
"#;
    assert!(GatewayConfig::from_yaml_str(oidc_valid_hmac).is_ok());

    let redis_quota_no_url = r#"
enterprise:
  enabled: true
  casbin:
    enabled: true
    quota_backend: "redis"
"#;
    assert!(GatewayConfig::from_yaml_str(redis_quota_no_url).is_err());

    let redis_quota_with_memory_url = r#"
memory:
  redis_url_ref: "vault://redis_url"
enterprise:
  enabled: true
  casbin:
    enabled: true
    quota_backend: "redis"
    quotas:
      - role: "developer"
        classification: "internal_L2"
        workflow_scene: "refactor"
        window_seconds: 3600
        max_tokens: 100000
        max_cost_usd: 5.0
"#;
    assert!(GatewayConfig::from_yaml_str(redis_quota_with_memory_url).is_ok());

    for bad_quota in [
        "enterprise:\n  casbin:\n    quotas:\n      - role: \"dev\"\n        classification: \"public_L1\"\n        window_seconds: 60",
        "enterprise:\n  casbin:\n    quotas:\n      - role: \"dev\"\n        classification: \"public_L1\"\n        window_seconds: 0\n        max_tokens: 100",
        "enterprise:\n  casbin:\n    quotas:\n      - role: \" \"\n        classification: \"public_L1\"\n        window_seconds: 60\n        max_tokens: 100",
        "enterprise:\n  casbin:\n    quotas:\n      - role: \"dev\"\n        classification: \"public_L1\"\n        window_seconds: 60\n        max_cost_usd: -1.0",
    ] {
        assert!(
            GatewayConfig::from_yaml_str(bad_quota).is_err(),
            "bad quota rule must fail closed: {bad_quota}"
        );
    }
}

#[test]
fn track_health_registry_circuit_breaker_and_cooldown_transitions() {
    let registry = TrackHealthRegistry::with_thresholds(
        ["nvidia_nim".to_string(), "openrouter".to_string()],
        3,
        30_000,
    );
    assert!(registry.is_available_at("nvidia_nim", 1_000));

    registry.record_failure_at("nvidia_nim", Some(429), 1_000);
    assert_eq!(
        registry.get("nvidia_nim").expect("track").state,
        TrackCircuitState::Degraded
    );
    assert!(registry.is_available_at("nvidia_nim", 1_000));

    registry.record_failure_at("nvidia_nim", Some(502), 2_000);
    registry.record_failure_at("nvidia_nim", Some(503), 3_000);
    let open = registry.get("nvidia_nim").expect("track");
    assert_eq!(open.state, TrackCircuitState::Open);
    assert_eq!(open.consecutive_failures, 3);
    assert_eq!(open.last_error_code, Some(503));
    assert!(!registry.is_available_at("nvidia_nim", 10_000));

    assert!(registry.is_available_at("nvidia_nim", 33_000));
    registry.record_success("nvidia_nim");
    let recovered = registry.get("nvidia_nim").expect("track");
    assert_eq!(recovered.state, TrackCircuitState::Healthy);
    assert_eq!(recovered.consecutive_failures, 0);

    registry.set_configured("openrouter", false);
    assert!(!registry.is_available_at("openrouter", 33_000));
    assert!(registry.is_available_at("nvidia_nim", 33_000));
}

#[test]
fn pricing_catalog_4_tier_lookup_and_embedded_count() {
    let catalog = ModelPricingCatalog::from_embedded().expect("embedded catalog");
    assert_eq!(catalog.len(), 87);

    let mut aliases = BTreeMap::new();
    aliases.insert(
        "flagship-override".to_string(),
        ModelAliasConfig {
            track: "nvidia_nim".to_string(),
            upstream_model: "deepseek/deepseek-v4-flash".to_string(),
            tier: Some(ActiveTier::FlagshipMinimal),
            model_family: None,
            context_window: Some(200_000),
            max_input_tokens: None,
            max_output_tokens: Some(16_384),
            input_cost_per_token: Some(0.000_001),
            output_cost_per_token: Some(0.000_002),
            cache_read_input_token_cost: Some(0.000_000_2),
            output_cost_per_reasoning_token: None,
        },
    );
    let overrides = BTreeMap::new();

    let t1 = catalog.resolve(
        "flagship-override",
        Some("nvidia_nim"),
        &aliases,
        &overrides,
    );
    assert_eq!(t1.resolution_tier, 1);
    assert!(!t1.unpriced);
    assert_eq!(t1.context_window, Some(200_000));
    assert_eq!(t1.input_cost_per_token, Some(0.000_001));

    let t2_or = catalog.resolve(
        "deepseek/deepseek-v4-flash",
        Some("openrouter"),
        &aliases,
        &overrides,
    );
    assert_eq!(t2_or.resolution_tier, 2);
    assert!(!t2_or.unpriced);

    let t3 = catalog.resolve(
        "deepseek/deepseek-v4-flash",
        Some("nvidia_nim"),
        &aliases,
        &overrides,
    );
    assert_eq!(t3.resolution_tier, 3);
    assert_eq!(t3.input_cost_per_token, t2_or.input_cost_per_token);

    let t4 = catalog.resolve(
        "unknown-org/nonexistent-99b",
        Some("nvidia_nim"),
        &aliases,
        &overrides,
    );
    assert_eq!(t4.resolution_tier, 4);
    assert!(t4.unpriced);
}

#[test]
fn deterministic_cost_and_savings_calculation() {
    let catalog = ModelPricingCatalog::from_embedded().expect("embedded");
    let empty_aliases = BTreeMap::new();
    let empty_overrides = BTreeMap::new();

    let flash = catalog.resolve(
        "deepseek/deepseek-v4-flash",
        Some("openrouter"),
        &empty_aliases,
        &empty_overrides,
    );
    let pro = catalog.resolve(
        "deepseek/deepseek-v4-pro",
        Some("openrouter"),
        &empty_aliases,
        &empty_overrides,
    );

    let usage = UsageIr {
        prompt_tokens: 1_000,
        completion_tokens: 500,
        cached_tokens: 400,
        reasoning_tokens: 100,
        estimated: false,
    };

    let no_baseline = calculate_cost_and_savings(&flash, &usage, None);
    assert!(!no_baseline.unpriced);
    let expected_cost = 600.0 * 9e-8 + 400.0 * 1.8e-8 + 500.0 * 1.8e-7;
    let expected_cache_savings = 400.0 * (9e-8 - 1.8e-8);
    assert!((no_baseline.estimated_cost_usd - expected_cost).abs() < 1e-12);
    assert!((no_baseline.estimated_savings_usd - expected_cache_savings).abs() < 1e-12);

    let with_baseline = calculate_cost_and_savings(&flash, &usage, Some(&pro));
    assert!(with_baseline.baseline_delta_usd > 0.0);
}

#[tokio::test]
async fn telemetry_sink_persists_sqlite_and_reads_snapshot() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("nested").join("gateway.db");

    let empty = TelemetrySink::read_snapshot_from_db(&db_path).expect("missing db safe");
    assert_eq!(empty.total_requests, 0);

    let registry = Arc::new(TrackHealthRegistry::new(["nvidia_nim".to_string()]));
    let sink = TelemetrySink::open(&db_path, Arc::clone(&registry)).expect("open sink");

    sink.record_non_blocking(TelemetryEvent {
        created_at_ms: 1_700_000_000_000,
        workflow_run_id: Some("wf_test_001".to_string()),
        workflow_scene: WorkflowScene::Refactor,
        project_classification: ProjectClassification::InternalL2,
        track_id: "nvidia_nim".to_string(),
        route_trust_level: RouteTrustLevel::Verified3rd,
        active_tier: ActiveTier::FlagshipMinimal,
        model: "deepseek-ai/deepseek-v3.2".to_string(),
        status_code: 200,
        prompt_tokens: 120,
        completion_tokens: 45,
        cached_tokens: 20,
        reasoning_tokens: 10,
        usage_estimated: false,
        estimated_cost_usd: 0.000_15,
        estimated_savings_usd: 0.000_02,
        redactions_count: 1,
        latency_ms: 340,
        error_code: None,
    });
    sink.increment_redactions(2);
    sink.flush().await.expect("flush sqlite");

    let live_snap = sink.snapshot();
    assert_eq!(live_snap.total_requests, 1);
    assert_eq!(live_snap.redactions_count, 3);
}

#[test]
fn storage_retention_rejects_zero_limits() {
    for key in ["retention_days", "max_rows"] {
        assert!(serde_yaml::from_str::<StorageConfig>(&format!("{key}: 0")).is_err());
    }
}

#[tokio::test]
async fn telemetry_retention_respects_age_row_limits_and_timestamp_ties() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("retention.db");
    let sink = TelemetrySink::open(&path, Arc::new(TrackHealthRegistry::default())).expect("sink");
    let db = rusqlite::Connection::open(&path).expect("reader");
    db.execute_batch(
        "INSERT INTO telemetry_events
        (created_at_ms,workflow_scene,project_classification,track_id,route_trust_level,active_tier,model,status_code)
        SELECT unixepoch()*1000 - age, 'ask', 'internal_l2', label, 'verified_3rd', 'flagship_minimal', 'demo', 200
        FROM (SELECT 'expired' label, 172800000 age UNION ALL SELECT 'first', 0
              UNION ALL SELECT 'older', 10000 UNION ALL SELECT 'second', 0);"
    ).expect("seed");
    let mut storage = StorageConfig::default();
    assert_eq!(sink.prune_old_events(&storage).await.expect("no limits"), 0);
    storage.retention_days = std::num::NonZeroU32::new(1);
    assert_eq!(sink.prune_old_events(&storage).await.expect("age"), 1);
    storage.max_rows = std::num::NonZeroU32::new(1);
    assert_eq!(sink.prune_old_events(&storage).await.expect("count"), 2);
    assert_eq!(sink.prune_old_events(&storage).await.expect("repeat"), 0);
    let track: String = db
        .query_row("SELECT track_id FROM telemetry_events", [], |row| {
            row.get(0)
        })
        .expect("track");
    assert_eq!(track, "second");
}

#[test]
fn noop_middleware_hook_preserves_ir() {
    let hook = NoopMiddlewareHook;
    assert_eq!(InboundRequestHook::name(&hook), "noop");
    let ctx = MiddlewareContext {
        workflow_run_id: Some("wf_1".to_string()),
        workflow_scene: WorkflowScene::Ask,
        project_classification: ProjectClassification::InternalL2,
        active_tier: ActiveTier::FlagshipMinimal,
        track_id: Some("nvidia_nim".to_string()),
    };
    let mut req = ChatRequestIr {
        model: "flagship-default".to_string(),
        messages: vec![ChatMessageIr {
            role: "user".to_string(),
            content: serde_json::Value::String("hello".to_string()),
            name: None,
            tool_calls: None,
            tool_call_id: None,
            reasoning_content: None,
        }],
        tools: None,
        tool_choice: None,
        stream: true,
        temperature: None,
        top_p: None,
        max_tokens: None,
        max_completion_tokens: None,
        logprobs: None,
        top_logprobs: None,
        stream_options: None,
        workflow_scene: Some(WorkflowScene::Ask),
        project_classification: Some(ProjectClassification::InternalL2),
        workflow_run_id: Some("wf_1".to_string()),
        extra: BTreeMap::new(),
    };
    hook.on_inbound(&ctx, &mut req).expect("inbound noop");
    let mut chunk = StreamChunkIr::TextDelta {
        choice_index: 0,
        content: "world".to_string(),
    };
    hook.on_chunk(&ctx, &mut chunk).expect("outbound noop");
}
