use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gw_core::{ProjectClassification, TrackHealthRegistry};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde::{Deserialize, Serialize};

use super::BotStepStats;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{BotKind, CreateProposalInput, ProposalCategory, RoutePolicyPayload};
use crate::store::ProposalStore;

/// Default deterministic canary verification token expected in probe responses.
pub const DEFAULT_CANARY_TOKEN: &str = "GATEWAY_CANARY_OK";
/// Default deterministic canary prompt aligned with `BotsConfig.canary_prompt`.
pub const DEFAULT_CANARY_PROMPT: &str = "Reply with exact token: GATEWAY_CANARY_OK";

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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanaryProbeTarget {
    pub track_id: String,
    pub endpoint_url: String,
    pub model: String,
    #[serde(default, skip_serializing)]
    pub bearer_token: Option<String>,
    pub expected_token: String,
    #[serde(default)]
    pub canary_prompt: Option<String>,
}

impl std::fmt::Debug for CanaryProbeTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted_token = self.bearer_token.as_ref().map(|_| REDACTION_MARKER);
        f.debug_struct("CanaryProbeTarget")
            .field("track_id", &self.track_id)
            .field("endpoint_url", &self.endpoint_url)
            .field("model", &self.model)
            .field("bearer_token", &redacted_token)
            .field("expected_token", &self.expected_token)
            .field("canary_prompt", &self.canary_prompt)
            .finish()
    }
}

impl CanaryProbeTarget {
    #[must_use]
    pub fn new(
        track_id: impl Into<String>,
        endpoint_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            track_id: track_id.into(),
            endpoint_url: endpoint_url.into(),
            model: model.into(),
            bearer_token: None,
            expected_token: DEFAULT_CANARY_TOKEN.to_string(),
            canary_prompt: None,
        }
    }

    #[must_use]
    pub fn with_bearer_token(mut self, bearer_token: impl Into<String>) -> Self {
        self.bearer_token = Some(bearer_token.into());
        self
    }

    #[must_use]
    pub fn with_expected_token(mut self, expected_token: impl Into<String>) -> Self {
        self.expected_token = expected_token.into();
        self
    }

    #[must_use]
    pub fn with_canary_prompt(mut self, canary_prompt: impl Into<String>) -> Self {
        self.canary_prompt = Some(canary_prompt.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanaryProbeOutcome {
    pub status_code: Option<u16>,
    pub response_text: String,
    pub latency_ms: u64,
}

pub trait CanaryTransport: Send + Sync {
    fn probe<'a>(
        &'a self,
        target: &'a CanaryProbeTarget,
    ) -> Pin<Box<dyn Future<Output = Result<CanaryProbeOutcome, BotError>> + Send + 'a>>;
}

/// Production HTTP canary transport backed by `reqwest` (`rustls-tls`).
#[derive(Clone)]
pub struct ReqwestCanaryTransport {
    client: reqwest::Client,
    redactor: Option<Arc<SecretRedactor>>,
}

impl std::fmt::Debug for ReqwestCanaryTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReqwestCanaryTransport")
            .field("has_redactor", &self.redactor.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for ReqwestCanaryTransport {
    fn default() -> Self {
        Self::new(Duration::from_secs(10))
    }
}

impl ReqwestCanaryTransport {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            redactor: None,
        }
    }

    #[must_use]
    pub fn with_redactor(mut self, redactor: Arc<SecretRedactor>) -> Self {
        self.redactor = Some(redactor);
        self
    }
}

impl CanaryTransport for ReqwestCanaryTransport {
    fn probe<'a>(
        &'a self,
        target: &'a CanaryProbeTarget,
    ) -> Pin<Box<dyn Future<Output = Result<CanaryProbeOutcome, BotError>> + Send + 'a>> {
        let client = self.client.clone();
        let redactor = self.redactor.clone();
        Box::pin(async move {
            let started = Instant::now();
            let prompt = target
                .canary_prompt
                .clone()
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| format!("Reply with exact token: {}", target.expected_token));
            let body = serde_json::json!({
                "model": target.model,
                "messages": [{
                    "role": "user",
                    "content": prompt,
                }],
                "max_tokens": 16,
                "temperature": 0.0,
                "stream": false
            });

            let mut req = client.post(&target.endpoint_url).json(&body);
            if let Some(ref bearer) = target.bearer_token {
                req = req.bearer_auth(bearer);
            }

            let resp = req.send().await.map_err(|err| {
                BotError::Transport(super::scrub_bearer_and_secrets(
                    &err.to_string(),
                    target.bearer_token.as_deref(),
                    redactor.as_deref(),
                ))
            })?;
            let status_code = resp.status().as_u16();
            let raw_text = resp.text().await.map_err(|err| {
                BotError::Transport(super::scrub_bearer_and_secrets(
                    &err.to_string(),
                    target.bearer_token.as_deref(),
                    redactor.as_deref(),
                ))
            })?;
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

            let extracted = serde_json::from_str::<serde_json::Value>(&raw_text)
                .ok()
                .and_then(|val| {
                    val.get("choices")?
                        .get(0)?
                        .get("message")?
                        .get("content")?
                        .as_str()
                        .map(ToOwned::to_owned)
                })
                .unwrap_or(raw_text);
            let response_text = super::scrub_bearer_and_secrets(
                &extracted,
                target.bearer_token.as_deref(),
                redactor.as_deref(),
            );

            Ok(CanaryProbeOutcome {
                status_code: Some(status_code),
                response_text,
                latency_ms,
            })
        })
    }
}

/// Deterministic in-memory canary transport for offline tests.
#[derive(Debug, Default)]
pub struct MockCanaryTransport {
    responses: Mutex<BTreeMap<String, Result<CanaryProbeOutcome, String>>>,
}

impl MockCanaryTransport {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_response(&self, track_id: impl Into<String>, outcome: CanaryProbeOutcome) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.insert(track_id.into(), Ok(outcome));
        }
    }

    pub fn set_error(&self, track_id: impl Into<String>, err: impl Into<String>) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.insert(track_id.into(), Err(err.into()));
        }
    }
}

impl CanaryTransport for MockCanaryTransport {
    fn probe<'a>(
        &'a self,
        target: &'a CanaryProbeTarget,
    ) -> Pin<Box<dyn Future<Output = Result<CanaryProbeOutcome, BotError>> + Send + 'a>> {
        let res = self
            .responses
            .lock()
            .ok()
            .and_then(|g| g.get(&target.track_id).cloned());
        Box::pin(async move {
            match res {
                Some(Ok(outcome)) => Ok(outcome),
                Some(Err(msg)) => Err(BotError::Transport(super::scrub_bearer_and_secrets(
                    &msg,
                    target.bearer_token.as_deref(),
                    None,
                ))),
                None => Ok(CanaryProbeOutcome {
                    status_code: Some(200),
                    response_text: target.expected_token.clone(),
                    latency_ms: 5,
                }),
            }
        })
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

impl SreFinOpsBot {
    #[must_use]
    pub(crate) fn new(config: SreFinOpsConfig) -> Self {
        Self {
            config,
            cache_baselines: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) async fn run(
        &self,
        events: &[GatewayRuntimeEvent],
        targets: &[CanaryProbeTarget],
        transport: &dyn CanaryTransport,
        health_registry: &TrackHealthRegistry,
        store: &ProposalStore,
        now_ms: i64,
    ) -> Result<BotStepStats, BotError> {
        let (canary_alerts, canary_proposals) = self
            .run_canary_probes(targets, transport, health_registry, store, now_ms)
            .await?;
        let (events_processed, cache_alerts, cache_proposals) =
            self.audit_cache_drops(events, store, now_ms)?;

        let alerts_raised = canary_alerts + cache_alerts;
        let proposals_created = canary_proposals + cache_proposals;
        let summary = format!(
            "sre_finops probed {} track(s), audited {events_processed} telemetry sample(s), raised {alerts_raised} alert(s), staged {proposals_created} route_policy proposal(s)",
            targets.len()
        );
        Ok(BotStepStats {
            events_processed,
            proposals_created,
            alerts_raised,
            summary,
        })
    }

    async fn run_canary_probes(
        &self,
        targets: &[CanaryProbeTarget],
        transport: &dyn CanaryTransport,
        health_registry: &TrackHealthRegistry,
        store: &ProposalStore,
        now_ms: i64,
    ) -> Result<(u64, u64), BotError> {
        let now_u64 = u64::try_from(now_ms.max(0)).unwrap_or(0);
        let mut alerts_raised = 0_u64;
        let mut proposals_created = 0_u64;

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
                // Emergency single-step circuit-breaker trip (ONLY immediate runtime mutation allowed by §1.3!)
                health_registry.trip_open_at(&target.track_id, err_code, now_u64);
                alerts_raised += 1;

                stage_route_policy_proposal(store, &target.track_id, None, true, &reason, now_ms)?;
                proposals_created += 1;
            }
        }
        Ok((alerts_raised, proposals_created))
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
