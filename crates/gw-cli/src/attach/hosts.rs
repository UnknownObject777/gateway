use std::path::Path;

use serde_json::{json, Map as JsonMap, Value as JsonValue};
use toml_edit::DocumentMut;

use crate::error::CliError;

pub(super) fn render_claude_json(path: &Path, gateway_url: &str) -> Result<String, CliError> {
    upsert_json_mcp_server(
        path,
        json!({
            "type": "http",
            "url": format!("{gateway_url}/mcp")
        }),
    )
}

pub(super) fn render_gemini_json(path: &Path, gateway_url: &str) -> Result<String, CliError> {
    upsert_json_mcp_server(
        path,
        json!({
            "httpUrl": format!("{gateway_url}/mcp"),
            "type": "http"
        }),
    )
}

fn upsert_json_mcp_server(path: &Path, gateway_entry: JsonValue) -> Result<String, CliError> {
    let mut root: JsonMap<String, JsonValue> = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            JsonMap::new()
        } else {
            let parsed: JsonValue = serde_json::from_str(&raw)?;
            match parsed {
                JsonValue::Object(obj) => obj,
                _ => {
                    return Err(CliError::Attach(format!(
                        "existing '{}' must be a JSON object",
                        path.display()
                    )));
                }
            }
        }
    } else {
        JsonMap::new()
    };

    let servers_val = root
        .entry("mcpServers".to_string())
        .or_insert_with(|| JsonValue::Object(JsonMap::new()));
    let servers_obj = servers_val.as_object_mut().ok_or_else(|| {
        CliError::Attach(format!(
            "'mcpServers' in '{}' must be a JSON object",
            path.display()
        ))
    })?;
    servers_obj.insert("gateway".to_string(), gateway_entry);

    let mut rendered = serde_json::to_string_pretty(&JsonValue::Object(root))?;
    rendered.push('\n');
    Ok(rendered)
}

pub(super) fn render_codex_toml(path: &Path, gateway_url: &str) -> Result<String, CliError> {
    let raw = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };

    let mut doc = raw.parse::<DocumentMut>()?;
    if !doc.contains_key("mcp_servers") {
        doc["mcp_servers"] = toml_edit::table();
    }
    let mcp_servers = doc["mcp_servers"].as_table_mut().ok_or_else(|| {
        CliError::Attach(format!(
            "'mcp_servers' in '{}' must be a TOML table",
            path.display()
        ))
    })?;
    if !mcp_servers.contains_key("gateway") {
        mcp_servers["gateway"] = toml_edit::table();
    }
    let gateway_tbl = mcp_servers["gateway"].as_table_mut().ok_or_else(|| {
        CliError::Attach(format!(
            "'mcp_servers.gateway' in '{}' must be a TOML table",
            path.display()
        ))
    })?;
    gateway_tbl["url"] = toml_edit::value(format!("{gateway_url}/mcp"));

    Ok(doc.to_string())
}
