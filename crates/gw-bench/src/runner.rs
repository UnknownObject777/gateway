use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use gw_proxy::{BenchHookError, BenchRunnerHook};
use gw_vault::SecretRedactor;
use serde_json::Value;

use crate::error::BenchError;
use crate::experiment_a::run_experiment_a;
use crate::experiment_b::run_experiment_b;
use crate::experiment_c::run_experiment_c;
use crate::triage_replay::run_triage_replay;
use crate::types::{
    BenchConfig, BenchReport, BenchSuite, ExperimentAReport, ExperimentBReport, ExperimentCReport,
    TriageReplayReport,
};

pub(crate) const MIN_L3_AGREEMENT_RATE: f64 = 0.90;
pub(crate) const REQUIRED_EXP_C_ACCURACY: f64 = 1.0;

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Runs the selected [`BenchSuite`] against in-process `gw-proxy` pipelines, enforces L3/L4 hard
/// acceptance thresholds, and scrubs all output strings through [`SecretRedactor`].
pub async fn run_bench(
    config: &BenchConfig,
    redactor: &Arc<SecretRedactor>,
) -> Result<BenchReport, BenchError> {
    if config.concurrency == 0 {
        return Err(BenchError::InvalidConfig(
            "concurrency must be >= 1".to_string(),
        ));
    }

    let run_all = config.suite == BenchSuite::All;
    let triage_replay = if run_all || config.suite == BenchSuite::Triage {
        Some(run_triage_replay(config, redactor).await?)
    } else {
        None
    };

    let experiment_a = if run_all || config.suite == BenchSuite::ExpA {
        Some(run_experiment_a().await?)
    } else {
        None
    };

    let experiment_b = if run_all || config.suite == BenchSuite::ExpB {
        Some(run_experiment_b().await?)
    } else {
        None
    };

    let experiment_c = if run_all || config.suite == BenchSuite::ExpC {
        Some(run_experiment_c(config.concurrency).await?)
    } else {
        None
    };

    let (failures, summary_parts) = evaluate_suite_thresholds(
        triage_replay.as_ref(),
        experiment_a.as_ref(),
        experiment_b.as_ref(),
        experiment_c.as_ref(),
    );

    let passed = failures.is_empty();
    let status_word = if passed { "PASSED" } else { "FAILED" };
    let headline = format!(
        "Agentic-Gateway-Bench [{}] {}: {}",
        config.suite.as_str(),
        status_word,
        summary_parts.join(" | ")
    );

    let mut report = BenchReport {
        suite: config.suite.as_str().to_string(),
        passed,
        failures,
        generated_at_ms: current_epoch_ms(),
        headline,
        triage_replay,
        experiment_a,
        experiment_b,
        experiment_c,
    };
    report.scrub(redactor);
    Ok(report)
}

fn evaluate_suite_thresholds(
    triage_replay: Option<&TriageReplayReport>,
    experiment_a: Option<&ExperimentAReport>,
    experiment_b: Option<&ExperimentBReport>,
    experiment_c: Option<&ExperimentCReport>,
) -> (Vec<String>, Vec<String>) {
    let mut failures = Vec::new();
    let mut summary_parts = Vec::new();

    if let Some(tr) = triage_replay {
        if (tr.structured_success_rate - 1.0).abs() > 1e-6 {
            failures.push(format!(
                "L3 structured_success_rate {:.4} < 1.0000",
                tr.structured_success_rate
            ));
        }
        if tr.scene_agreement_rate < MIN_L3_AGREEMENT_RATE {
            failures.push(format!(
                "L3 scene_agreement_rate {:.4} < {:.2}",
                tr.scene_agreement_rate, MIN_L3_AGREEMENT_RATE
            ));
        }
        if tr.tier_agreement_rate < MIN_L3_AGREEMENT_RATE {
            failures.push(format!(
                "L3 tier_agreement_rate {:.4} < {:.2}",
                tr.tier_agreement_rate, MIN_L3_AGREEMENT_RATE
            ));
        }
        summary_parts.push(format!(
            "L3 scene={:.1}% tier={:.1}%",
            tr.scene_agreement_rate * 100.0,
            tr.tier_agreement_rate * 100.0
        ));
    }

    if let Some(ea) = experiment_a {
        if ea.gateway_completion_rate <= ea.direct_completion_rate {
            failures.push(format!(
                "Exp-A gateway_completion_rate {:.4} <= direct_completion_rate {:.4}",
                ea.gateway_completion_rate, ea.direct_completion_rate
            ));
        }
        if ea.prefix_cache_hit_rate <= 0.0 {
            failures.push("Exp-A prefix_cache_hit_rate must be > 0.0".to_string());
        }
        summary_parts.push(format!(
            "Exp-A {:.1}%->{:.1}%",
            ea.direct_completion_rate * 100.0,
            ea.gateway_completion_rate * 100.0
        ));
    }

    if let Some(eb) = experiment_b {
        if eb.gateway_auto_completion_rate <= eb.direct_auto_completion_rate {
            failures.push(format!(
                "Exp-B gateway_auto_completion_rate {:.4} <= direct_auto_completion_rate {:.4}",
                eb.gateway_auto_completion_rate, eb.direct_auto_completion_rate
            ));
        }
        if eb.gateway_hir_per_10_tasks >= eb.direct_hir_per_10_tasks {
            failures.push(format!(
                "Exp-B gateway_hir_per_10_tasks {:.2} >= direct_hir_per_10_tasks {:.2}",
                eb.gateway_hir_per_10_tasks, eb.direct_hir_per_10_tasks
            ));
        }
        summary_parts.push(format!(
            "Exp-B HIR {:.1}->{:.1}/10",
            eb.direct_hir_per_10_tasks, eb.gateway_hir_per_10_tasks
        ));
    }

    if let Some(ec) = experiment_c {
        if (ec.untrusted_relay_interception_accuracy - REQUIRED_EXP_C_ACCURACY).abs() > 1e-6 {
            failures.push(format!(
                "Exp-C untrusted_relay_interception_accuracy {:.4} != 1.0000",
                ec.untrusted_relay_interception_accuracy
            ));
        }
        if (ec.pseudonym_restoration_accuracy - REQUIRED_EXP_C_ACCURACY).abs() > 1e-6 {
            failures.push(format!(
                "Exp-C pseudonym_restoration_accuracy {:.4} != 1.0000",
                ec.pseudonym_restoration_accuracy
            ));
        }
        summary_parts.push(format!(
            "Exp-C block={:.1}% restore={:.1}% p95={:.2}ms",
            ec.untrusted_relay_interception_accuracy * 100.0,
            ec.pseudonym_restoration_accuracy * 100.0,
            ec.p95_overhead_ms
        ));
    }

    (failures, summary_parts)
}

/// Thread-safe [`BenchRunnerHook`] adapter attached to `gw serve` backing
/// `GET /api/bench/latest` and `POST /api/bench/run`.
pub struct InProcessBenchRunner {
    redactor: Arc<SecretRedactor>,
    latest: RwLock<Option<Value>>,
    default_concurrency: usize,
}

impl std::fmt::Debug for InProcessBenchRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InProcessBenchRunner")
            .field("default_concurrency", &self.default_concurrency)
            .finish_non_exhaustive()
    }
}

impl InProcessBenchRunner {
    #[must_use]
    pub fn new(redactor: Arc<SecretRedactor>) -> Self {
        Self {
            redactor,
            latest: RwLock::new(None),
            default_concurrency: 64,
        }
    }

    #[must_use]
    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.default_concurrency = concurrency.max(4);
        self
    }
}

impl BenchRunnerHook for InProcessBenchRunner {
    fn latest_report(&self) -> Option<Value> {
        self.latest.read().ok().and_then(|g| g.clone())
    }

    fn run_suite(
        &self,
        suite: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, BenchHookError>> + Send + '_>> {
        Box::pin(async move {
            let parsed_suite = match suite.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => BenchSuite::All,
                Some(raw) => BenchSuite::parse_str(raw).map_err(|err| {
                    BenchHookError::InvalidSuite(self.redactor.redact(&err.to_string()))
                })?,
            };
            let cfg = BenchConfig {
                suite: parsed_suite,
                concurrency: self.default_concurrency,
                ..BenchConfig::default()
            };
            let report = run_bench(&cfg, &self.redactor)
                .await
                .map_err(|err| BenchHookError::Execution(self.redactor.redact(&err.to_string())))?;
            let val = serde_json::to_value(&report)
                .map_err(|err| BenchHookError::Execution(self.redactor.redact(&err.to_string())))?;
            if let Ok(mut guard) = self.latest.write() {
                *guard = Some(val.clone());
            }
            Ok(val)
        })
    }
}
