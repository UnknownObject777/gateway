use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gw_core::{ActiveTier, WorkflowScene};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde::{Deserialize, Serialize};

use crate::error::BotError;

const fn default_baseline_passed() -> bool {
    true
}

/// Single historical or shadow-traffic trajectory evaluated by [`ShadowReplayHook`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowReplayCase {
    pub case_id: String,
    pub candidate_model: String,
    pub prompt_summary: String,
    #[serde(default)]
    pub expected_scene: Option<WorkflowScene>,
    #[serde(default)]
    pub expected_tier: Option<ActiveTier>,
    #[serde(default = "default_baseline_passed")]
    pub baseline_passed: bool,
    #[serde(default)]
    pub baseline_latency_ms: i64,
}

impl ShadowReplayCase {
    #[must_use]
    pub fn new(
        case_id: impl Into<String>,
        candidate_model: impl Into<String>,
        prompt_summary: impl Into<String>,
    ) -> Self {
        Self {
            case_id: case_id.into(),
            candidate_model: candidate_model.into(),
            prompt_summary: prompt_summary.into(),
            expected_scene: None,
            expected_tier: None,
            baseline_passed: true,
            baseline_latency_ms: 0,
        }
    }

    #[must_use]
    pub const fn with_expected_headers(
        mut self,
        expected_scene: Option<WorkflowScene>,
        expected_tier: Option<ActiveTier>,
    ) -> Self {
        self.expected_scene = expected_scene;
        self.expected_tier = expected_tier;
        self
    }

    #[must_use]
    pub const fn with_baseline(mut self, baseline_passed: bool, baseline_latency_ms: i64) -> Self {
        self.baseline_passed = baseline_passed;
        self.baseline_latency_ms = baseline_latency_ms;
        self
    }
}

/// Outcome of replaying a single [`ShadowReplayCase`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowReplayResult {
    pub case_id: String,
    pub passed: bool,
    pub baseline_passed: bool,
    pub latency_delta_ms: i64,
    pub cost_delta_usd: f64,
    pub failure_note: Option<String>,
}

/// Aggregated summary across a batch of shadow replay outcomes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowReplaySummary {
    pub total_cases: usize,
    pub passed_cases: usize,
    pub regressions: usize,
    pub pass_rate: f64,
    pub avg_latency_delta_ms: f64,
    pub total_cost_delta_usd: f64,
    pub scrubbed_notes: Vec<String>,
}

/// Pluggable offline/shadow replay evaluator hook attached to [`ScavengerBotRuntime`](crate::ScavengerBotRuntime).
pub trait ShadowReplayHook: Send + Sync {
    fn replay_cases<'a>(
        &'a self,
        cases: &'a [ShadowReplayCase],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ShadowReplayResult>, BotError>> + Send + 'a>>;
}

/// Deterministic in-memory [`ShadowReplayHook`] adapter for offline unit/integration tests.
#[derive(Debug, Default)]
pub struct MockShadowReplayHook {
    results: Mutex<BTreeMap<String, ShadowReplayResult>>,
    forced_error: Mutex<Option<String>>,
}

impl MockShadowReplayHook {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_result(&self, result: ShadowReplayResult) {
        if let Ok(mut guard) = self.results.lock() {
            guard.insert(result.case_id.clone(), result);
        }
    }

    pub fn set_error(&self, err: Option<String>) {
        if let Ok(mut guard) = self.forced_error.lock() {
            *guard = err;
        }
    }
}

impl ShadowReplayHook for MockShadowReplayHook {
    fn replay_cases<'a>(
        &'a self,
        cases: &'a [ShadowReplayCase],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ShadowReplayResult>, BotError>> + Send + 'a>> {
        let maybe_err = self.forced_error.lock().ok().and_then(|g| g.clone());
        let map_snapshot = self.results.lock().ok().map(|g| g.clone());
        Box::pin(async move {
            if let Some(msg) = maybe_err {
                return Err(BotError::Transport(msg));
            }
            let map = map_snapshot.unwrap_or_default();
            let mut out = Vec::with_capacity(cases.len());
            for case in cases {
                if let Some(existing) = map.get(&case.case_id) {
                    out.push(existing.clone());
                } else {
                    out.push(ShadowReplayResult {
                        case_id: case.case_id.clone(),
                        passed: true,
                        baseline_passed: case.baseline_passed,
                        latency_delta_ms: 0,
                        cost_delta_usd: 0.0,
                        failure_note: None,
                    });
                }
            }
            Ok(out)
        })
    }
}

/// Live HTTP [`ShadowReplayHook`] adapter sending `POST` requests with [`ShadowReplayCase`]s
/// to a gateway `/v1/chat/completions` endpoint and verifying `X-Workflow-Scene` / `X-Active-Tier` headers.
#[derive(Clone)]
pub struct HttpShadowReplayHook {
    client: reqwest::Client,
    endpoint_url: String,
    bearer_token: Option<String>,
    redactor: Option<Arc<SecretRedactor>>,
}

impl std::fmt::Debug for HttpShadowReplayHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted_token = self.bearer_token.as_ref().map(|_| REDACTION_MARKER);
        f.debug_struct("HttpShadowReplayHook")
            .field("endpoint_url", &self.endpoint_url)
            .field("bearer_token", &redacted_token)
            .field("has_redactor", &self.redactor.is_some())
            .finish_non_exhaustive()
    }
}

impl HttpShadowReplayHook {
    #[must_use]
    pub fn new(endpoint_url: impl Into<String>, timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            endpoint_url: endpoint_url.into(),
            bearer_token: None,
            redactor: None,
        }
    }

    #[must_use]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self
    }

    #[must_use]
    pub fn with_redactor(mut self, redactor: Arc<SecretRedactor>) -> Self {
        self.redactor = Some(redactor);
        self
    }

    fn scrub(&self, text: &str) -> String {
        super::scrub_bearer_and_secrets(
            text,
            self.bearer_token.as_deref(),
            self.redactor.as_deref(),
        )
    }
}

impl ShadowReplayHook for HttpShadowReplayHook {
    fn replay_cases<'a>(
        &'a self,
        cases: &'a [ShadowReplayCase],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ShadowReplayResult>, BotError>> + Send + 'a>> {
        Box::pin(async move {
            let mut results = Vec::with_capacity(cases.len());
            for case in cases {
                let started = Instant::now();
                let body = serde_json::json!({
                    "model": case.candidate_model,
                    "messages": [{
                        "role": "user",
                        "content": case.prompt_summary,
                    }],
                    "stream": false
                });

                let mut req = self.client.post(&self.endpoint_url).json(&body);
                if let Some(scene) = case.expected_scene {
                    req = req.header("X-Workflow-Scene", scene.as_header_value());
                }
                if let Some(ref bearer) = self.bearer_token {
                    req = req.bearer_auth(bearer);
                }

                let send_res = req.send().await;
                let elapsed_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
                let latency_delta_ms = elapsed_ms.saturating_sub(case.baseline_latency_ms);

                match send_res {
                    Err(err) => {
                        results.push(ShadowReplayResult {
                            case_id: case.case_id.clone(),
                            passed: false,
                            baseline_passed: case.baseline_passed,
                            latency_delta_ms,
                            cost_delta_usd: 0.0,
                            failure_note: Some(
                                self.scrub(&format!("shadow replay transport error: {err}")),
                            ),
                        });
                    }
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        let actual_scene = resp
                            .headers()
                            .get("X-Workflow-Scene")
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned);
                        let actual_tier = resp
                            .headers()
                            .get("X-Active-Tier")
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned);
                        let _ = resp.bytes().await;

                        let mut mismatches = Vec::new();
                        if !(200..300).contains(&status) {
                            mismatches.push(format!("HTTP {status}"));
                        }
                        if let Some(exp_scene) = case.expected_scene {
                            let exp_str = exp_scene.as_header_value();
                            if actual_scene.as_deref() != Some(exp_str) {
                                mismatches.push(format!(
                                    "X-Workflow-Scene expected '{exp_str}', got {actual_scene:?}"
                                ));
                            }
                        }
                        if let Some(exp_tier) = case.expected_tier {
                            let exp_str = exp_tier.as_header_value();
                            if actual_tier.as_deref() != Some(exp_str) {
                                mismatches.push(format!(
                                    "X-Active-Tier expected '{exp_str}', got {actual_tier:?}"
                                ));
                            }
                        }

                        let failure_note =
                            (!mismatches.is_empty()).then(|| self.scrub(&mismatches.join("; ")));
                        results.push(ShadowReplayResult {
                            case_id: case.case_id.clone(),
                            passed: failure_note.is_none(),
                            baseline_passed: case.baseline_passed,
                            latency_delta_ms,
                            cost_delta_usd: 0.0,
                            failure_note,
                        });
                    }
                }
            }
            Ok(results)
        })
    }
}

/// Summarizes shadow replay outcomes while scrubbing all failure notes via `SecretRedactor`.
#[must_use]
pub fn summarize_shadow_replay(
    results: &[ShadowReplayResult],
    redactor: &SecretRedactor,
) -> ShadowReplaySummary {
    if results.is_empty() {
        return ShadowReplaySummary {
            total_cases: 0,
            passed_cases: 0,
            regressions: 0,
            pass_rate: 0.0,
            avg_latency_delta_ms: 0.0,
            total_cost_delta_usd: 0.0,
            scrubbed_notes: Vec::new(),
        };
    }

    let total_cases = results.len();
    let mut passed_cases = 0usize;
    let mut regressions = 0usize;
    let mut latency_sum: i128 = 0;
    let mut total_cost_delta_usd = 0.0_f64;
    let mut scrubbed_notes = Vec::new();

    for item in results {
        if item.passed {
            passed_cases += 1;
        }
        if item.baseline_passed && !item.passed {
            regressions += 1;
        }
        latency_sum += i128::from(item.latency_delta_ms);
        total_cost_delta_usd += item.cost_delta_usd;
        if let Some(ref note) = item.failure_note {
            let trimmed = note.trim();
            if !trimmed.is_empty() {
                scrubbed_notes.push(format!(
                    "{}: {}",
                    redactor.redact(&item.case_id),
                    redactor.redact(trimmed)
                ));
            }
        }
    }

    #[allow(clippy::cast_precision_loss)]
    let denom = total_cases as f64;
    #[allow(clippy::cast_precision_loss)]
    let pass_rate = (passed_cases as f64) / denom;
    #[allow(clippy::cast_precision_loss)]
    let avg_latency_delta_ms = (latency_sum as f64) / denom;

    ShadowReplaySummary {
        total_cases,
        passed_cases,
        regressions,
        pass_rate,
        avg_latency_delta_ms,
        total_cost_delta_usd,
        scrubbed_notes,
    }
}
