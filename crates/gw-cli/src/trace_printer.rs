use std::io::Write;
use std::sync::Arc;

use gw_core::TelemetryEvent;
use gw_vault::SecretRedactor;

use crate::cli::TraceMode;

pub(crate) struct TracePrinter<W: Write> {
    mode: TraceMode,
    redactor: Arc<SecretRedactor>,
    writer: W,
    requests: u64,
}

impl<W: Write> TracePrinter<W> {
    pub(crate) fn new(mode: TraceMode, redactor: Arc<SecretRedactor>, writer: W) -> Option<Self> {
        (mode != TraceMode::Disabled).then_some(Self {
            mode,
            redactor,
            writer,
            requests: 0,
        })
    }

    pub(crate) fn record(&mut self, event: &TelemetryEvent) {
        if self.mode == TraceMode::Counter {
            self.requests = self.requests.saturating_add(1);
            if self.requests.is_multiple_of(100) {
                let _ = writeln!(self.writer, "trace requests={}", self.requests);
            }
            return;
        }

        // Allow-list metadata. Redact strings before escaping them for the output format.
        let scene = self.redactor.redact(event.workflow_scene.as_header_value());
        let track = self.redactor.redact(&event.track_id);
        let tokens = event.prompt_tokens.saturating_add(event.completion_tokens);
        let status = event.status_code;
        let latency_ms = event.latency_ms;
        let redactions = event.redactions_count;
        if self.mode == TraceMode::Json {
            let summary = serde_json::json!({
                "status": status, "scene": scene, "track": track,
                "tokens": tokens, "latency_ms": latency_ms, "redactions": redactions
            });
            let _ = writeln!(self.writer, "{summary}");
        } else {
            let _ = writeln!(self.writer,
                "trace status={status} scene={scene:?} track={track:?} tokens={tokens} latency_ms={latency_ms} redactions={redactions}");
        }
    }
}

impl<W: Write> Drop for TracePrinter<W> {
    fn drop(&mut self) {
        if self.mode == TraceMode::Counter {
            let _ = writeln!(self.writer, "trace requests={} final", self.requests);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gw_core::{ActiveTier, ProjectClassification, RouteTrustLevel, WorkflowScene};

    fn event() -> TelemetryEvent {
        TelemetryEvent {
            created_at_ms: 0,
            workflow_run_id: Some("excluded".into()),
            workflow_scene: WorkflowScene::Review,
            project_classification: ProjectClassification::InternalL2,
            track_id: "test-marker-123\nnext".into(),
            route_trust_level: RouteTrustLevel::Verified3rd,
            active_tier: ActiveTier::FlagshipMinimal,
            model: "excluded".into(),
            status_code: 502,
            prompt_tokens: 7,
            completion_tokens: 4,
            cached_tokens: 3,
            reasoning_tokens: 1,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: 2,
            latency_ms: 25,
            error_code: Some("excluded".into()),
        }
    }

    #[test]
    fn summaries_redact_before_escaping_and_never_include_other_fields() {
        let redactor = Arc::new(SecretRedactor::new());
        redactor
            .register_secret("test-marker-123")
            .expect("register");
        for mode in [TraceMode::Text, TraceMode::Json] {
            let mut output = Vec::new();
            TracePrinter::new(mode, Arc::clone(&redactor), &mut output)
                .expect("printer")
                .record(&event());
            let line = String::from_utf8(output).expect("utf8");
            assert_eq!(line.lines().count(), 1);
            assert!(line.contains(gw_vault::REDACTION_MARKER));
            assert!(!line.contains("test-marker-123"));
            assert!(!line.contains("excluded"));
            if mode == TraceMode::Json {
                let json: serde_json::Value = serde_json::from_str(&line).expect("json");
                assert_eq!(json["tokens"], 11);
                assert_eq!(json["redactions"], 2);
                assert_eq!(json["scene"], "review");
            }
        }
    }

    #[test]
    fn counter_prints_periodically_and_on_drop() {
        let mut output = Vec::new();
        let mut printer = TracePrinter::new(
            TraceMode::Counter,
            Arc::new(SecretRedactor::new()),
            &mut output,
        )
        .expect("counter");
        let event = event();
        for _ in 0..101 {
            printer.record(&event);
        }
        drop(printer);
        assert_eq!(output, b"trace requests=100\ntrace requests=101 final\n");
    }
}
