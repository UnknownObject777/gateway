use std::fmt::Write as _;
use std::sync::Arc;

use gw_vault::SecretRedactor;

use super::shadow_replay::{
    summarize_shadow_replay, ShadowReplayCase, ShadowReplayHook, ShadowReplaySummary,
};
use super::BotStepStats;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{BotKind, CreateProposalInput, DiclPromotionPayload, ProposalCategory};
use crate::store::ProposalStore;

/// `Flywheel & Eval Bot`: turns `SpotEscalationRecovered` trajectories into `dicl_promotion` proposals
/// and runs offline/shadow replay evaluations via an optional [`ShadowReplayHook`].
#[derive(Default)]
pub(crate) struct FlywheelEvalBot {
    shadow_replay_hook: Option<Arc<dyn ShadowReplayHook>>,
}

impl std::fmt::Debug for FlywheelEvalBot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlywheelEvalBot")
            .field("has_shadow_replay_hook", &self.shadow_replay_hook.is_some())
            .finish()
    }
}

impl FlywheelEvalBot {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            shadow_replay_hook: None,
        }
    }

    #[must_use]
    pub(crate) fn with_shadow_replay_hook(mut self, hook: Arc<dyn ShadowReplayHook>) -> Self {
        self.shadow_replay_hook = Some(hook);
        self
    }

    pub(crate) async fn evaluate_shadow_replay(
        &self,
        cases: &[ShadowReplayCase],
        redactor: &SecretRedactor,
    ) -> Result<ShadowReplaySummary, BotError> {
        let hook = self.shadow_replay_hook.as_ref().ok_or_else(|| {
            BotError::InvalidInput("no ShadowReplayHook configured on FlywheelEvalBot".to_string())
        })?;
        let outcomes = hook.replay_cases(cases).await?;
        Ok(summarize_shadow_replay(&outcomes, redactor))
    }

    pub(crate) fn process_events(
        events: &[GatewayRuntimeEvent],
        store: &ProposalStore,
        redactor: &SecretRedactor,
        now_ms: i64,
    ) -> Result<BotStepStats, BotError> {
        let mut processed = 0_u64;
        let mut created = 0_u64;

        for event in events {
            let GatewayRuntimeEvent::SpotEscalationRecovered {
                workflow_run_id,
                scene,
                classification,
                trigger_error,
                failed_attempt,
                flagship_fix,
            } = event
            else {
                continue;
            };

            processed += 1;
            let scrubbed_run = redactor.redact(workflow_run_id);
            let scrubbed_trigger = redactor.redact(trigger_error);
            let scrubbed_failed = redactor.redact(failed_attempt);
            let scrubbed_fix = redactor.redact(flagship_fix);

            let title = format!(
                "Promote Spot Escalation fix ({}) from run {}",
                scene.as_header_value(),
                scrubbed_run
            );
            let summary = format!(
                "Captured flagship recovery for '{}' under {} classification",
                truncate_single_line(&scrubbed_trigger, 96),
                classification.as_header_value()
            );

            let payload = DiclPromotionPayload {
                project_id: "default".to_string(),
                scene: Some(*scene),
                title: title.clone(),
                trigger_condition: scrubbed_trigger.clone(),
                error_pattern: scrubbed_trigger.clone(),
                recommended_fix: scrubbed_fix.clone(),
                negative_snippet: scrubbed_failed.clone(),
                positive_snippet: scrubbed_fix.clone(),
                anchor_paths: Vec::new(),
                classification: *classification,
            };

            let proposed_content = serde_json::to_string_pretty(&payload)
                .map_err(|err| BotError::Serialization(err.to_string()))?;
            let diff = build_dicl_unified_diff(
                scene.as_header_value(),
                &scrubbed_trigger,
                &scrubbed_failed,
                &scrubbed_fix,
            );

            store.create_proposal(
                CreateProposalInput {
                    id: None,
                    bot_kind: BotKind::FlywheelEval,
                    category: ProposalCategory::DiclPromotion,
                    title,
                    summary,
                    classification: *classification,
                    target_path: None,
                    proposed_content: Some(proposed_content),
                    diff,
                },
                now_ms,
            )?;
            created += 1;
        }

        let summary = format!(
            "flywheel_eval processed {processed} SpotEscalationRecovered event(s), staged {created} dicl_promotion proposal(s)"
        );
        Ok(BotStepStats {
            events_processed: processed,
            proposals_created: created,
            alerts_raised: 0,
            summary,
        })
    }
}

fn truncate_single_line(text: &str, max_chars: usize) -> String {
    let single = super::flatten_single_line(text);
    if single.chars().count() <= max_chars {
        single
    } else {
        let mut s: String = single.chars().take(max_chars).collect();
        s.push_str("...");
        s
    }
}

fn build_dicl_unified_diff(
    scene_slug: &str,
    trigger: &str,
    failed_attempt: &str,
    flagship_fix: &str,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "--- a/dicl/{scene_slug}.exemplar");
    let _ = writeln!(out, "+++ b/dicl/{scene_slug}.exemplar");
    out.push_str("@@ -1,2 +1,3 @@\n");
    let _ = writeln!(out, " trigger: {}", truncate_single_line(trigger, 120));
    for line in failed_attempt.lines() {
        let _ = writeln!(out, "-{line}");
    }
    if failed_attempt.is_empty() {
        out.push_str("-(empty failed attempt)\n");
    }
    for line in flagship_fix.lines() {
        let _ = writeln!(out, "+{line}");
    }
    if flagship_fix.is_empty() {
        out.push_str("+(empty flagship fix)\n");
    }
    out
}
