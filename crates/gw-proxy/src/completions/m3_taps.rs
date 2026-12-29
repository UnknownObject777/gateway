use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gw_bots::{BotEventBus, GatewayRuntimeEvent};
use gw_core::{ActiveTier, ChatMessageIr, ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_enterprise::{
    EgressMode, GatewaySpan, OtelTracer, TraceContext, OTEL_ATTR_CASBIN_VERDICT,
    OTEL_ATTR_CLASSIFICATION, OTEL_ATTR_ROLE, OTEL_ATTR_SCENE, OTEL_ATTR_TIER, OTEL_ATTR_TRACK_ID,
};
use gw_memory::{DistillationEvent, SleepCycleWorker};
use gw_vault::SecretRedactor;
use serde_json::Value;

pub(super) use super::m3_memory_tap::{query_per_track_memory_reminders, PerTrackMemoryQuery};
use crate::sse::unix_epoch_ms_i64;
use crate::ProxyState;

const MAX_EXCERPT_CHARS: usize = 512;

#[derive(Clone)]
pub(crate) struct SpotRecoveryHint {
    pub workflow_run_id: String,
    pub trigger_error: String,
    pub failed_attempt: String,
}

#[derive(Clone)]
pub(crate) struct OtelSpanMeta {
    pub tracer: Arc<OtelTracer>,
    pub trace_ctx: TraceContext,
    pub start_unix_nano: u64,
    pub sub_role: String,
    pub casbin_verdict: &'static str,
    pub egress_mode: EgressMode,
    pub pseudonym_replacements: u64,
}

impl OtelSpanMeta {
    pub(crate) fn record_completion(
        &self,
        scene: WorkflowScene,
        classification: ProjectClassification,
        track_id: &str,
        tier: ActiveTier,
        status_code: u16,
    ) {
        let mut attributes = BTreeMap::new();
        attributes.insert(
            OTEL_ATTR_SCENE.to_string(),
            scene.as_header_value().to_string(),
        );
        attributes.insert(
            OTEL_ATTR_CLASSIFICATION.to_string(),
            classification.as_header_value().to_string(),
        );
        attributes.insert(OTEL_ATTR_ROLE.to_string(), self.sub_role.clone());
        attributes.insert(OTEL_ATTR_TRACK_ID.to_string(), track_id.to_string());
        attributes.insert(
            OTEL_ATTR_TIER.to_string(),
            tier.as_header_value().to_string(),
        );
        attributes.insert(
            OTEL_ATTR_CASBIN_VERDICT.to_string(),
            self.casbin_verdict.to_string(),
        );

        let span = GatewaySpan {
            trace_id: self.trace_ctx.trace_id.clone(),
            span_id: self.trace_ctx.span_id.clone(),
            parent_span_id: self.trace_ctx.parent_span_id.clone(),
            name: "POST /v1/chat/completions".to_string(),
            start_time_unix_nano: self.start_unix_nano,
            end_time_unix_nano: unix_epoch_ns().max(self.start_unix_nano),
            status_code,
            attributes,
        }
        .with_governance_metadata(self.egress_mode, self.pseudonym_replacements);

        self.tracer.record_span_non_blocking(span);
    }
}

pub(crate) struct ToolLoweringFailureTap<'a> {
    pub bus: Option<&'a Arc<BotEventBus>>,
    pub redactor: &'a SecretRedactor,
    pub workflow_run_id: Option<&'a str>,
    pub scene: WorkflowScene,
    pub classification: ProjectClassification,
    pub virtual_tool: &'a str,
    pub raw_arguments: &'a str,
    pub reason: &'a str,
}

pub(super) fn extract_latest_user_text(messages: &[ChatMessageIr]) -> String {
    messages
        .iter()
        .rfind(|m| m.role == "user")
        .map_or_else(String::new, |msg| {
            truncate_chars(&message_content_text(&msg.content), MAX_EXCERPT_CHARS)
        })
}

pub(super) fn build_spot_recovery_hint(
    messages: &[ChatMessageIr],
    effective_run_id: Option<&str>,
    redactor: &SecretRedactor,
) -> SpotRecoveryHint {
    let trigger_error = messages
        .iter()
        .rfind(|m| m.role == "tool")
        .map(|m| truncate_chars(&message_content_text(&m.content), MAX_EXCERPT_CHARS))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "repeated tool thrashing".to_string());
    let failed_attempt = messages
        .iter()
        .rfind(|m| m.role == "assistant")
        .map_or_else(
            || "prior assistant attempt".to_string(),
            |m| {
                let text = message_content_text(&m.content);
                if !text.is_empty() {
                    truncate_chars(&text, MAX_EXCERPT_CHARS)
                } else if let Some(ref tcs) = m.tool_calls {
                    truncate_chars(&Value::Array(tcs.clone()).to_string(), MAX_EXCERPT_CHARS)
                } else {
                    "prior assistant tool attempt".to_string()
                }
            },
        );

    SpotRecoveryHint {
        workflow_run_id: effective_run_id.unwrap_or("wf_spot_escalation").to_string(),
        trigger_error: redactor.redact(&trigger_error),
        failed_attempt: redactor.redact(&failed_attempt),
    }
}

pub(super) fn emit_outbound_prompt_mirrored(
    state: &ProxyState,
    workflow_run_id: Option<&str>,
    classification: ProjectClassification,
    track_id: &str,
    route_trust_level: RouteTrustLevel,
    body_map: &serde_json::Map<String, Value>,
) {
    let Some(bus) = state.active_bot_events() else {
        return;
    };
    let sample = body_map
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .rfind(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        })
        .and_then(|m| m.get("content"))
        .map_or_else(String::new, message_content_text);
    let scrubbed = state
        .redactor
        .redact(&truncate_chars(&sample, MAX_EXCERPT_CHARS));
    if !scrubbed.trim().is_empty() {
        bus.publish_non_blocking(GatewayRuntimeEvent::OutboundPromptMirrored {
            workflow_run_id: workflow_run_id.map(str::to_string),
            classification,
            track_id: track_id.to_string(),
            route_trust_level,
            prompt_sample: scrubbed,
        });
    }
}

pub(crate) fn emit_spot_escalation_recovered(
    bus: Option<&Arc<BotEventBus>>,
    redactor: &SecretRedactor,
    hint: Option<&SpotRecoveryHint>,
    scene: WorkflowScene,
    classification: ProjectClassification,
    flagship_fix: &str,
) {
    let (Some(bus), Some(hint)) = (bus, hint) else {
        return;
    };
    let fix = redactor.redact(&truncate_chars(flagship_fix, MAX_EXCERPT_CHARS));
    if !fix.trim().is_empty() {
        bus.publish_non_blocking(GatewayRuntimeEvent::SpotEscalationRecovered {
            workflow_run_id: hint.workflow_run_id.clone(),
            scene,
            classification,
            trigger_error: hint.trigger_error.clone(),
            failed_attempt: hint.failed_attempt.clone(),
            flagship_fix: fix,
        });
    }
}

pub(crate) fn emit_tool_lowering_failed(tap: &ToolLoweringFailureTap<'_>) {
    let Some(bus) = tap.bus else {
        return;
    };
    bus.publish_non_blocking(GatewayRuntimeEvent::ToolLoweringFailed {
        workflow_run_id: tap.workflow_run_id.map(str::to_string),
        scene: tap.scene,
        classification: tap.classification,
        virtual_tool: tap.redactor.redact(tap.virtual_tool),
        raw_arguments: tap
            .redactor
            .redact(&truncate_chars(tap.raw_arguments, MAX_EXCERPT_CHARS)),
        reason: tap
            .redactor
            .redact(&truncate_chars(tap.reason, MAX_EXCERPT_CHARS)),
    });
}

pub(crate) fn emit_telemetry_sampled(
    bus: Option<&Arc<BotEventBus>>,
    track_id: &str,
    prompt_tokens: u64,
    cached_tokens: u64,
) {
    if let Some(bus) = bus {
        bus.publish_non_blocking(GatewayRuntimeEvent::TelemetrySampled {
            track_id: track_id.to_string(),
            prompt_tokens,
            cached_tokens,
        });
    }
}

pub(crate) fn emit_tutor_session_completed(
    worker: Option<&SleepCycleWorker>,
    redactor: &SecretRedactor,
    scene: WorkflowScene,
    classification: ProjectClassification,
    user_topic: &str,
    coaching_response: &str,
) {
    if scene != WorkflowScene::Tutor {
        return;
    }
    let Some(worker) = worker else {
        return;
    };
    let topic = redactor.redact(&truncate_chars(user_topic, 180));
    let strategy = redactor.redact(&truncate_chars(coaching_response, MAX_EXCERPT_CHARS));
    if !topic.trim().is_empty() && !strategy.trim().is_empty() {
        let _ = worker.enqueue_non_blocking(DistillationEvent::TutorSessionCompleted {
            project_id: "default".to_string(),
            classification,
            topic: topic.clone(),
            knowledge_gap: topic,
            coaching_strategy: strategy,
            anchor_paths: Vec::new(),
            completed_at_ms: unix_epoch_ms_i64(),
        });
    }
}

pub(super) fn unix_epoch_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

fn message_content_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    trimmed.chars().take(max_chars).collect()
}
