use gw_core::ResolvedModelPricing;
use serde_json::{Map, Value};

/// Drop only optional fields explicitly unsupported by this track's model.
/// Return the sorted names actually removed, never user-provided values.
pub fn drop_unsupported_params(
    payload: &mut Map<String, Value>,
    model: &ResolvedModelPricing,
) -> Vec<&'static str> {
    let mut dropped = Vec::new();
    for (name, supported) in [
        ("logprobs", model.supports_logprobs),
        ("top_logprobs", model.supports_logprobs),
        ("reasoning_effort", model.supports_reasoning),
        ("parallel_tool_calls", model.supports_function_calling),
        ("prompt_cache_key", model.supports_prompt_caching),
        ("prompt_cache_retention", model.supports_prompt_caching),
    ] {
        if supported == Some(false) && payload.remove(name).is_some() {
            dropped.push(name);
        }
    }
    dropped.sort_unstable();
    dropped
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use gw_core::ModelPricingCatalog;
    use serde_json::json;

    #[test]
    fn only_explicitly_unsupported_options_are_dropped() {
        let catalog = ModelPricingCatalog::from_json_str(
            r#"{
            "reasoning": {"supports_reasoning": true, "supports_logprobs": false},
            "flash": {"supports_reasoning": false, "supports_function_calling": false,
                      "supports_prompt_caching": false},
            "no-logprobs": {"supports_logprobs": false},
            "full": {"supports_reasoning": true, "supports_logprobs": true,
                     "supports_function_calling": true, "supports_prompt_caching": true}
        }"#,
        )
        .expect("catalog");
        let original = json!({
            "messages": [{"role": "user", "content": "preserve this"}],
            "tools": [{"type": "function"}], "tool_choice": "required",
            "safety_identifier": "fixture", "temperature": 0.7,
            "stream_options": {"include_usage": true},
            "logprobs": true, "top_logprobs": 2, "reasoning_effort": "high",
            "parallel_tool_calls": true, "prompt_cache_key": "example",
            "prompt_cache_retention": "in-memory"
        });
        let cases: &[(&str, &[&str])] = &[
            ("reasoning", &["logprobs", "top_logprobs"]),
            (
                "flash",
                &[
                    "parallel_tool_calls",
                    "prompt_cache_key",
                    "prompt_cache_retention",
                    "reasoning_effort",
                ],
            ),
            ("no-logprobs", &["logprobs", "top_logprobs"]),
            ("full", &[]),
            ("unknown", &[]),
        ];
        for &(name, expected) in cases {
            let model = catalog.resolve(name, None, &BTreeMap::new(), &BTreeMap::new());
            let mut payload = original.as_object().expect("request").clone();
            let mut preserved = payload.clone();
            preserved.retain(|key, _| !expected.contains(&key.as_str()));
            assert_eq!(
                drop_unsupported_params(&mut payload, &model),
                expected,
                "{name}"
            );
            assert_eq!(payload, preserved, "{name}");
            assert_eq!(
                drop_unsupported_params(&mut payload, &model),
                [] as [&str; 0]
            );
        }
    }
}
