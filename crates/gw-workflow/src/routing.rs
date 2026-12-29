use serde::{Deserialize, Serialize};

use crate::error::KanbanError;

const PROVIDER_PREFIXES: &[&str] = &["nvidia_nim", "openrouter"];

/// Eligible model candidate for heterogeneous `review` routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeterogeneousCandidate {
    pub model_id: String,
    pub family: String,
    pub track_id: String,
    pub priority: u32,
}

impl HeterogeneousCandidate {
    /// Builds a candidate while inferring `family` via [`extract_model_family`] when `family` is omitted.
    #[must_use]
    pub fn from_model(
        model_id: impl Into<String>,
        track_id: impl Into<String>,
        priority: u32,
    ) -> Self {
        let model_id = model_id.into();
        let family = extract_model_family(&model_id);
        Self {
            model_id,
            family,
            track_id: track_id.into(),
            priority,
        }
    }
}

/// Extracts a normalized model family identifier (e.g., `"qwen"`, `"deepseek"`, `"mistral"`)
/// from provider/org-prefixed model IDs (`SPEC.md` §3.2).
#[must_use]
pub fn extract_model_family(model_id: &str) -> String {
    let lower = model_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "unknown".to_string();
    }

    let mut segments: Vec<&str> = lower.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return "unknown".to_string();
    }

    while segments.len() > 1 && PROVIDER_PREFIXES.contains(&segments[0]) {
        segments.remove(0);
    }

    let (org, model_part) = if segments.len() >= 2 {
        (Some(segments[0]), segments[segments.len() - 1])
    } else {
        (None, segments[0])
    };

    let clean_model = model_part.split(':').next().unwrap_or(model_part).trim();

    if let Some(known) = match_known_family(clean_model) {
        return known.to_string();
    }

    if let Some(token) = clean_model.split('-').find(|s| !s.is_empty()) {
        return token.to_string();
    }

    if let Some(org_name) = org {
        if let Some(known) = match_known_family(org_name) {
            return known.to_string();
        }
        return org_name.to_string();
    }

    "unknown".to_string()
}

fn match_known_family(name: &str) -> Option<&'static str> {
    if name.starts_with("qwen") {
        Some("qwen")
    } else if name.starts_with("deepseek") {
        Some("deepseek")
    } else if name.starts_with("llama") {
        Some("llama")
    } else if name.starts_with("mistral")
        || name.starts_with("mixtral")
        || name.starts_with("codestral")
    {
        Some("mistral")
    } else if name.starts_with("nemotron") {
        Some("nemotron")
    } else if name.starts_with("claude") {
        Some("claude")
    } else if name.starts_with("gemini") {
        Some("gemini")
    } else if name.starts_with("gpt") {
        Some("gpt")
    } else if name.starts_with("gemma") {
        Some("gemma")
    } else if name.starts_with("kimi") {
        Some("kimi")
    } else if name.starts_with("minimax") {
        Some("minimax")
    } else if name.starts_with("glm") {
        Some("glm")
    } else if name.starts_with("step") {
        Some("step")
    } else {
        None
    }
}

/// Selects the highest-priority (lowest `priority` number) candidate whose model family differs
/// from `origin_family`, failing closed with [`KanbanError::HeterogeneousReviewUnavailable`].
pub fn select_heterogeneous_candidate<'a>(
    origin_family: &str,
    candidates: &'a [HeterogeneousCandidate],
) -> Result<&'a HeterogeneousCandidate, KanbanError> {
    let origin_norm = origin_family.trim().to_ascii_lowercase();
    if origin_norm.is_empty() {
        return Err(KanbanError::InvalidInput(
            "origin_family must not be empty".to_string(),
        ));
    }

    candidates
        .iter()
        .filter(|candidate| {
            let fam = if candidate.family.trim().is_empty() {
                extract_model_family(&candidate.model_id)
            } else {
                candidate.family.trim().to_ascii_lowercase()
            };
            !fam.is_empty() && fam != origin_norm
        })
        .min_by_key(|candidate| candidate.priority)
        .ok_or(KanbanError::HeterogeneousReviewUnavailable {
            origin_family: origin_norm,
        })
}

/// Convenience wrapper accepting either a raw origin model ID or family name and returning a cloned candidate.
pub fn select_heterogeneous_model(
    origin_model_or_family: &str,
    candidates: &[HeterogeneousCandidate],
) -> Result<HeterogeneousCandidate, KanbanError> {
    let trimmed = origin_model_or_family.trim();
    if trimmed.is_empty() {
        return Err(KanbanError::InvalidInput(
            "origin_model_or_family must not be empty".to_string(),
        ));
    }
    let origin_family = if trimmed.contains('/') || trimmed.contains(':') || trimmed.contains('-') {
        extract_model_family(trimmed)
    } else {
        trimmed.to_ascii_lowercase()
    };
    select_heterogeneous_candidate(&origin_family, candidates).cloned()
}
