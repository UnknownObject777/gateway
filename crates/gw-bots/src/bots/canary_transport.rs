use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde::{Deserialize, Serialize};

use crate::error::BotError;

/// Default deterministic canary verification token expected in probe responses.
pub const DEFAULT_CANARY_TOKEN: &str = "GATEWAY_CANARY_OK";
/// Default deterministic canary prompt aligned with `BotsConfig.canary_prompt`.
pub const DEFAULT_CANARY_PROMPT: &str = "Reply with exact token: GATEWAY_CANARY_OK";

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
