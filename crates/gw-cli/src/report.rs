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
                demoted: false,
                priority_override: None,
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
#[path = "report_tests.rs"]
mod tests;
