//! Core IR, `Workflow Scene` policy contracts, `GatewayConfig`, `TrackHealthRegistry`,
//! `ModelPricingCatalog`, `TelemetrySink`, and reserved Tower middleware hooks.

mod config;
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
mod tests {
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
        assert_eq!(
            cfg.model_aliases
                .get("flagship-default")
                .map(|a| a.upstream_model.as_str()),
            Some("qwen/qwen4-35b-a3b")
        );
        assert_eq!(
            cfg.model_aliases.get("flash-default").and_then(|a| a.tier),
            Some(ActiveTier::FlashGuided)
        );
        assert_eq!(
            cfg.model_aliases
                .get("flash-default")
                .map(|a| a.upstream_model.as_str()),
            Some("thinkingmachines/inkling-2-mini")
        );
        assert_eq!(
            cfg.model_aliases.get("review-default").and_then(|a| a.tier),
            Some(ActiveTier::FlagshipMinimal)
        );
        assert_eq!(
            cfg.model_aliases
                .get("review-default")
                .map(|a| a.upstream_model.as_str()),
            Some("nvidia/nemotron-3.5-super-vl-120b-a12b")
        );
        assert_eq!(
            cfg.model_aliases
                .get("openrouter-flash")
                .and_then(|a| a.tier),
            Some(ActiveTier::FlashGuided)
        );
        assert_eq!(cfg.guards, GuardConfig::default());
        assert!(cfg.vault.allow_env_fallback);
        assert_eq!(
            cfg.vault.env_mappings.get("nvidia_nim").map(String::as_str),
            Some("NVIDIA_API_KEY")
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
        let bad_guards = format!("{example_yaml}\nguards:\n  thrashing_lru_capacity: 0\n");
        assert!(GatewayConfig::from_yaml_str(&bad_guards).is_err());

        let bad_fold_lines = example_yaml.replace("fold_max_lines: 200", "fold_max_lines: 0");
        assert!(GatewayConfig::from_yaml_str(&bad_fold_lines).is_err());

        let bad_fold_bytes = example_yaml.replace("fold_max_bytes: 16384", "fold_max_bytes: 0");
        assert!(GatewayConfig::from_yaml_str(&bad_fold_bytes).is_err());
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

        // Half-open probe permitted once cooldown elapses
        assert!(registry.is_available_at("nvidia_nim", 33_000));
        registry.record_success("nvidia_nim");
        let recovered = registry.get("nvidia_nim").expect("track");
        assert_eq!(recovered.state, TrackCircuitState::Healthy);
        assert_eq!(recovered.consecutive_failures, 0);

        // Unconfigured tracks stay unavailable without affecting healthy peers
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

        // Tier 1: explicit gateway.yaml override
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

        // Tier 2: exact provider key (case-insensitive check as well)
        let t2 = catalog.resolve(
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
            Some("nvidia_nim"),
            &aliases,
            &overrides,
        );
        assert_eq!(t2.resolution_tier, 2);
        assert_eq!(t2.supports_function_calling, Some(true));
        assert_eq!(t2.max_output_tokens, Some(131_072));
        assert!(t2.unpriced);

        let t2_flash = catalog.resolve(
            "thinkingmachines/inkling-2-mini",
            Some("nvidia_nim"),
            &aliases,
            &overrides,
        );
        assert_eq!(t2_flash.resolution_tier, 2);
        assert_eq!(t2_flash.supports_function_calling, Some(true));
        assert_eq!(t2_flash.supports_reasoning, Some(true));
        assert_eq!(t2_flash.context_window, Some(1_048_576));
        assert!(t2_flash.unpriced);

        let t2_or = catalog.resolve(
            "deepseek/deepseek-v4-flash",
            Some("openrouter"),
            &aliases,
            &overrides,
        );
        assert_eq!(t2_or.resolution_tier, 2);
        assert!(!t2_or.unpriced);
        assert_eq!(t2_or.context_window, Some(1_048_576));

        // Tier 3: canonical <org>/<model> slug fallback across providers
        let t3 = catalog.resolve(
            "deepseek/deepseek-v4-flash",
            Some("nvidia_nim"),
            &aliases,
            &overrides,
        );
        assert_eq!(t3.resolution_tier, 3);
        assert_eq!(
            t3.matched_key.as_deref(),
            Some("openrouter/deepseek/deepseek-v4-flash")
        );
        assert!(!t3.unpriced);
        assert_eq!(t3.input_cost_per_token, t2_or.input_cost_per_token);

        // Tier 4: unknown model never fabricates synthetic prices
        let t4 = catalog.resolve(
            "unknown-org/nonexistent-99b",
            Some("nvidia_nim"),
            &aliases,
            &overrides,
        );
        assert_eq!(t4.resolution_tier, 4);
        assert!(t4.unpriced);
        assert_eq!(t4.input_cost_per_token, None);
        assert_eq!(t4.output_cost_per_token, None);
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
        // flash: r_in = 9e-8, r_cache = 1.8e-8, r_out = 1.8e-7
        let expected_cost = 600.0 * 9e-8 + 400.0 * 1.8e-8 + 500.0 * 1.8e-7;
        let expected_cache_savings = 400.0 * (9e-8 - 1.8e-8);
        assert!((no_baseline.estimated_cost_usd - expected_cost).abs() < 1e-12);
        assert!((no_baseline.estimated_savings_usd - expected_cache_savings).abs() < 1e-12);
        assert!((no_baseline.baseline_delta_usd - 0.0).abs() < 1e-12);

        let with_baseline = calculate_cost_and_savings(&flash, &usage, Some(&pro));
        assert!(with_baseline.baseline_delta_usd > 0.0);
        assert!(with_baseline.estimated_savings_usd > no_baseline.estimated_savings_usd);

        let unpriced = catalog.resolve("unknown/model", None, &empty_aliases, &empty_overrides);
        let zero_cost = calculate_cost_and_savings(&unpriced, &usage, Some(&pro));
        assert!(zero_cost.unpriced);
        assert!((zero_cost.estimated_cost_usd - 0.0).abs() < 1e-12);
        assert!((zero_cost.estimated_savings_usd - 0.0).abs() < 1e-12);
    }

    #[tokio::test]
    async fn telemetry_sink_persists_sqlite_and_reads_snapshot() {
        let dir = TempDir::new().expect("tempdir");
        let db_path = dir.path().join("nested").join("gateway.db");

        // Missing DB returns safe zeroed snapshot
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
        assert_eq!(live_snap.prompt_tokens, 120);
        assert_eq!(live_snap.completion_tokens, 45);
        assert_eq!(live_snap.cached_tokens, 20);
        assert_eq!(live_snap.redactions_count, 3);
        assert_eq!(live_snap.tracks.len(), 1);

        let db_snap = TelemetrySink::read_snapshot_from_db(&db_path).expect("read from db");
        assert_eq!(db_snap.total_requests, 1);
        assert_eq!(db_snap.prompt_tokens, 120);
        assert_eq!(db_snap.completion_tokens, 45);
        assert_eq!(db_snap.cached_tokens, 20);
        assert_eq!(db_snap.redactions_count, 1);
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
}
