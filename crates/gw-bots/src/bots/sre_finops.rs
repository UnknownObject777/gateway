use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use gw_core::{ProjectClassification, TrackHealthRegistry};
use serde::{Deserialize, Serialize};

use super::canary_transport::{
    CanaryProbeTarget, CanaryTransport, DEFAULT_CANARY_PROMPT, DEFAULT_CANARY_TOKEN,
};
use super::BotStepStats;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{BotKind, CreateProposalInput, ProposalCategory, RoutePolicyPayload};
use crate::store::ProposalStore;

fn default_canary_prompt() -> String {
    DEFAULT_CANARY_PROMPT.to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SreFinOpsConfig {
    pub min_audit_prompt_tokens: u64,
    pub cache_drop_threshold: f64,
    pub min_cache_hit_ratio: Option<f64>,
    #[serde(default = "default_canary_prompt")]
    pub canary_prompt: String,
}

impl Default for SreFinOpsConfig {
    fn default() -> Self {
        Self {
            min_audit_prompt_tokens: 500,
            cache_drop_threshold: 0.30,
            min_cache_hit_ratio: None,
            canary_prompt: default_canary_prompt(),
        }
    }
}

/// `SRE & FinOps Bot`: runs deterministic Canary Probes (emergency circuit-breaking poisoned tracks)
/// and audits Prefix Cache hit-ratio drops.
pub(crate) struct SreFinOpsBot {
    config: SreFinOpsConfig,
    cache_baselines: Mutex<BTreeMap<String, f64>>,
}

impl Default for SreFinOpsBot {
    fn default() -> Self {
        Self::new(SreFinOpsConfig::default())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CanaryProbeFailure {
    pub(crate) track_id: String,
    pub(crate) err_code: Option<u16>,
    pub(crate) reason: String,
}

impl SreFinOpsBot {
    #[must_use]
    pub(crate) fn new(config: SreFinOpsConfig) -> Self {
        Self {
            config,
            cache_baselines: Mutex::new(BTreeMap::new()),
        }
    }

    /// Executes only the async HTTP canary probes without touching SQLite on Tokio worker threads.
    pub(crate) async fn probe_canary_targets(
        &self,
        targets: &[CanaryProbeTarget],
        transport: &dyn CanaryTransport,
    ) -> Vec<CanaryProbeFailure> {
        let mut failures = Vec::new();
        for target in targets {
            let resolved_target;
            let probe_target = if target.canary_prompt.is_none()
                && !self.config.canary_prompt.trim().is_empty()
                && (self.config.canary_prompt != DEFAULT_CANARY_PROMPT
                    || target.expected_token == DEFAULT_CANARY_TOKEN)
            {
                resolved_target = target
                    .clone()
                    .with_canary_prompt(self.config.canary_prompt.clone());
                &resolved_target
            } else {
                target
            };
            let probe_res = transport.probe(probe_target).await;
            let failure_detail = match probe_res {
                Ok(ref outcome) => {
                    let status = outcome.status_code.unwrap_or(502);
                    if !(200..300).contains(&status) {
                        Some((Some(status), format!("canary probe returned HTTP {status}")))
                    } else if !outcome.response_text.contains(&target.expected_token) {
                        Some((
                            Some(502),
                            format!(
                                "poisoned canary response missing expected token '{}'",
                                target.expected_token
                            ),
                        ))
                    } else {
                        None
                    }
                }
                Err(err) => {
                    let scrubbed_err = super::scrub_bearer_and_secrets(
                        &err.to_string(),
                        target.bearer_token.as_deref(),
                        None,
                    );
                    Some((
                        Some(503),
                        format!("canary transport failure: {scrubbed_err}"),
                    ))
                }
            };

            if let Some((err_code, reason)) = failure_detail {
                failures.push(CanaryProbeFailure {
                    track_id: target.track_id.clone(),
                    err_code,
                    reason,
                });
            }
        }
        failures
    }

    /// Synchronous blocking phase: trips circuit breakers, stages `route_policy` proposals,
    /// and audits Prefix Cache hit-ratio drops inside `tokio::task::spawn_blocking`.
    pub(crate) fn finalize_synchronous(
        &self,
        probed_track_count: usize,
        canary_failures: &[CanaryProbeFailure],
        events: &[GatewayRuntimeEvent],
        health_registry: &TrackHealthRegistry,
        store: &ProposalStore,
        now_ms: i64,
    ) -> Result<BotStepStats, BotError> {
        let now_u64 = u64::try_from(now_ms.max(0)).unwrap_or(0);
        let mut canary_alerts = 0_u64;
        let mut canary_proposals = 0_u64;

        for failure in canary_failures {
            health_registry.trip_open_at(&failure.track_id, failure.err_code, now_u64);
            canary_alerts += 1;
            stage_route_policy_proposal(
                store,
                &failure.track_id,
                None,
                true,
                &failure.reason,
                now_ms,
            )?;
            canary_proposals += 1;
        }

        let (events_processed, cache_alerts, cache_proposals) =
            self.audit_cache_drops(events, store, now_ms)?;

        let alerts_raised = canary_alerts + cache_alerts;
        let proposals_created = canary_proposals + cache_proposals;
        let summary = format!(
            "sre_finops probed {probed_track_count} track(s), audited {events_processed} telemetry sample(s), raised {alerts_raised} alert(s), staged {proposals_created} route_policy proposal(s)"
        );
        Ok(BotStepStats {
            events_processed,
            proposals_created,
            alerts_raised,
            summary,
        })
    }

    fn audit_cache_drops(
        &self,
        events: &[GatewayRuntimeEvent],
        store: &ProposalStore,
        now_ms: i64,
    ) -> Result<(u64, u64, u64), BotError> {
        let mut events_processed = 0_u64;
        let mut alerts_raised = 0_u64;
        let mut proposals_created = 0_u64;
        let mut alerted_cache_tracks = BTreeSet::new();

        for event in events {
            let GatewayRuntimeEvent::TelemetrySampled {
                track_id,
                prompt_tokens,
                cached_tokens,
            } = event
            else {
                continue;
            };
            events_processed += 1;

            if *prompt_tokens < self.config.min_audit_prompt_tokens || *prompt_tokens == 0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let ratio = ((*cached_tokens).min(*prompt_tokens) as f64) / (*prompt_tokens as f64);

            let prev_ratio = self
                .cache_baselines
                .lock()
                .ok()
                .and_then(|mut map| map.insert(track_id.clone(), ratio));

            let drop_exceeded =
                prev_ratio.is_some_and(|prev| (prev - ratio) >= self.config.cache_drop_threshold);
            let floor_breached = self
                .config
                .min_cache_hit_ratio
                .is_some_and(|floor| ratio < floor);

            if (drop_exceeded || floor_breached) && alerted_cache_tracks.insert(track_id.clone()) {
                alerts_raised += 1;
                let reason = if let Some(prev) = prev_ratio {
                    format!(
                        "Prefix Cache hit ratio dropped from {:.1}% to {:.1}% on track '{}'",
                        prev * 100.0,
                        ratio * 100.0,
                        track_id
                    )
                } else {
                    format!(
                        "Prefix Cache hit ratio {:.1}% below configured minimum on track '{}'",
                        ratio * 100.0,
                        track_id
                    )
                };

                stage_route_policy_proposal(store, track_id, Some(500), true, &reason, now_ms)?;
                proposals_created += 1;
            }
        }
        Ok((events_processed, alerts_raised, proposals_created))
    }
}

fn stage_route_policy_proposal(
    store: &ProposalStore,
    track_id: &str,
    priority_override: Option<u32>,
    demoted: bool,
    reason: &str,
    now_ms: i64,
) -> Result<(), BotError> {
    let payload = RoutePolicyPayload {
        track_id: track_id.to_string(),
        priority_override,
        demoted,
        reason: reason.to_string(),
    };
    let proposed_content = serde_json::to_string_pretty(&payload)
        .map_err(|err| BotError::Serialization(err.to_string()))?;
    let prio_line = priority_override.map_or_else(
        || "priority_override: null".to_string(),
        |p| format!("priority_override: {p}"),
    );
    let diff = format!(
        "--- a/routes/{track_id}.yaml\n+++ b/routes/{track_id}.yaml\n@@ -1,2 +1,3 @@\n track_id: {track_id}\n-demoted: false\n+demoted: {demoted}\n+{prio_line}\n+# reason: {reason}\n"
    );

    store.create_proposal(
        CreateProposalInput {
            id: None,
            bot_kind: BotKind::SreFinOps,
            category: ProposalCategory::RoutePolicy,
            title: format!("Demote degraded track '{track_id}'"),
            summary: reason.to_string(),
            classification: ProjectClassification::PublicL1,
            target_path: None,
            proposed_content: Some(proposed_content),
            diff,
        },
        now_ms,
    )?;
    Ok(())
}
