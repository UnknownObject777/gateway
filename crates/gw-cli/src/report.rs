use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use gw_core::{
    CoreError, TelemetrySink, TelemetrySnapshot, TrackCircuitState, TrackHealth,
    TELEMETRY_SCHEMA_SQL,
};
use gw_vault::{CredentialBroker, SecretRedactor, VaultUri};
use rusqlite::Connection;

use crate::cli::ReportArgs;
use crate::error::CliError;
use crate::serve::{broker_options_from_config, load_gateway_config};

/// Supported human-readable terminal report languages for `gw-cli`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CliLang {
    #[default]
    En,
    ZhCn,
}

/// Resolves terminal report language from CLI `--lang` flag and `GW_LANG` environment variable.
///
/// Precedence: `--lang` overrides `GW_LANG`. When both are unset (or `GW_LANG` is empty/whitespace),
/// defaults to `CliLang::En`. Fails closed (`CliError::InvalidArgument`) on explicit empty/invalid
/// `--lang` or non-empty invalid `GW_LANG`.
pub(crate) fn resolve_cli_lang(
    flag: Option<&str>,
    env_val: Option<&str>,
) -> Result<CliLang, CliError> {
    if let Some(raw_flag) = flag {
        return parse_cli_lang_token(raw_flag, "--lang");
    }

    if let Some(raw_env) = env_val {
        if raw_env.trim().is_empty() {
            return Ok(CliLang::En);
        }
        return parse_cli_lang_token(raw_env, "GW_LANG");
    }

    Ok(CliLang::En)
}

fn parse_cli_lang_token(raw: &str, source: &str) -> Result<CliLang, CliError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "en" | "en-us" | "en_us" => Ok(CliLang::En),
        "zh" | "zh-cn" | "zh_cn" => Ok(CliLang::ZhCn),
        _ => Err(CliError::InvalidArgument(format!(
            "unsupported {source} value '{raw}'; expected one of: en, en-US, zh, zh-CN"
        ))),
    }
}

/// Runs `gw report` writing either JSON or human-readable terminal report to `out`.
pub(crate) fn run_report<W: Write>(args: &ReportArgs, out: &mut W) -> Result<(), CliError> {
    let env_lang = std::env::var("GW_LANG").ok();
    let lang = resolve_cli_lang(args.lang.as_deref(), env_lang.as_deref())?;
    let snapshot = load_report_snapshot(&args.db)?;
    let rendered = if args.json {
        format_json_report(&snapshot)?
    } else {
        let redactor = build_report_redactor(&snapshot);
        redact_report(
            &format_terminal_report_with_lang(&snapshot, lang),
            &redactor,
        )
    };
    writeln!(out, "{rendered}")?;
    out.flush()?;
    Ok(())
}

fn build_report_redactor(snapshot: &TelemetrySnapshot) -> std::sync::Arc<SecretRedactor> {
    let redactor = std::sync::Arc::new(SecretRedactor::new());
    let config = load_gateway_config(None).unwrap_or_default();
    let broker = CredentialBroker::with_keyring(
        std::sync::Arc::clone(&redactor),
        broker_options_from_config(&config),
    );

    for track in &config.tracks {
        let _ = broker.resolve_with_source(&track.api_key_ref);
    }
    for key_name in config.vault.env_mappings.keys() {
        if let Ok(uri) = VaultUri::parse(&format!("vault://{key_name}")) {
            let _ = broker.resolve_with_source(&uri.to_string());
        }
    }
    for track in &snapshot.tracks {
        if let Ok(uri) = VaultUri::parse(&format!("vault://{}", track.track_id)) {
            let _ = broker.resolve_with_source(&uri.to_string());
        }
    }

    redactor
}

/// Loads `TelemetrySnapshot` from `db_path`, enriching per-track request/failure aggregates from
/// SQLite `telemetry_events` when reading offline.
pub(crate) fn load_report_snapshot(db_path: &Path) -> Result<TelemetrySnapshot, CliError> {
    let mut snapshot = TelemetrySink::read_snapshot_from_db(db_path)?;
    if db_path.exists() && snapshot.tracks.is_empty() {
        snapshot.tracks = query_track_summaries(db_path)?;
    }
    Ok(snapshot)
}

fn query_track_summaries(db_path: &Path) -> Result<Vec<TrackHealth>, CliError> {
    let conn = Connection::open(db_path)
        .map_err(|err| CoreError::Telemetry(format!("failed to open sqlite db: {err}")))?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .map_err(|err| CoreError::Telemetry(format!("sqlite pragma setup failed: {err}")))?;
    conn.execute_batch(TELEMETRY_SCHEMA_SQL)
        .map_err(|err| CoreError::Telemetry(format!("sqlite schema setup failed: {err}")))?;

    let mut stmt = conn
        .prepare(
            "SELECT
                track_id,
                COUNT(*),
                COALESCE(SUM(CASE WHEN status_code >= 400 OR error_code IS NOT NULL THEN 1 ELSE 0 END), 0),
                MAX(CASE WHEN status_code >= 400 THEN status_code ELSE NULL END)
             FROM telemetry_events
             GROUP BY track_id
             ORDER BY track_id ASC",
        )
        .map_err(|err| CoreError::Telemetry(format!("sqlite track query prepare failed: {err}")))?;

    let rows = stmt
        .query_map([], |row| {
            let track_id: String = row.get(0)?;
            let total_i64: i64 = row.get(1)?;
            let failed_i64: i64 = row.get(2)?;
            let last_err_i64: Option<i64> = row.get(3)?;
            let total_requests = u64::try_from(total_i64.max(0)).unwrap_or(0);
            let failed_requests = u64::try_from(failed_i64.max(0)).unwrap_or(0);
            let last_error_code = last_err_i64.and_then(|v| u16::try_from(v).ok());
            let state = if failed_requests > 0 {
                TrackCircuitState::Degraded
            } else {
                TrackCircuitState::Healthy
            };
            Ok(TrackHealth {
                track_id,
                state,
                configured: true,
                consecutive_failures: u32::try_from(failed_requests).unwrap_or(u32::MAX),
                cooldown_until: None,
                last_error_code,
                total_requests,
                failed_requests,
            })
        })
        .map_err(|err| CoreError::Telemetry(format!("sqlite track query failed: {err}")))?;

    let mut tracks = Vec::new();
    for row in rows {
        tracks.push(
            row.map_err(|err| CoreError::Telemetry(format!("sqlite track row failed: {err}")))?,
        );
    }
    Ok(tracks)
}

/// Formats a `TelemetrySnapshot` as pretty JSON.
pub(crate) fn format_json_report(snapshot: &TelemetrySnapshot) -> Result<String, CliError> {
    Ok(serde_json::to_string_pretty(snapshot)?)
}

/// Formats a `TelemetrySnapshot` as a human-readable terminal cost-savings & track health report
/// in English (`CliLang::En`).
#[must_use]
pub(crate) fn format_terminal_report(snapshot: &TelemetrySnapshot) -> String {
    format_terminal_report_with_lang(snapshot, CliLang::En)
}

/// Formats a `TelemetrySnapshot` as a human-readable terminal cost-savings & track health report
/// in the requested [`CliLang`].
#[must_use]
pub(crate) fn format_terminal_report_with_lang(
    snapshot: &TelemetrySnapshot,
    lang: CliLang,
) -> String {
    match lang {
        CliLang::En => format_terminal_report_en(snapshot),
        CliLang::ZhCn => format_terminal_report_zh(snapshot),
    }
}

fn format_terminal_report_en(snapshot: &TelemetrySnapshot) -> String {
    let mut buf = String::new();
    let _ = writeln!(buf, "=== Agentic AI Gateway Telemetry Report ===");
    let _ = writeln!(buf, "Total Requests       : {}", snapshot.total_requests);
    let _ = writeln!(
        buf,
        "Tokens (in/out/cache): {} / {} / {}",
        snapshot.prompt_tokens, snapshot.completion_tokens, snapshot.cached_tokens
    );
    let _ = writeln!(
        buf,
        "Estimated Cost (USD) : ${:.6}",
        snapshot.estimated_cost_usd
    );
    let _ = writeln!(
        buf,
        "Estimated Savings    : ${:.6}",
        snapshot.estimated_savings_usd
    );
    let _ = writeln!(buf, "Secret Redactions    : {}", snapshot.redactions_count);
    let _ = writeln!(
        buf,
        "Dropped Telemetry    : {}",
        snapshot.dropped_telemetry_events
    );
    if snapshot.tracks.is_empty() {
        let _ = writeln!(buf, "Compute Tracks       : (none recorded)");
    } else {
        let _ = writeln!(buf, "Compute Tracks:");
        for track in &snapshot.tracks {
            let state = match track.state {
                TrackCircuitState::Healthy => "healthy",
                TrackCircuitState::Degraded => "degraded",
                TrackCircuitState::Open => "open",
            };
            let last_err = track
                .last_error_code
                .map_or_else(|| "-".to_string(), |code| code.to_string());
            let _ = writeln!(
                buf,
                "  - {} | state={} | configured={} | reqs={} | failed={} | streak={} | last_err={}",
                track.track_id,
                state,
                track.configured,
                track.total_requests,
                track.failed_requests,
                track.consecutive_failures,
                last_err
            );
        }
    }
    buf.trim_end().to_string()
}

fn format_terminal_report_zh(snapshot: &TelemetrySnapshot) -> String {
    let mut buf = String::new();
    let _ = writeln!(buf, "=== Agentic AI Gateway 遥测战报 ===");
    let _ = writeln!(buf, "总请求数             : {}", snapshot.total_requests);
    let _ = writeln!(
        buf,
        "Token（输入/输出/缓存）: {} / {} / {}",
        snapshot.prompt_tokens, snapshot.completion_tokens, snapshot.cached_tokens
    );
    let _ = writeln!(
        buf,
        "估算成本（USD）      : ${:.6}",
        snapshot.estimated_cost_usd
    );
    let _ = writeln!(
        buf,
        "估算节省（USD）      : ${:.6}",
        snapshot.estimated_savings_usd
    );
    let _ = writeln!(buf, "密钥脱敏次数         : {}", snapshot.redactions_count);
    let _ = writeln!(
        buf,
        "丢弃遥测事件         : {}",
        snapshot.dropped_telemetry_events
    );
    if snapshot.tracks.is_empty() {
        let _ = writeln!(buf, "算力轨道             : （无记录）");
    } else {
        let _ = writeln!(buf, "算力轨道:");
        for track in &snapshot.tracks {
            let state = match track.state {
                TrackCircuitState::Healthy => "健康",
                TrackCircuitState::Degraded => "降级",
                TrackCircuitState::Open => "熔断",
            };
            let configured = if track.configured { "是" } else { "否" };
            let last_err = track
                .last_error_code
                .map_or_else(|| "-".to_string(), |code| code.to_string());
            let _ = writeln!(
                buf,
                "  - {} | 状态={} | 已配置={} | 请求={} | 失败={} | 连续失败={} | 最近错误={}",
                track.track_id,
                state,
                configured,
                track.total_requests,
                track.failed_requests,
                track.consecutive_failures,
                last_err
            );
        }
    }
    buf.trim_end().to_string()
}

/// Scrubs any registered secrets from a rendered report string as defense-in-depth.
#[must_use]
pub(crate) fn redact_report(text: &str, redactor: &SecretRedactor) -> String {
    redactor.redact(text)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gw_core::{
        ActiveTier, ProjectClassification, RouteTrustLevel, TelemetryEvent, TrackHealthRegistry,
        WorkflowScene,
    };
    use tempfile::TempDir;

    use super::*;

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
        // Defaults to En when both flag and env are unset or env is blank
        assert_eq!(resolve_cli_lang(None, None).expect("default"), CliLang::En);
        assert_eq!(
            resolve_cli_lang(None, Some("")).expect("empty env"),
            CliLang::En
        );
        assert_eq!(
            resolve_cli_lang(None, Some("   ")).expect("whitespace env"),
            CliLang::En
        );

        // Aliases (trimmed, case-insensitive)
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

        // Flag overrides env (even if env would otherwise be invalid or different)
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

        // Fail-closed on empty/invalid explicit --lang or non-empty invalid GW_LANG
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

    #[tokio::test]
    async fn run_report_json_is_invariant_and_terminal_redacts_secrets_in_both_locales() {
        let tmp = TempDir::new().expect("tempdir");
        let db_path = tmp.path().join("gateway.db");
        let dummy_secret = "dummy-cli-report-secret-value-99";
        let secret_track_id = format!("track_{dummy_secret}");

        let registry = Arc::new(TrackHealthRegistry::new([secret_track_id.clone()]));
        let sink = TelemetrySink::open(&db_path, registry).expect("open sink");
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: 1_700_000_000_000,
            workflow_run_id: Some("wf_json_inv".to_string()),
            workflow_scene: WorkflowScene::Ask,
            project_classification: ProjectClassification::InternalL2,
            track_id: secret_track_id.clone(),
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
        sink.flush().await.expect("flush");
        drop(sink);

        // JSON invariance across --lang en and --lang zh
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
        assert_eq!(json_en, json_zh);

        // Invalid --lang fails closed even when --json is set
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

        // Redaction preserves [GATEWAY_REDACTED_SECRET] identically in both En and ZhCn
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
}
