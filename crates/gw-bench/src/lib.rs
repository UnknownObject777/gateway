//! `Agentic-Gateway-Bench`: L3 Shadow Replay, `ChaosUpstreamSimulator`, and signature
//! experiments A/B/C driving the real in-process `gw-proxy` Axum router.

mod bench_helpers;
mod chaos_simulator;
mod error;
mod experiment_a;
mod experiment_a_fixtures;
mod experiment_b;
mod experiment_c;
mod experiment_c_upstream;
mod runner;
mod sse_client;
mod synthetic_dataset;
mod synthetic_templates;
mod triage_classifier;
mod triage_dataset;
mod triage_replay;
mod triage_replay_upstream;
mod types;

pub use chaos_simulator::ChaosUpstreamSimulator;
pub use error::BenchError;
pub use runner::{run_bench, InProcessBenchRunner};
pub use synthetic_dataset::synthetic_golden_dataset;
pub use triage_classifier::{TriageClassifier, TriageInference};
pub use types::{
    BenchConfig, BenchReport, BenchSuite, ExperimentAReport, ExperimentBReport, ExperimentCReport,
    GroundTruthTriageLabels, GuardSignal, ObservableTriageInput, RecommendedTier, SignalType,
    TriageRecordOutput, TriageReplayReport,
};

#[cfg(test)]
mod tests;
