use std::collections::BTreeSet;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Json;
use gw_core::ResolvedModelPricing;
use serde_json::{json, Value};

use crate::ProxyState;

pub(crate) async fn models_handler(
    State(state): State<ProxyState>,
) -> Result<Json<Value>, StatusCode> {
    let mut data = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for (alias_id, alias_cfg) in &state.config.model_aliases {
        seen_ids.insert(alias_id.clone());
        let track_provider = state
            .config
            .tracks
            .iter()
            .find(|t| t.id == alias_cfg.track)
            .map(|t| t.provider.as_str());

        let resolved = state.pricing_catalog.resolve(
            alias_id,
            track_provider,
            &state.config.model_aliases,
            &state.config.models,
        );

        data.push(format_model_entry(
            alias_id,
            track_provider.unwrap_or("gateway"),
            Some(&alias_cfg.track),
            Some(&alias_cfg.upstream_model),
            &resolved,
        ));
    }

    for model_id in state.config.models.keys() {
        if !seen_ids.insert(model_id.clone()) {
            continue;
        }
        let provider_hint = model_id
            .split_once('/')
            .map(|(p, _)| p)
            .filter(|p| *p == "nvidia_nim" || *p == "openrouter");
        let resolved = state.pricing_catalog.resolve(
            model_id,
            provider_hint,
            &state.config.model_aliases,
            &state.config.models,
        );
        data.push(format_model_entry(
            model_id,
            provider_hint.unwrap_or("gateway"),
            None,
            None,
            &resolved,
        ));
    }

    if data.is_empty() {
        for key in state.pricing_catalog.keys() {
            let (provider_hint, owned_by) = if key.starts_with("nvidia_nim/") {
                (Some("nvidia_nim"), "nvidia_nim")
            } else if key.starts_with("openrouter/") {
                (Some("openrouter"), "openrouter")
            } else {
                (None, "gateway")
            };
            let stripped = provider_hint
                .and_then(|p| key.strip_prefix(&format!("{p}/")))
                .unwrap_or(key);
            let resolved = state.pricing_catalog.resolve(
                stripped,
                provider_hint,
                &state.config.model_aliases,
                &state.config.models,
            );
            data.push(format_model_entry(key, owned_by, None, None, &resolved));
        }
    }

    let payload = json!({
        "object": "list",
        "data": data,
    });
    let raw = serde_json::to_string(&payload).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let (scrubbed, count) = state.redactor.redact_and_count(&raw);
    if count > 0 {
        if let Some(ref sink) = state.telemetry {
            sink.increment_redactions(count);
        }
    }
    let parsed: Value =
        serde_json::from_str(&scrubbed).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(parsed))
}

fn format_model_entry(
    id: &str,
    owned_by: &str,
    track_id: Option<&str>,
    upstream_model: Option<&str>,
    resolved: &ResolvedModelPricing,
) -> Value {
    json!({
        "id": id,
        "object": "model",
        "created": 0,
        "owned_by": owned_by,
        "track_id": track_id,
        "upstream_model": upstream_model,
        "context_window": resolved.context_window,
        "max_output_tokens": resolved.max_output_tokens,
        "supports_reasoning": resolved.supports_reasoning,
        "supports_function_calling": resolved.supports_function_calling,
        "supports_prompt_caching": resolved.supports_prompt_caching,
        "supports_logprobs": resolved.supports_logprobs,
        "pricing": {
            "input_cost_per_token": resolved.input_cost_per_token,
            "output_cost_per_token": resolved.output_cost_per_token,
            "cache_read_input_token_cost": resolved.cache_read_input_token_cost,
            "output_cost_per_reasoning_token": resolved.output_cost_per_reasoning_token,
            "unpriced": resolved.unpriced,
            "resolution_tier": resolved.resolution_tier,
            "matched_key": resolved.matched_key,
        }
    })
}
