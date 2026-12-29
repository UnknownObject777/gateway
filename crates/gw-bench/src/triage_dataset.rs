use std::path::{Path, PathBuf};

use gw_core::{HarnessPolicy, ProjectClassification, WorkflowScene};
use serde::Deserialize;
use serde_json::Value;

use crate::error::BenchError;
use crate::synthetic_dataset::synthetic_golden_dataset;
use crate::types::{
    GroundTruthTriageLabels, GuardSignal, ObservableTriageInput, RecommendedTier, SignalType,
};

const DEFAULT_REVIEW_DATASET: &str = "data/flywheel/sample_100_review.jsonl";
const DEFAULT_FULL_DATASET: &str = "data/flywheel/triage_dataset.jsonl";
const DEFAULT_L2_BASELINE: &str = "data/flywheel/proxy_baseline.json";

#[derive(Debug, Deserialize)]
struct RawJsonlRow {
    id: String,
    text_excerpt: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    raw_char_len: Option<usize>,
    #[serde(default)]
    secret_hits: Option<u64>,
    #[serde(default)]
    session_classification_hint: Option<ProjectClassification>,
    signal_type: SignalType,
    classification: ProjectClassification,
    workflow_scene: WorkflowScene,
    harness_lock: HarnessPolicy,
    recommended_tier: RecommendedTier,
    #[serde(default)]
    guard_signals: Vec<GuardSignal>,
    #[serde(default)]
    human_label_scene: Option<String>,
    #[serde(default)]
    human_label_tier: Option<String>,
}

/// Parses JSONL triage records into type-separated `(ObservableTriageInput, GroundTruthTriageLabels)`.
pub(crate) fn parse_triage_jsonl_str(
    raw_jsonl: &str,
    source_label: &str,
) -> Result<Vec<(ObservableTriageInput, GroundTruthTriageLabels)>, BenchError> {
    let mut records = Vec::new();
    for (idx, raw_line) in raw_jsonl.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: RawJsonlRow =
            serde_json::from_str(trimmed).map_err(|err| BenchError::DatasetParse {
                path: source_label.to_string(),
                line: line_no,
                message: err.to_string(),
            })?;

        let human_label_scene =
            match row
                .human_label_scene
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => None,
                Some(s) => Some(WorkflowScene::parse_header(s).map_err(|err| {
                    BenchError::DatasetParse {
                        path: source_label.to_string(),
                        line: line_no,
                        message: err.to_string(),
                    }
                })?),
            };
        let human_label_tier = match row
            .human_label_tier
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(s) => {
                Some(
                    RecommendedTier::parse_str(s).map_err(|err| BenchError::DatasetParse {
                        path: source_label.to_string(),
                        line: line_no,
                        message: err.to_string(),
                    })?,
                )
            }
        };

        let observable = ObservableTriageInput {
            id: row.id,
            text_excerpt: row.text_excerpt,
            title: row.title,
            workspace: row.workspace,
            raw_char_len: row.raw_char_len,
            secret_hits: row.secret_hits,
            session_classification_hint: row
                .session_classification_hint
                .or(Some(row.classification)),
        };
        let labels = GroundTruthTriageLabels {
            signal_type: row.signal_type,
            classification: row.classification,
            workflow_scene: row.workflow_scene,
            harness_lock: row.harness_lock,
            recommended_tier: row.recommended_tier,
            guard_signals: row.guard_signals,
            human_label_scene,
            human_label_tier,
        };
        records.push((observable, labels));
    }

    if records.is_empty() {
        return Err(BenchError::DatasetParse {
            path: source_label.to_string(),
            line: 1,
            message: "dataset contained zero triage records".to_string(),
        });
    }
    Ok(records)
}

pub(crate) fn load_triage_dataset(
    explicit_path: Option<&Path>,
) -> Result<
    (
        String,
        Vec<(ObservableTriageInput, GroundTruthTriageLabels)>,
    ),
    BenchError,
> {
    if let Some(path) = explicit_path {
        let label = path.display().to_string();
        let raw = std::fs::read_to_string(path).map_err(|err| BenchError::DatasetIo {
            path: label.clone(),
            message: err.to_string(),
        })?;
        let parsed = parse_triage_jsonl_str(&raw, &label)?;
        return Ok((label, parsed));
    }

    for candidate in [DEFAULT_REVIEW_DATASET, DEFAULT_FULL_DATASET] {
        let candidate_path = Path::new(candidate);
        if candidate_path.is_file() {
            let raw =
                std::fs::read_to_string(candidate_path).map_err(|err| BenchError::DatasetIo {
                    path: candidate.to_string(),
                    message: err.to_string(),
                })?;
            let parsed = parse_triage_jsonl_str(&raw, candidate)?;
            return Ok((candidate.to_string(), parsed));
        }
    }

    Ok((
        "builtin:synthetic_golden_100".to_string(),
        synthetic_golden_dataset(),
    ))
}

/// Loads optional L2 `tokens.prefix_cache_hit_ratio` from `proxy_baseline.json` (`agentic-gateway-bench.md` §2.4).
#[must_use]
pub(crate) fn load_l2_baseline_ratio(explicit_path: Option<&Path>) -> (bool, f64) {
    let default_path = PathBuf::from(DEFAULT_L2_BASELINE);
    let target = explicit_path.unwrap_or(&default_path);
    let Ok(raw) = std::fs::read_to_string(target) else {
        return (false, 0.0);
    };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
        return (false, 0.0);
    };
    let Some(ratio) = doc
        .get("tokens")
        .and_then(|t| t.get("prefix_cache_hit_ratio"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
    else {
        return (false, 0.0);
    };
    (true, ratio)
}
