//! `Agentic-Gateway-Bench`: L3 Shadow Replay, `ChaosUpstreamSimulator`, and signature
//! experiments A/B/C driving the real in-process `gw-proxy` Axum router.

mod chaos_simulator;
mod error;
mod experiment_a;
mod experiment_a_fixtures;
mod experiment_b;
mod experiment_c;
mod experiment_c_upstream;
mod runner;
mod synthetic_dataset;
mod synthetic_templates;
mod triage_classifier;
mod triage_dataset;
mod triage_replay;
mod types;

pub use chaos_simulator::ChaosUpstreamSimulator;
pub use error::BenchError;
pub use experiment_a::run_experiment_a;
pub use experiment_b::run_experiment_b;
pub use experiment_c::run_experiment_c;
pub use runner::{run_bench, InProcessBenchRunner, MIN_L3_AGREEMENT_RATE, REQUIRED_EXP_C_ACCURACY};
pub use synthetic_dataset::synthetic_golden_dataset;
pub use triage_classifier::{TriageClassifier, TriageInference};
pub use triage_dataset::{load_l2_baseline_ratio, parse_triage_jsonl_str};
pub use triage_replay::run_triage_replay;
pub use types::{
    BenchConfig, BenchReport, BenchSuite, ExperimentAReport, ExperimentBReport, ExperimentCReport,
    GroundTruthTriageLabels, GuardSignal, ObservableTriageInput, RecommendedTier, SignalType,
    TriageRecordOutput, TriageReplayReport,
};

#[cfg(test)]
mod tests;
