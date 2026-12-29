use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gw_bots::{BotEventBus, ForegroundLoadGuard};
use gw_compiler::{TargetShell, VirtualToolKind};
use gw_core::{
    calculate_cost_and_savings, ActiveTier, OutboundStreamHook, ProjectClassification,
    ResolvedModelPricing, RouteTrustLevel, TelemetryEvent, TelemetrySink, TrackHealthRegistry,
    UsageIr, WorkflowScene,
};
use gw_enterprise::{PseudonymSession, QuotaLedger};
use gw_memory::SleepCycleWorker;
use gw_vault::SecretRedactor;

use crate::completions::{
    emit_spot_escalation_recovered, emit_telemetry_sampled, emit_tutor_session_completed,
    OtelSpanMeta, SpotRecoveryHint,
};
use crate::nim::estimate_tokens_from_chars;

/// Runtime parameters passed into the SSE stream normalizer task.
pub(crate) struct SseProxyContext {
    pub track_id: String,
    pub model_label: String,
    pub bind_addr: String,
    pub target_shell: TargetShell,
    pub exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    pub active_tier: ActiveTier,
    pub route_trust_level: RouteTrustLevel,
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub project_classification: ProjectClassification,
    pub prompt_chars: usize,
    pub resolved_pricing: ResolvedModelPricing,
    pub baseline_pricing: Option<ResolvedModelPricing>,
    pub redactor: Arc<SecretRedactor>,
    pub health_registry: Arc<TrackHealthRegistry>,
    pub telemetry: Option<TelemetrySink>,
    pub outbound_hooks: Vec<Arc<dyn OutboundStreamHook>>,
    pub started_at: Instant,
    pub pseudonym_session: PseudonymSession,
    pub bot_events: Option<Arc<BotEventBus>>,
    pub sleep_worker: Option<SleepCycleWorker>,
    pub quota_commit: Option<(Arc<QuotaLedger>, String)>,
    pub otel_meta: Option<OtelSpanMeta>,
    pub spot_recovery_hint: Option<SpotRecoveryHint>,
    pub user_topic: String,
    pub fg_guard: Option<ForegroundLoadGuard>,
}

/// Per-stream counters and bounded assistant preview accumulated across SSE chunks.
#[derive(Debug, Default)]
pub(super) struct StreamAccumulators {
    pub(super) completion_chars: usize,
    pub(super) redactions_count: u64,
    pub(super) assistant_preview: String,
}

pub(super) async fn finalize_stream_telemetry(
    ctx: &mut SseProxyContext,
    saw_usage: bool,
    usage: UsageIr,
    acc: &StreamAccumulators,
    status_code: u16,
    error_code: Option<String>,
) {
    let final_usage = if saw_usage {
        usage
    } else {
        UsageIr {
            prompt_tokens: estimate_tokens_from_chars(ctx.prompt_chars),
            completion_tokens: estimate_tokens_from_chars(acc.completion_chars),
            cached_tokens: 0,
            reasoning_tokens: 0,
            estimated: true,
        }
    };

    let now_ms = unix_epoch_ms_i64();
    let cost = calculate_cost_and_savings(
        &ctx.resolved_pricing,
        &final_usage,
        ctx.baseline_pricing.as_ref(),
    );

    if status_code == 200 {
        if let Some((ref ledger, ref role)) = ctx.quota_commit {
            let total_tokens = final_usage
                .prompt_tokens
                .saturating_add(final_usage.completion_tokens);
            if let Err(err) = ledger
                .commit_usage(
                    role,
                    ctx.project_classification,
                    ctx.workflow_scene,
                    total_tokens,
                    cost.estimated_cost_usd,
                    now_ms,
                )
                .await
            {
                tracing::warn!(
                    error = %ctx.redactor.redact(&err.to_string()),
                    "QuotaLedger streaming commit_usage failed"
                );
            }
        }
        emit_telemetry_sampled(
            ctx.bot_events.as_ref(),
            &ctx.track_id,
            final_usage.prompt_tokens,
            final_usage.cached_tokens,
        );
        emit_spot_escalation_recovered(
            ctx.bot_events.as_ref(),
            &ctx.redactor,
            ctx.spot_recovery_hint.as_ref(),
            ctx.workflow_scene,
            ctx.project_classification,
            &acc.assistant_preview,
        );
        emit_tutor_session_completed(
            ctx.sleep_worker.as_ref(),
            &ctx.redactor,
            ctx.workflow_scene,
            ctx.project_classification,
            &ctx.user_topic,
            &acc.assistant_preview,
        );
    }

    if let Some(ref meta) = ctx.otel_meta {
        meta.record_completion(
            ctx.workflow_scene,
            ctx.project_classification,
            &ctx.track_id,
            ctx.active_tier,
            status_code,
        );
    }

    if let Some(ref sink) = ctx.telemetry {
        let latency_ms = u64::try_from(ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: now_ms,
            workflow_run_id: ctx.workflow_run_id.clone(),
            workflow_scene: ctx.workflow_scene,
            project_classification: ctx.project_classification,
            track_id: ctx.track_id.clone(),
            route_trust_level: ctx.route_trust_level,
            active_tier: ctx.active_tier,
            model: ctx.model_label.clone(),
            status_code,
            prompt_tokens: final_usage.prompt_tokens,
            completion_tokens: final_usage.completion_tokens,
            cached_tokens: final_usage.cached_tokens,
            reasoning_tokens: final_usage.reasoning_tokens,
            usage_estimated: final_usage.estimated,
            estimated_cost_usd: cost.estimated_cost_usd,
            estimated_savings_usd: cost.estimated_savings_usd,
            redactions_count: acc.redactions_count,
            latency_ms,
            error_code,
        });
    }

    let _ = ctx.fg_guard.take();
}

pub(crate) fn unix_epoch_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
