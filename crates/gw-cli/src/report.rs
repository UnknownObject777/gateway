use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use gw_core::{
    CoreError, TelemetrySink, TelemetrySnapshot, TrackCircuitState, TrackHealth,
    TELEMETRY_SCHEMA_SQL,
};
use gw_vault::SecretRedactor;
use rusqlite::Connection;

use crate::cli::ReportArgs;
use crate::error::CliError;

/// Runs `gw report` writing either JSON or human-readable terminal report to `out`.
pub(crate) fn run_report<W: Write>(args: &ReportArgs, out: &mut W) -> Result<(), CliError> {
    let snapshot = load_report_snapshot(&args.db)?;
    let rendered = if args.json {
        format_json_report(&snapshot)?
    } else {
        format_terminal_report(&snapshot)
    };
    writeln!(out, "{rendered}")?;
    out.flush()?;
    Ok(())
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

/// Formats a `TelemetrySnapshot` as a human-readable terminal cost-savings & track health report.
#[must_use]
pub(crate) fn format_terminal_report(snapshot: &TelemetrySnapshot) -> String {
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
}
