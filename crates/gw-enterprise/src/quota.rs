use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gw_core::{ProjectClassification, WorkflowScene};
use serde::{Deserialize, Serialize};

use crate::error::EnterpriseError;

/// Rolling token and USD budget rule for `(role, classification, optional workflow_scene)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaRule {
    pub role: String,
    pub classification: ProjectClassification,
    #[serde(default, rename = "workflow_scene", alias = "scene")]
    pub scene: Option<WorkflowScene>,
    pub window_seconds: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
}

/// Single-shot post-completion usage record persisted by [`QuotaBackend::record_usage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaUsageEntry {
    pub role: String,
    pub classification: ProjectClassification,
    pub scene: WorkflowScene,
    pub actual_tokens: u64,
    pub actual_cost_usd: f64,
    pub now_ms: i64,
    pub retention_window_ms: i64,
}

/// Point-in-time usage snapshot for a configured [`QuotaRule`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaUsageStatus {
    pub role: String,
    pub classification: ProjectClassification,
    #[serde(default, rename = "workflow_scene", alias = "scene")]
    pub scene: Option<WorkflowScene>,
    pub window_seconds: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    pub used_tokens: u64,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
    pub used_cost_usd: f64,
}

pub type BoxQuotaFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, EnterpriseError>> + Send + 'a>>;

/// Pluggable persistence seam backing [`QuotaLedger`] (`SQLite`/in-memory and `Redis`).
pub trait QuotaBackend: Send + Sync {
    fn query_rolling_usage<'a>(
        &'a self,
        role: &'a str,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        cutoff_ms: i64,
    ) -> BoxQuotaFuture<'a, (u64, f64)>;

    fn record_usage(&self, entry: QuotaUsageEntry) -> BoxQuotaFuture<'_, ()>;
}

/// Decoupled single-shot 3D quota ledger (`(role, classification, workflow_scene)`).
#[derive(Clone)]
pub struct QuotaLedger {
    backend: Arc<dyn QuotaBackend>,
    rules: Arc<Vec<QuotaRule>>,
    max_window_ms: i64,
}

impl std::fmt::Debug for QuotaLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuotaLedger")
            .field("rules_count", &self.rules.len())
            .finish_non_exhaustive()
    }
}

impl QuotaLedger {
    pub fn new(
        backend: Arc<dyn QuotaBackend>,
        mut rules: Vec<QuotaRule>,
    ) -> Result<Self, EnterpriseError> {
        let mut max_window_secs = 0_u64;
        for rule in &mut rules {
            let trimmed_role = rule.role.trim();
            if trimmed_role.is_empty() {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule role must not be empty".to_string(),
                ));
            }
            if trimmed_role.len() != rule.role.len() {
                rule.role = trimmed_role.to_string();
            }
            if rule.window_seconds == 0 {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule window_seconds must be greater than 0".to_string(),
                ));
            }
            if rule.max_tokens.is_none() && rule.max_cost_usd.is_none() {
                return Err(EnterpriseError::InvalidConfig(
                    "quota rule must specify at least one of max_tokens or max_cost_usd"
                        .to_string(),
                ));
            }
            if let Some(max_cost) = rule.max_cost_usd {
                if !max_cost.is_finite() || max_cost < 0.0 {
                    return Err(EnterpriseError::InvalidConfig(
                        "quota rule max_cost_usd must be finite and non-negative".to_string(),
                    ));
                }
            }
            max_window_secs = max_window_secs.max(rule.window_seconds);
        }
        Ok(Self {
            backend,
            rules: Arc::new(rules),
            max_window_ms: window_seconds_to_ms(max_window_secs),
        })
    }

    #[must_use]
    pub fn rules(&self) -> &[QuotaRule] {
        &self.rules
    }

    /// Pre-dispatch dry budget check (invoked once per HTTP request; never mutates usage).
    pub async fn check_budget(
        &self,
        role: &str,
        classification: ProjectClassification,
        scene: WorkflowScene,
        estimated_prompt_tokens: u64,
        now_ms: i64,
    ) -> Result<(), EnterpriseError> {
        let trimmed_role = role.trim();
        for rule in self.rules.iter() {
            if !((rule.role == trimmed_role || rule.role == "*")
                && rule.classification == classification
                && (rule.scene.is_none() || rule.scene == Some(scene)))
            {
                continue;
            }

            let cutoff_ms = now_ms.saturating_sub(window_seconds_to_ms(rule.window_seconds));
            let (used_tokens, used_cost_usd) = self
                .backend
                .query_rolling_usage(&rule.role, classification, rule.scene, cutoff_ms)
                .await?;

            let tokens_exceeded = if let Some(max_tok) = rule.max_tokens {
                used_tokens >= max_tok
                    || used_tokens.saturating_add(estimated_prompt_tokens) > max_tok
            } else {
                false
            };
            let cost_exceeded = if let Some(max_cost) = rule.max_cost_usd {
                used_cost_usd >= max_cost
            } else {
                false
            };

            if tokens_exceeded || cost_exceeded {
                return Err(EnterpriseError::QuotaExceeded {
                    role: trimmed_role.to_string(),
                    classification,
                    scene: rule.scene,
                    window_seconds: rule.window_seconds,
                    used_tokens,
                    requested_tokens: estimated_prompt_tokens,
                    max_tokens: rule.max_tokens,
                    used_cost_usd,
                    max_cost_usd: rule.max_cost_usd,
                });
            }
        }
        Ok(())
    }

    /// Post-completion single-shot usage commit.
    pub async fn commit_usage(
        &self,
        role: &str,
        classification: ProjectClassification,
        scene: WorkflowScene,
        actual_tokens: u64,
        actual_cost_usd: f64,
        now_ms: i64,
    ) -> Result<(), EnterpriseError> {
        let trimmed_role = role.trim();
        if trimmed_role.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "cannot commit quota usage for empty role".to_string(),
            ));
        }
        let safe_cost = if actual_cost_usd.is_finite() && actual_cost_usd > 0.0 {
            actual_cost_usd
        } else {
            0.0
        };
        self.backend
            .record_usage(QuotaUsageEntry {
                role: trimmed_role.to_string(),
                classification,
                scene,
                actual_tokens,
                actual_cost_usd: safe_cost,
                now_ms,
                retention_window_ms: self.max_window_ms,
            })
            .await
    }

    /// Point-in-time rolling snapshot for all configured [`QuotaRule`]s.
    pub async fn snapshot(&self, now_ms: i64) -> Result<Vec<QuotaUsageStatus>, EnterpriseError> {
        let mut out = Vec::with_capacity(self.rules.len());
        for rule in self.rules.iter() {
            let cutoff_ms = now_ms.saturating_sub(window_seconds_to_ms(rule.window_seconds));
            let (used_tokens, used_cost_usd) = self
                .backend
                .query_rolling_usage(&rule.role, rule.classification, rule.scene, cutoff_ms)
                .await?;
            out.push(QuotaUsageStatus {
                role: rule.role.clone(),
                classification: rule.classification,
                scene: rule.scene,
                window_seconds: rule.window_seconds,
                max_tokens: rule.max_tokens,
                used_tokens,
                max_cost_usd: rule.max_cost_usd,
                used_cost_usd,
            });
        }
        Ok(out)
    }
}

fn window_seconds_to_ms(window_seconds: u64) -> i64 {
    i64::try_from(window_seconds)
        .unwrap_or(i64::MAX / 2_000)
        .saturating_mul(1_000)
}
