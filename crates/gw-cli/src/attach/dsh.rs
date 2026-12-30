use std::path::Path;

use serde_yaml::{Mapping as YamlMapping, Sequence as YamlSequence, Value as YamlValue};

use crate::error::CliError;

const PROVIDER_PLUGIN_NAME: &str = "@deepseek-ai/dsh-llm-pi-ai/provider";
const MCP_SERVER_PLUGIN_NAME: &str = "@deepseek-ai/dsh-mcp-manager/server";

pub(super) fn render_dsh_patch(
    path: &Path,
    gateway_url: &str,
    plugin_path: &str,
) -> Result<String, CliError> {
    let mut root_seq: YamlSequence = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            Vec::new()
        } else {
            let parsed: YamlValue = serde_yaml::from_str(&raw)?;
            match parsed {
                YamlValue::Sequence(seq) => seq,
                YamlValue::Null => Vec::new(),
                _ => {
                    return Err(CliError::Attach(format!(
                        "existing '{}' must be a top-level YAML sequence",
                        path.display()
                    )));
                }
            }
        }
    } else {
        Vec::new()
    };

    let has_mcp_manager = upsert_mcp_manager_gateway(&mut root_seq, gateway_url)?;

    let bridge_entry = build_bridge_row(gateway_url, plugin_path);
    upsert_patch_row(&mut root_seq, "gateway-bridge", bridge_entry, |existing| {
        preserve_bridge_user_config(existing, gateway_url, plugin_path)
    });

    let provider_entry = build_provider_row(gateway_url);
    upsert_patch_row(&mut root_seq, "llm-pi-ai-gateway", provider_entry, |_| {
        build_provider_row(gateway_url)
    });

    if !has_mcp_manager {
        let mcp_entry = build_mcp_server_row(gateway_url);
        upsert_patch_row(&mut root_seq, "mcp-server-gateway", mcp_entry, |_| {
            build_mcp_server_row(gateway_url)
        });
    }

    Ok(serde_yaml::to_string(&YamlValue::Sequence(root_seq))?)
}

fn upsert_mcp_manager_gateway(
    root_seq: &mut YamlSequence,
    gateway_url: &str,
) -> Result<bool, CliError> {
    let mut found = false;
    let mut err_msg: Option<String> = None;
    for_each_patch_row_mut(root_seq, &mut |row| {
        if err_msg.is_some() {
            return;
        }
        if row_id(row) == Some("mcp-manager") {
            found = true;
            let Some(map) = row.as_mapping_mut() else {
                err_msg = Some("mcp-manager entry must be a YAML mapping".to_string());
                return;
            };
            let config_val = map
                .entry(YamlValue::String("config".to_string()))
                .or_insert_with(|| YamlValue::Mapping(YamlMapping::new()));
            let Some(cfg_map) = config_val.as_mapping_mut() else {
                err_msg = Some("mcp-manager.config must be a YAML mapping".to_string());
                return;
            };
            let servers_val = cfg_map
                .entry(YamlValue::String("servers".to_string()))
                .or_insert_with(|| YamlValue::Mapping(YamlMapping::new()));
            let Some(servers_map) = servers_val.as_mapping_mut() else {
                err_msg = Some("mcp-manager.config.servers must be a YAML mapping".to_string());
                return;
            };
            let mut gateway_srv = YamlMapping::new();
            gateway_srv.insert(
                YamlValue::String("transport".to_string()),
                YamlValue::String("streamable-http".to_string()),
            );
            gateway_srv.insert(
                YamlValue::String("url".to_string()),
                YamlValue::String(format!("{gateway_url}/mcp")),
            );
            servers_map.insert(
                YamlValue::String("gateway".to_string()),
                YamlValue::Mapping(gateway_srv),
            );
        }
    });
    if let Some(msg) = err_msg {
        return Err(CliError::Attach(msg));
    }
    Ok(found)
}

fn for_each_patch_row_mut<F>(root_seq: &mut YamlSequence, visitor: &mut F)
where
    F: FnMut(&mut YamlValue),
{
    for item in root_seq.iter_mut() {
        if let YamlValue::Mapping(map) = item {
            if let Some(YamlValue::Sequence(insert_list)) =
                map.get_mut(YamlValue::String("insert".to_string()))
            {
                for row in insert_list.iter_mut() {
                    visitor(row);
                }
                continue;
            }
        }
        visitor(item);
    }
}

fn upsert_patch_row<F>(
    root_seq: &mut YamlSequence,
    target_id: &str,
    default_row: YamlValue,
    update_fn: F,
) where
    F: Fn(&YamlValue) -> YamlValue,
{
    let mut updated = false;
    for_each_patch_row_mut(root_seq, &mut |row| {
        if !updated && row_id(row) == Some(target_id) {
            *row = update_fn(row);
            updated = true;
        }
    });
    if updated {
        return;
    }

    for item in root_seq.iter_mut().rev() {
        if let YamlValue::Mapping(map) = item {
            if let Some(YamlValue::Sequence(insert_list)) =
                map.get_mut(YamlValue::String("insert".to_string()))
            {
                insert_list.push(default_row);
                return;
            }
        }
    }

    let mut insert_block = YamlMapping::new();
    insert_block.insert(
        YamlValue::String("insert".to_string()),
        YamlValue::Sequence(vec![default_row]),
    );
    root_seq.push(YamlValue::Mapping(insert_block));
}

fn row_id(row: &YamlValue) -> Option<&str> {
    row.as_mapping()?
        .get(YamlValue::String("id".to_string()))?
        .as_str()
}

fn preserve_bridge_user_config(
    existing: &YamlValue,
    gateway_url: &str,
    plugin_path: &str,
) -> YamlValue {
    let mut out_map = existing.as_mapping().cloned().unwrap_or_default();
    out_map.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("gateway-bridge".to_string()),
    );
    out_map.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String(plugin_path.to_string()),
    );
    let mut cfg = out_map
        .get(YamlValue::String("config".to_string()))
        .and_then(YamlValue::as_mapping)
        .cloned()
        .unwrap_or_default();
    cfg.insert(
        YamlValue::String("gatewayUrl".to_string()),
        YamlValue::String(gateway_url.to_string()),
    );
    cfg.entry(YamlValue::String("registerMcp".to_string()))
        .or_insert(YamlValue::Bool(true));
    out_map.insert(
        YamlValue::String("config".to_string()),
        YamlValue::Mapping(cfg),
    );
    YamlValue::Mapping(out_map)
}

fn build_bridge_row(gateway_url: &str, plugin_path: &str) -> YamlValue {
    let mut cfg = YamlMapping::new();
    cfg.insert(
        YamlValue::String("gatewayUrl".to_string()),
        YamlValue::String(gateway_url.to_string()),
    );
    cfg.insert(
        YamlValue::String("registerMcp".to_string()),
        YamlValue::Bool(true),
    );

    let mut row = YamlMapping::new();
    row.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("gateway-bridge".to_string()),
    );
    row.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String(plugin_path.to_string()),
    );
    row.insert(
        YamlValue::String("config".to_string()),
        YamlValue::Mapping(cfg),
    );
    YamlValue::Mapping(row)
}

fn build_provider_row(gateway_url: &str) -> YamlValue {
    let mut flagship = YamlMapping::new();
    flagship.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("flagship-default".to_string()),
    );
    flagship.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String("Gateway Flagship".to_string()),
    );

    let mut flash = YamlMapping::new();
    flash.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("flash-default".to_string()),
    );
    flash.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String("Gateway Flash".to_string()),
    );

    let mut retry_policy = YamlMapping::new();
    retry_policy.insert(
        YamlValue::String("mode".to_string()),
        YamlValue::String("normal".to_string()),
    );
    retry_policy.insert(
        YamlValue::String("maxRetries".to_string()),
        YamlValue::Number(0.into()),
    );

    let mut cfg = YamlMapping::new();
    cfg.insert(
        YamlValue::String("provider".to_string()),
        YamlValue::String("gateway".to_string()),
    );
    cfg.insert(
        YamlValue::String("api".to_string()),
        YamlValue::String("openai-completions".to_string()),
    );
    cfg.insert(
        YamlValue::String("baseURL".to_string()),
        YamlValue::String(format!("{gateway_url}/v1")),
    );
    cfg.insert(
        YamlValue::String("models".to_string()),
        YamlValue::Sequence(vec![
            YamlValue::Mapping(flagship),
            YamlValue::Mapping(flash),
        ]),
    );
    cfg.insert(
        YamlValue::String("retryPolicy".to_string()),
        YamlValue::Mapping(retry_policy),
    );
    // Explicitly omit `apiKeyEnv` so dsh does not fail with MISSING_CREDENTIAL on loopback.

    let mut row = YamlMapping::new();
    row.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("llm-pi-ai-gateway".to_string()),
    );
    row.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String(PROVIDER_PLUGIN_NAME.to_string()),
    );
    row.insert(
        YamlValue::String("config".to_string()),
        YamlValue::Mapping(cfg),
    );
    YamlValue::Mapping(row)
}

fn build_mcp_server_row(gateway_url: &str) -> YamlValue {
    let mut cfg = YamlMapping::new();
    cfg.insert(
        YamlValue::String("serverName".to_string()),
        YamlValue::String("gateway".to_string()),
    );
    cfg.insert(
        YamlValue::String("transport".to_string()),
        YamlValue::String("streamable-http".to_string()),
    );
    cfg.insert(
        YamlValue::String("url".to_string()),
        YamlValue::String(format!("{gateway_url}/mcp")),
    );

    let mut row = YamlMapping::new();
    row.insert(
        YamlValue::String("id".to_string()),
        YamlValue::String("mcp-server-gateway".to_string()),
    );
    row.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String(MCP_SERVER_PLUGIN_NAME.to_string()),
    );
    row.insert(
        YamlValue::String("config".to_string()),
        YamlValue::Mapping(cfg),
    );
    YamlValue::Mapping(row)
}
