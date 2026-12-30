use std::sync::Arc;

use gw_core::{
    ActiveTier, ProjectClassification, RouteTrustLevel, TelemetryEvent, TelemetrySink,
    TelemetrySnapshot, TrackCircuitState, TrackHealth, TrackHealthRegistry, WorkflowScene,
};
use gw_vault::SecretRedactor;
use tempfile::TempDir;

use super::{
    format_json_report, format_terminal_report, format_terminal_report_with_lang,
    load_report_snapshot, redact_report, resolve_cli_lang, run_report, CliLang,
};
use crate::cli::ReportArgs;
use crate::error::CliError;

#[tokio::test]
async fn report_loads_seeded_sqlite_snapshot_and_formats_json_and_terminal() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let registry = Arc::new(TrackHealthRegistry::new(["nvidia_nim".to_string()]));
    let sink = TelemetrySink::open(&db_path, registry).expect("open sink");
    sink.record_non_blocking(TelemetryEvent {
        created_at_ms: 1_700_000_000_000,
        workflow_run_id: Some("wf_1".to_string()),
        workflow_scene: WorkflowScene::Ask,
        project_classification: ProjectClassification::InternalL2,
        track_id: "nvidia_nim".to_string(),
        route_trust_level: RouteTrustLevel::Verified3rd,
        active_tier: ActiveTier::FlagshipMinimal,
        model: "deepseek-ai/deepseek-v3.2".to_string(),
        status_code: 200,
        prompt_tokens: 500,
        completion_tokens: 150,
        cached_tokens: 100,
        reasoning_tokens: 20,
        usage_estimated: false,
        estimated_cost_usd: 0.0005,
        estimated_savings_usd: 0.0002,
        redactions_count: 1,
        latency_ms: 42,
        error_code: None,
    });
    sink.flush().await.expect("flush");
    drop(sink);

    let snap = load_report_snapshot(&db_path).expect("load snapshot");
    assert_eq!(snap.total_requests, 1);
    assert_eq!(snap.tracks.len(), 1);
    assert_eq!(snap.tracks[0].track_id, "nvidia_nim");
    assert_eq!(snap.tracks[0].total_requests, 1);

    let json_str = format_json_report(&snap).expect("json report");
    let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("parse json");
    assert_eq!(parsed["total_requests"], 1);
    assert_eq!(parsed["estimated_savings_usd"], 0.0002);

    let terminal = format_terminal_report(&snap);
    assert!(terminal.contains("nvidia_nim"));
    assert!(terminal.contains("$0.000200"));
    assert!(terminal.contains("Secret Redactions    : 1"));
}

#[test]
fn report_handles_missing_sqlite_db_gracefully() {
    let tmp = TempDir::new().expect("tempdir");
    let missing = tmp.path().join("absent.db");
    let snap = load_report_snapshot(&missing).expect("missing db ok");
    assert_eq!(snap.total_requests, 0);
    assert_eq!(snap.tracks, Vec::<TrackHealth>::new());
}

#[test]
fn resolve_cli_lang_handles_precedence_aliases_and_fail_closed_errors() {
    assert_eq!(resolve_cli_lang(None, None).expect("default"), CliLang::En);
    assert_eq!(
        resolve_cli_lang(None, Some("")).expect("empty env"),
        CliLang::En
    );
    assert_eq!(
        resolve_cli_lang(None, Some("   ")).expect("whitespace env"),
        CliLang::En
    );

    for en_val in ["en", "EN", " en-US ", "en_us"] {
        assert_eq!(
            resolve_cli_lang(Some(en_val), None).expect(en_val),
            CliLang::En
        );
        assert_eq!(
            resolve_cli_lang(None, Some(en_val)).expect(en_val),
            CliLang::En
        );
    }
    for zh_val in ["zh", "ZH", " zh-CN ", "zh_cn"] {
        assert_eq!(
            resolve_cli_lang(Some(zh_val), None).expect(zh_val),
            CliLang::ZhCn
        );
        assert_eq!(
            resolve_cli_lang(None, Some(zh_val)).expect(zh_val),
            CliLang::ZhCn
        );
    }

    assert_eq!(
        resolve_cli_lang(Some("zh"), Some("en")).expect("flag wins"),
        CliLang::ZhCn
    );
    assert_eq!(
        resolve_cli_lang(Some("en"), Some("zh-CN")).expect("flag wins en"),
        CliLang::En
    );
    assert_eq!(
        resolve_cli_lang(Some("en"), Some("bogus")).expect("flag overrides invalid env"),
        CliLang::En
    );

    for bad_flag in ["", "   ", "fr", "zh-TW", "japanese"] {
        let err = resolve_cli_lang(Some(bad_flag), Some("zh-CN")).expect_err(bad_flag);
        assert!(matches!(err, CliError::InvalidArgument(_)));
    }
    for bad_env in ["fr", "zh-HK", "invalid"] {
        let err = resolve_cli_lang(None, Some(bad_env)).expect_err(bad_env);
        assert!(matches!(err, CliError::InvalidArgument(_)));
    }
}

#[test]
fn format_terminal_report_with_lang_formats_zh_cn_and_preserves_invariants() {
    let empty_snap = TelemetrySnapshot::default();
    let empty_zh = format_terminal_report_with_lang(&empty_snap, CliLang::ZhCn);
    assert!(empty_zh.contains("Agentic AI Gateway 遥测战报"));
    assert!(empty_zh.contains("算力轨道             : （无记录）"));

    let snap = TelemetrySnapshot {
        total_requests: 5,
        prompt_tokens: 1200,
        completion_tokens: 340,
        cached_tokens: 400,
        estimated_cost_usd: 0.001_234,
        estimated_savings_usd: 0.000_567,
        redactions_count: 2,
        dropped_telemetry_events: 1,
        tracks: vec![
            TrackHealth {
                track_id: "nvidia_nim".to_string(),
                state: TrackCircuitState::Healthy,
                configured: true,
                consecutive_failures: 0,
                cooldown_until: None,
                last_error_code: None,
                total_requests: 3,
                failed_requests: 0,
                demoted: false,
                priority_override: None,
            },
            TrackHealth {
                track_id: "openrouter_backup".to_string(),
                state: TrackCircuitState::Degraded,
                configured: true,
                consecutive_failures: 1,
                cooldown_until: None,
                last_error_code: Some(429),
                total_requests: 1,
                failed_requests: 1,
                demoted: false,
                priority_override: None,
            },
            TrackHealth {
                track_id: "relay_open".to_string(),
                state: TrackCircuitState::Open,
                configured: false,
                consecutive_failures: 3,
                cooldown_until: Some(1_800_000_000_000),
                last_error_code: Some(503),
                total_requests: 1,
                failed_requests: 1,
                demoted: false,
                priority_override: None,
            },
        ],
    };

    let zh = format_terminal_report_with_lang(&snap, CliLang::ZhCn);
    assert!(zh.contains("Agentic AI Gateway 遥测战报"));
    assert!(zh.contains("总请求数             : 5"));
    assert!(zh.contains("Token（输入/输出/缓存）: 1200 / 340 / 400"));
    assert!(zh.contains("估算成本（USD）      : $0.001234"));
    assert!(zh.contains("估算节省（USD）      : $0.000567"));
    assert!(zh.contains("密钥脱敏次数         : 2"));
    assert!(zh.contains("丢弃遥测事件         : 1"));
    assert!(zh.contains(
        "  - nvidia_nim | 状态=健康 | 已配置=是 | 请求=3 | 失败=0 | 连续失败=0 | 最近错误=-"
    ));
    assert!(zh.contains(
        "  - openrouter_backup | 状态=降级 | 已配置=是 | 请求=1 | 失败=1 | 连续失败=1 | 最近错误=429"
    ));
    assert!(zh.contains(
        "  - relay_open | 状态=熔断 | 已配置=否 | 请求=1 | 失败=1 | 连续失败=3 | 最近错误=503"
    ));

    let en = format_terminal_report_with_lang(&snap, CliLang::En);
    assert_eq!(en, format_terminal_report(&snap));
    assert!(en.contains("Agentic AI Gateway Telemetry Report"));
}

async fn seed_report_redaction_db(
    db_path: &std::path::Path,
    probe_track_id: &str,
    secret_track_id: &str,
) {
    let registry = Arc::new(TrackHealthRegistry::new([
        probe_track_id.to_string(),
        secret_track_id.to_string(),
    ]));
    let sink = TelemetrySink::open(db_path, registry).expect("open sink");
    for track_id in [probe_track_id, secret_track_id] {
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: 1_700_000_000_000,
            workflow_run_id: Some("wf_json_inv".to_string()),
            workflow_scene: WorkflowScene::Ask,
            project_classification: ProjectClassification::InternalL2,
            track_id: track_id.to_string(),
            route_trust_level: RouteTrustLevel::Verified3rd,
            active_tier: ActiveTier::FlagshipMinimal,
            model: "deepseek-ai/deepseek-v3.2".to_string(),
            status_code: 200,
            prompt_tokens: 100,
            completion_tokens: 50,
            cached_tokens: 25,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0001,
            estimated_savings_usd: 0.000_05,
            redactions_count: 1,
            latency_ms: 10,
            error_code: None,
        });
    }
    sink.flush().await.expect("flush");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn run_report_json_is_invariant_and_redacts_secrets_in_json_and_both_terminal_locales() {
    struct EnvGuard(&'static str);
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            std::env::remove_var(self.0);
        }
    }

    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("gateway.db");
    let dummy_secret = "dummy-cli-report-secret-value-99";
    let env_key = "GW_TEST_REPORT_JSON_REDACT_99";
    std::env::set_var(env_key, dummy_secret);
    let _env_guard = EnvGuard(env_key);

    let probe_track_id = "gw_test_report_json_redact_99";
    let secret_track_id = format!("track_{dummy_secret}");
    seed_report_redaction_db(&db_path, probe_track_id, &secret_track_id).await;

    let mut json_en = Vec::new();
    run_report(
        &ReportArgs {
            db: db_path.clone(),
            json: true,
            lang: Some("en".to_string()),
        },
        &mut json_en,
    )
    .expect("json en");

    let mut json_zh = Vec::new();
    run_report(
        &ReportArgs {
            db: db_path.clone(),
            json: true,
            lang: Some("zh".to_string()),
        },
        &mut json_zh,
    )
    .expect("json zh");
    assert_eq!(
        json_en, json_zh,
        "--json output must be byte-identical across locales"
    );

    let json_en_str = String::from_utf8(json_en).expect("utf8 json");
    assert!(
        !json_en_str.contains(dummy_secret),
        "gw report --json leaked secret: {json_en_str}"
    );
    assert!(json_en_str.contains("track_[GATEWAY_REDACTED_SECRET]"));
    let parsed_json: serde_json::Value =
        serde_json::from_str(&json_en_str).expect("redacted json must remain valid JSON");
    assert_eq!(parsed_json["total_requests"], 2);

    let mut text_en = Vec::new();
    run_report(
        &ReportArgs {
            db: db_path.clone(),
            json: false,
            lang: Some("en".to_string()),
        },
        &mut text_en,
    )
    .expect("text en");
    let text_en_str = String::from_utf8(text_en).expect("utf8 text en");
    assert!(!text_en_str.contains(dummy_secret));
    assert!(text_en_str.contains("track_[GATEWAY_REDACTED_SECRET]"));

    let mut text_zh = Vec::new();
    run_report(
        &ReportArgs {
            db: db_path.clone(),
            json: false,
            lang: Some("zh".to_string()),
        },
        &mut text_zh,
    )
    .expect("text zh");
    let text_zh_str = String::from_utf8(text_zh).expect("utf8 text zh");
    assert!(!text_zh_str.contains(dummy_secret));
    assert!(text_zh_str.contains("track_[GATEWAY_REDACTED_SECRET]"));
    assert!(text_zh_str.contains("Agentic AI Gateway 遥测战报"));

    let mut bad_out = Vec::new();
    let err = run_report(
        &ReportArgs {
            db: db_path.clone(),
            json: true,
            lang: Some("invalid-lang".to_string()),
        },
        &mut bad_out,
    )
    .expect_err("invalid lang must fail closed");
    assert!(matches!(err, CliError::InvalidArgument(_)));
    assert_eq!(bad_out, [] as [u8; 0]);

    let redactor = SecretRedactor::new();
    redactor
        .register_secret(dummy_secret)
        .expect("register dummy secret");
    let snap = load_report_snapshot(&db_path).expect("load snap");

    let scrubbed_en = redact_report(
        &format_terminal_report_with_lang(&snap, CliLang::En),
        &redactor,
    );
    assert!(!scrubbed_en.contains(dummy_secret));
    assert!(scrubbed_en.contains("track_[GATEWAY_REDACTED_SECRET]"));

    let scrubbed_zh = redact_report(
        &format_terminal_report_with_lang(&snap, CliLang::ZhCn),
        &redactor,
    );
    assert!(!scrubbed_zh.contains(dummy_secret));
    assert!(scrubbed_zh.contains("track_[GATEWAY_REDACTED_SECRET]"));
    assert!(scrubbed_zh.contains("Agentic AI Gateway 遥测战报"));
}
