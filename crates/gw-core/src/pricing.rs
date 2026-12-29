use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{ModelAliasConfig, ModelOverrideConfig};
use crate::error::CoreError;
use crate::ir::UsageIr;

const EMBEDDED_PRICING_JSON: &str = include_str!("../../../configs/model_prices_trimmed.json");

/// Raw metadata entry from `configs/model_prices_trimmed.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelPriceEntry {
    #[serde(default)]
    pub litellm_provider: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub input_cost_per_token: Option<f64>,
    #[serde(default)]
    pub output_cost_per_token: Option<f64>,
    #[serde(default)]
    pub cache_read_input_token_cost: Option<f64>,
    #[serde(default)]
    pub output_cost_per_reasoning_token: Option<f64>,
    #[serde(default)]
    pub supports_function_calling: Option<bool>,
    #[serde(default)]
    pub supports_reasoning: Option<bool>,
    #[serde(default)]
    pub supports_prompt_caching: Option<bool>,
    #[serde(default)]
    pub supports_logprobs: Option<bool>,
}

/// Merged pricing and capability metadata resolved across the 4-tier hierarchy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedModelPricing {
    pub model_id: String,
    pub matched_key: Option<String>,
    /// Highest tier that contributed metadata (`1` = `gateway.yaml` override, `2` = exact provider key, `3` = canonical slug fallback, `4` = unknown).
    pub resolution_tier: u8,
    pub unpriced: bool,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_cost_per_token: Option<f64>,
    pub output_cost_per_token: Option<f64>,
    pub cache_read_input_token_cost: Option<f64>,
    pub output_cost_per_reasoning_token: Option<f64>,
    pub supports_function_calling: Option<bool>,
    pub supports_reasoning: Option<bool>,
    pub supports_prompt_caching: Option<bool>,
    pub supports_logprobs: Option<bool>,
}

/// Deterministic request cost and savings breakdown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CostEstimate {
    pub estimated_cost_usd: f64,
    pub estimated_savings_usd: f64,
    pub cache_savings_usd: f64,
    pub baseline_delta_usd: f64,
    pub unpriced: bool,
}

/// 4-tier LiteLLM-compatible model pricing and capability catalog.
#[derive(Debug, Clone, Default)]
pub struct ModelPricingCatalog {
    entries: BTreeMap<String, ModelPriceEntry>,
    lowercase_index: HashMap<String, String>,
}

impl ModelPricingCatalog {
    /// Parses the embedded `configs/model_prices_trimmed.json` catalog.
    pub fn from_embedded() -> Result<Self, CoreError> {
        Self::from_json_str(EMBEDDED_PRICING_JSON)
    }

    /// Loads a trimmed pricing catalog from disk.
    pub fn from_file(path: &Path) -> Result<Self, CoreError> {
        let raw = std::fs::read_to_string(path).map_err(|err| {
            CoreError::Pricing(format!(
                "failed to read pricing catalog '{}': {err}",
                path.display()
            ))
        })?;
        Self::from_json_str(&raw)
    }

    /// Loads from `path` if present on disk, otherwise falls back to the embedded catalog.
    pub fn load_or_embedded(path: Option<&Path>) -> Result<Self, CoreError> {
        if let Some(p) = path {
            if p.exists() {
                return Self::from_file(p);
            }
            tracing::warn!(
                pricing_catalog_path = %p.display(),
                "pricing catalog file not found on disk; falling back to embedded trimmed catalog"
            );
        }
        Self::from_embedded()
    }

    /// Parses a JSON string mapping model keys to [`ModelPriceEntry`].
    pub fn from_json_str(raw: &str) -> Result<Self, CoreError> {
        let entries: BTreeMap<String, ModelPriceEntry> = serde_json::from_str(raw)
            .map_err(|err| CoreError::Pricing(format!("invalid pricing catalog JSON: {err}")))?;
        let lowercase_index = entries
            .keys()
            .map(|k| (k.to_ascii_lowercase(), k.clone()))
            .collect();
        Ok(Self {
            entries,
            lowercase_index,
        })
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Resolves pricing and capability fields using the 4-tier lookup priority:
    /// 1. Explicit `gateway.yaml` (`model_aliases` / `models`) override
    /// 2. Exact `<track_provider>/<model_id>` catalog key (case-insensitive fallback)
    /// 3. Canonical `<org>/<model>` slug fallback (`openrouter/<org>/<model>` or `<model>`)
    /// 4. `None` (`unpriced = true`) when unknown
    #[must_use]
    pub fn resolve(
        &self,
        model_id: &str,
        track_provider: Option<&str>,
        aliases: &BTreeMap<String, ModelAliasConfig>,
        model_overrides: &BTreeMap<String, ModelOverrideConfig>,
    ) -> ResolvedModelPricing {
        let mut resolved = ResolvedModelPricing {
            model_id: model_id.to_string(),
            matched_key: None,
            resolution_tier: 4,
            unpriced: true,
            context_window: None,
            max_output_tokens: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            cache_read_input_token_cost: None,
            output_cost_per_reasoning_token: None,
            supports_function_calling: None,
            supports_reasoning: None,
            supports_prompt_caching: None,
            supports_logprobs: None,
        };

        // Tier 1: Explicit gateway.yaml overrides (alias + per-model override table).
        let mut effective_model = model_id;
        let mut tier1_contributed = false;

        if let Some(alias_cfg) = aliases.get(model_id) {
            effective_model = alias_cfg.upstream_model.as_str();
            tier1_contributed |= apply_alias_override(&mut resolved, alias_cfg);
        }
        if let Some(ov) = model_overrides.get(model_id) {
            tier1_contributed |= apply_model_override(&mut resolved, ov);
        }
        if effective_model != model_id {
            if let Some(ov) = model_overrides.get(effective_model) {
                tier1_contributed |= apply_model_override(&mut resolved, ov);
            }
        }
        if let Some(prov) = track_provider {
            let qualified = format!("{prov}/{effective_model}");
            if let Some(ov) = model_overrides.get(&qualified) {
                tier1_contributed |= apply_model_override(&mut resolved, ov);
            }
        }

        // Tier 2: Exact provider-prefixed catalog key.
        let mut tier2_matched = false;
        if let Some(prov) = track_provider {
            let prefix = format!("{prov}/");
            let candidate = if effective_model.starts_with(&prefix) {
                effective_model.to_string()
            } else {
                format!("{prov}/{effective_model}")
            };
            if let Some((key, entry)) = self.lookup_key(&candidate) {
                tier2_matched = true;
                resolved.matched_key.get_or_insert_with(|| key.to_string());
                merge_catalog_entry(&mut resolved, entry);
            }
        } else if let Some((key, entry)) = self.lookup_key(effective_model) {
            tier2_matched = true;
            resolved.matched_key.get_or_insert_with(|| key.to_string());
            merge_catalog_entry(&mut resolved, entry);
        }

        // Tier 3: Canonical <org>/<model> slug fallback when pricing or context fields remain missing.
        let mut tier3_matched = false;
        if needs_backfill(&resolved) {
            for candidate in canonical_slug_candidates(effective_model) {
                if let Some((key, entry)) = self.lookup_key(&candidate) {
                    if resolved.matched_key.as_deref() == Some(key) {
                        continue;
                    }
                    tier3_matched = true;
                    resolved.matched_key.get_or_insert_with(|| key.to_string());
                    merge_catalog_entry(&mut resolved, entry);
                    if !needs_backfill(&resolved) {
                        break;
                    }
                }
            }
        }

        resolved.resolution_tier = if tier1_contributed {
            1
        } else if tier2_matched {
            2
        } else if tier3_matched {
            3
        } else {
            4
        };
        resolved.unpriced =
            resolved.input_cost_per_token.is_none() && resolved.output_cost_per_token.is_none();
        resolved
    }

    fn lookup_key(&self, key: &str) -> Option<(&str, &ModelPriceEntry)> {
        if let Some((k, v)) = self.entries.get_key_value(key) {
            return Some((k.as_str(), v));
        }
        let lower = key.to_ascii_lowercase();
        let canonical_key = self.lowercase_index.get(&lower)?;
        self.entries
            .get_key_value(canonical_key)
            .map(|(k, v)| (k.as_str(), v))
    }
}

/// Computes deterministic USD cost and savings according to `core-ir-and-pipeline.md` §3.2.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn calculate_cost_and_savings(
    pricing: &ResolvedModelPricing,
    usage: &UsageIr,
    baseline_pricing: Option<&ResolvedModelPricing>,
) -> CostEstimate {
    if pricing.unpriced {
        return CostEstimate {
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            cache_savings_usd: 0.0,
            baseline_delta_usd: 0.0,
            unpriced: true,
        };
    }

    let estimated_cost_usd = compute_usage_cost(pricing, usage);

    let cached = usage.cached_tokens.min(usage.prompt_tokens);
    let cache_savings_usd = match (
        pricing.input_cost_per_token,
        pricing.cache_read_input_token_cost,
    ) {
        (Some(r_in), Some(r_cache)) => (cached as f64) * (r_in - r_cache).max(0.0),
        _ => 0.0,
    };

    let baseline_delta_usd = match baseline_pricing {
        Some(base) if !base.unpriced => {
            let baseline_cost = compute_usage_cost(base, usage);
            (baseline_cost - estimated_cost_usd).max(0.0)
        }
        _ => 0.0,
    };

    CostEstimate {
        estimated_cost_usd,
        estimated_savings_usd: cache_savings_usd + baseline_delta_usd,
        cache_savings_usd,
        baseline_delta_usd,
        unpriced: false,
    }
}

#[allow(clippy::cast_precision_loss)]
fn compute_usage_cost(pricing: &ResolvedModelPricing, usage: &UsageIr) -> f64 {
    let cached = usage.cached_tokens.min(usage.prompt_tokens);
    let billable_input = usage.prompt_tokens - cached;
    let reasoning = usage.reasoning_tokens.min(usage.completion_tokens);
    let completion_text = usage.completion_tokens - reasoning;

    let r_in = pricing.input_cost_per_token.unwrap_or(0.0);
    let r_out = pricing.output_cost_per_token.unwrap_or(0.0);
    let r_reason = pricing.output_cost_per_reasoning_token.unwrap_or(r_out);
    let r_cache = pricing.cache_read_input_token_cost.unwrap_or(r_in);

    (billable_input as f64) * r_in
        + (completion_text as f64) * r_out
        + (reasoning as f64) * r_reason
        + (cached as f64) * r_cache
}

fn apply_alias_override(resolved: &mut ResolvedModelPricing, cfg: &ModelAliasConfig) -> bool {
    let mut changed = false;
    if let Some(ctx) = cfg.max_input_tokens.or(cfg.context_window) {
        resolved.context_window.get_or_insert(ctx);
        changed = true;
    }
    if let Some(v) = cfg.max_output_tokens {
        resolved.max_output_tokens.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.input_cost_per_token {
        resolved.input_cost_per_token.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.output_cost_per_token {
        resolved.output_cost_per_token.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.cache_read_input_token_cost {
        resolved.cache_read_input_token_cost.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.output_cost_per_reasoning_token {
        resolved.output_cost_per_reasoning_token.get_or_insert(v);
        changed = true;
    }
    changed
}

fn apply_model_override(resolved: &mut ResolvedModelPricing, cfg: &ModelOverrideConfig) -> bool {
    let mut changed = false;
    if let Some(ctx) = cfg.max_input_tokens.or(cfg.context_window) {
        resolved.context_window.get_or_insert(ctx);
        changed = true;
    }
    if let Some(v) = cfg.max_output_tokens {
        resolved.max_output_tokens.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.input_cost_per_token {
        resolved.input_cost_per_token.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.output_cost_per_token {
        resolved.output_cost_per_token.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.cache_read_input_token_cost {
        resolved.cache_read_input_token_cost.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.output_cost_per_reasoning_token {
        resolved.output_cost_per_reasoning_token.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.supports_function_calling {
        resolved.supports_function_calling.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.supports_reasoning {
        resolved.supports_reasoning.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.supports_prompt_caching {
        resolved.supports_prompt_caching.get_or_insert(v);
        changed = true;
    }
    if let Some(v) = cfg.supports_logprobs {
        resolved.supports_logprobs.get_or_insert(v);
        changed = true;
    }
    changed
}

fn merge_catalog_entry(resolved: &mut ResolvedModelPricing, entry: &ModelPriceEntry) {
    if resolved.context_window.is_none() {
        resolved.context_window = entry.max_input_tokens;
    }
    if resolved.max_output_tokens.is_none() {
        resolved.max_output_tokens = entry.max_output_tokens;
    }
    if resolved.input_cost_per_token.is_none() {
        resolved.input_cost_per_token = entry.input_cost_per_token;
    }
    if resolved.output_cost_per_token.is_none() {
        resolved.output_cost_per_token = entry.output_cost_per_token;
    }
    if resolved.cache_read_input_token_cost.is_none() {
        resolved.cache_read_input_token_cost = entry.cache_read_input_token_cost;
    }
    if resolved.output_cost_per_reasoning_token.is_none() {
        resolved.output_cost_per_reasoning_token = entry.output_cost_per_reasoning_token;
    }
    if resolved.supports_function_calling.is_none() {
        resolved.supports_function_calling = entry.supports_function_calling;
    }
    if resolved.supports_reasoning.is_none() {
        resolved.supports_reasoning = entry.supports_reasoning;
    }
    if resolved.supports_prompt_caching.is_none() {
        resolved.supports_prompt_caching = entry.supports_prompt_caching;
    }
    if resolved.supports_logprobs.is_none() {
        resolved.supports_logprobs = entry.supports_logprobs;
    }
}

fn needs_backfill(resolved: &ResolvedModelPricing) -> bool {
    resolved.input_cost_per_token.is_none()
        || resolved.output_cost_per_token.is_none()
        || resolved.context_window.is_none()
        || resolved.max_output_tokens.is_none()
}

fn canonical_slug_candidates(model: &str) -> Vec<String> {
    let stripped_provider = model
        .strip_prefix("nvidia_nim/")
        .or_else(|| model.strip_prefix("openrouter/"))
        .unwrap_or(model);
    let base_slug = stripped_provider
        .split_once(':')
        .map_or(stripped_provider, |(head, _)| head);

    let mut candidates = Vec::new();
    for slug in [stripped_provider, base_slug] {
        for cand in [format!("openrouter/{slug}"), slug.to_string()] {
            if !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }
        if let Some((_, leaf)) = slug.split_once('/') {
            let leaf_str = leaf.to_string();
            if !candidates.contains(&leaf_str) {
                candidates.push(leaf_str);
            }
        }
    }
    candidates
}
