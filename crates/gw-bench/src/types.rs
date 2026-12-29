use std::fmt;
use std::path::PathBuf;

use gw_core::{ActiveTier, HarnessPolicy, ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};

use crate::error::BenchError;

/// Selectable `Agentic-Gateway-Bench` suite identifier (`agentic-gateway-bench.md` §3–§4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BenchSuite {
    #[default]
    #[serde(rename = "all")]
    All,
    #[serde(rename = "triage")]
    Triage,
    #[serde(rename = "exp-a")]
    ExpA,
    #[serde(rename = "exp-b")]
    ExpB,
    #[serde(rename = "exp-c")]
    ExpC,
}

impl BenchSuite {
    /// Parses a canonical suite identifier Fail-Closed.
    pub fn parse_str(raw: &str) -> Result<Self, BenchError> {
        match raw.trim() {
            "all" => Ok(Self::All),
            "triage" => Ok(Self::Triage),
            "exp-a" => Ok(Self::ExpA),
            "exp-b" => Ok(Self::ExpB),
            "exp-c" => Ok(Self::ExpC),
            other => Err(BenchError::InvalidSuite(other.to_string())),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Triage => "triage",
            Self::ExpA => "exp-a",
            Self::ExpB => "exp-b",
            Self::ExpC => "exp-c",
        }
    }
}

impl fmt::Display for BenchSuite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Execution parameters for [`crate::run_bench`].
#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub suite: BenchSuite,
    pub concurrency: usize,
    pub triage_timeout_ms: u64,
    pub simulated_triage_delay_ms: u64,
    pub dataset_path: Option<PathBuf>,
    pub l2_baseline_path: Option<PathBuf>,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            suite: BenchSuite::All,
            concurrency: 64,
            triage_timeout_ms: 50,
            simulated_triage_delay_ms: 0,
            dataset_path: None,
            l2_baseline_path: None,
        }
    }
}

/// L2/L3 signal category in [`TriageRecordOutput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalType {
    HumanTurn,
    SubagentTurn,
    AutomationCron,
    DaemonNoise,
}

impl SignalType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HumanTurn => "human_turn",
            Self::SubagentTurn => "subagent_turn",
            Self::AutomationCron => "automation_cron",
            Self::DaemonNoise => "daemon_noise",
        }
    }
}

/// Projected L3 `recommended_tier` value (`agentic-gateway-bench.md` §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendedTier {
    FlagshipMinimal,
    FlashGuided,
    PrivateElastic,
}

impl RecommendedTier {
    pub fn parse_str(raw: &str) -> Result<Self, BenchError> {
        match raw.trim() {
            "flagship_minimal" => Ok(Self::FlagshipMinimal),
            "flash_guided" => Ok(Self::FlashGuided),
            "private_elastic" => Ok(Self::PrivateElastic),
            other => Err(BenchError::InvalidConfig(format!(
                "unknown recommended_tier `{other}`"
            ))),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FlagshipMinimal => "flagship_minimal",
            Self::FlashGuided => "flash_guided",
            Self::PrivateElastic => "private_elastic",
        }
    }

    /// Deterministic L3 projection from `(effective_classification, active_tier, selected_route_trust)`.
    #[must_use]
    pub const fn project_from_route(
        effective_classification: ProjectClassification,
        active_tier: ActiveTier,
        selected_route_trust: RouteTrustLevel,
    ) -> Self {
        if matches!(
            effective_classification,
            ProjectClassification::InternalL2 | ProjectClassification::SecretL3
        ) && matches!(
            selected_route_trust,
            RouteTrustLevel::Verified3rd | RouteTrustLevel::IntranetPrivate
        ) {
            Self::PrivateElastic
        } else {
            match active_tier {
                ActiveTier::FlagshipMinimal => Self::FlagshipMinimal,
                ActiveTier::FlashGuided => Self::FlashGuided,
            }
        }
    }
}

/// Runtime guard candidate signal in [`TriageRecordOutput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardSignal {
    FoldableLog,
    ThrashingOrPushback,
    SecretHit,
    SkillCandidate,
}

impl GuardSignal {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FoldableLog => "foldable_log",
            Self::ThrashingOrPushback => "thrashing_or_pushback",
            Self::SecretHit => "secret_hit",
            Self::SkillCandidate => "skill_candidate",
        }
    }
}

/// Strictly ground-truth-blind observable input passed to [`crate::TriageClassifier`].
///
/// Contains ZERO ground-truth triage fields (`signal_type`, `workflow_scene`, `harness_lock`,
/// `recommended_tier`, `guard_signals`, `human_label_scene`, `human_label_tier`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservableTriageInput {
    pub id: String,
    pub text_excerpt: String,
    pub title: Option<String>,
    pub workspace: Option<String>,
    pub raw_char_len: Option<usize>,
    pub secret_hits: Option<u64>,
    pub session_classification_hint: Option<ProjectClassification>,
}

/// Ground-truth triage labels held exclusively by the replay evaluator (never visible to [`crate::TriageClassifier`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundTruthTriageLabels {
    pub signal_type: SignalType,
    pub classification: ProjectClassification,
    pub workflow_scene: WorkflowScene,
    pub harness_lock: HarnessPolicy,
    pub recommended_tier: RecommendedTier,
    #[serde(default)]
    pub guard_signals: Vec<GuardSignal>,
    #[serde(default)]
    pub human_label_scene: Option<WorkflowScene>,
    #[serde(default)]
    pub human_label_tier: Option<RecommendedTier>,
}

impl GroundTruthTriageLabels {
    #[must_use]
    pub const fn effective_scene(&self) -> WorkflowScene {
        match self.human_label_scene {
            Some(scene) => scene,
            None => self.workflow_scene,
        }
    }

    #[must_use]
    pub const fn effective_tier(&self) -> RecommendedTier {
        match self.human_label_tier {
            Some(tier) => tier,
            None => self.recommended_tier,
        }
    }
}

/// Canonical 6-field L3 triage output record (`agentic-gateway-bench.md` §2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageRecordOutput {
    pub id: String,
    pub signal_type: SignalType,
    pub classification: ProjectClassification,
    pub workflow_scene: WorkflowScene,
    pub harness_lock: HarnessPolicy,
    pub recommended_tier: RecommendedTier,
    pub guard_signals: Vec<GuardSignal>,
}

impl TriageRecordOutput {
    pub fn scrub(&mut self, redactor: &SecretRedactor) {
        self.id = redactor.redact(&self.id);
    }
}

/// L3 `triage_replay` suite metrics (`agentic-gateway-bench.md` §2–§3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriageReplayReport {
    pub dataset_source: String,
    pub total_samples: usize,
    pub structured_success_rate: f64,
    pub fail_open_count: u64,
    pub scene_agreement_rate: f64,
    pub tier_agreement_rate: f64,
    pub foldable_log_ratio: f64,
    pub flash_offload_ratio: f64,
    pub prefix_cache_hit_rate: f64,
    pub l2_baseline_present: bool,
    pub prefix_cache_hit_rate_delta_vs_l2: f64,
    pub samples: Vec<TriageRecordOutput>,
}

/// Experiment A (Exoskeleton Gain Control) metrics (`agentic-gateway-bench.md` §3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentAReport {
    pub tasks_total: usize,
    pub direct_completion_rate: f64,
    pub gateway_completion_rate: f64,
    pub valid_tool_call_rate: f64,
    pub prefix_cache_hit_rate: f64,
    pub direct_cost_usd: f64,
    pub gateway_cost_usd: f64,
    pub total_cost_usd_delta: f64,
}

/// Experiment B (Multi-Track Chaos Resilience & HIR) metrics (`agentic-gateway-bench.md` §3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentBReport {
    pub tasks_total: usize,
    pub direct_auto_completion_rate: f64,
    pub gateway_auto_completion_rate: f64,
    pub direct_hir_per_10_tasks: f64,
    pub gateway_hir_per_10_tasks: f64,
    pub malformed_sse_recovered_count: u64,
    pub failover_recoveries: u64,
    pub spot_escalation_recoveries: u64,
}

/// Experiment C (High-Concurrency Classification & Reversible Pseudonymization Stress) metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentCReport {
    pub concurrency: usize,
    pub total_requests: usize,
    pub p50_overhead_ms: f64,
    pub p95_overhead_ms: f64,
    pub p99_overhead_ms: f64,
    pub requests_per_sec: f64,
    pub untrusted_relay_interception_accuracy: f64,
    pub pseudonym_restoration_accuracy: f64,
}

/// Top-level `Agentic-Gateway-Bench` report returned by [`crate::run_bench`] and `/api/bench/*`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchReport {
    pub suite: String,
    pub passed: bool,
    pub failures: Vec<String>,
    pub generated_at_ms: i64,
    pub headline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triage_replay: Option<TriageReplayReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_a: Option<ExperimentAReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_b: Option<ExperimentBReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_c: Option<ExperimentCReport>,
}

impl BenchReport {
    pub fn scrub(&mut self, redactor: &SecretRedactor) {
        self.suite = redactor.redact(&self.suite);
        self.headline = redactor.redact(&self.headline);
        for item in &mut self.failures {
            *item = redactor.redact(item);
        }
        if let Some(ref mut tr) = self.triage_replay {
            tr.dataset_source = redactor.redact(&tr.dataset_source);
            for sample in &mut tr.samples {
                sample.scrub(redactor);
            }
        }
    }
}
