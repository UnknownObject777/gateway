use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map as JsonMap, Value as JsonValue};
use serde_yaml::{Mapping as YamlMapping, Sequence as YamlSequence, Value as YamlValue};
use toml_edit::DocumentMut;

use crate::cli::AttachArgs;
use crate::error::CliError;
use crate::report::{format_terminal_report, load_report_snapshot};

const DEFAULT_PLUGIN_REL_PATH: &str = "companion/dsh-plugin-gateway-bridge/dist/index.js";
const PROVIDER_PLUGIN_NAME: &str = "@deepseek-ai/dsh-llm-pi-ai/provider";
const MCP_SERVER_PLUGIN_NAME: &str = "@deepseek-ai/dsh-mcp-manager/server";

/// Injectable filesystem & environment context for deterministic `gw attach` execution and testing.
#[derive(Debug, Clone)]
pub(crate) struct AttachEnvironment {
    pub(crate) home_dir: Option<PathBuf>,
    pub(crate) dsh_home_env: Option<PathBuf>,
    pub(crate) cwd: PathBuf,
    pub(crate) default_db_path: PathBuf,
}

impl AttachEnvironment {
    pub(crate) fn from_process(db_override: Option<PathBuf>) -> Result<Self, CliError> {
        let home_dir = process_home_dir();
        let dsh_home_env = std::env::var_os("DSH_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let cwd = std::env::current_dir()?;
        let default_db_path = db_override.unwrap_or_else(|| PathBuf::from("./data/gateway.db"));
        Ok(Self {
            home_dir,
            dsh_home_env,
            cwd,
            default_db_path,
        })
    }
}

fn process_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    dirs::home_dir()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Dsh,
    ClaudeCode,
    CodexCli,
    GeminiCli,
}

impl TargetKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Dsh => "dsh (cordis.patch.yml)",
            Self::ClaudeCode => "Claude Code (~/.claude.json)",
            Self::CodexCli => "Codex CLI (~/.codex/config.toml)",
            Self::GeminiCli => "Gemini CLI (~/.gemini/settings.json)",
        }
    }
}

#[derive(Debug, Clone)]
struct AttachTarget {
    kind: TargetKind,
    path: PathBuf,
    detected: bool,
}

/// Runs `gw attach` against `env` and writes structured summary + telemetry snapshot to `out`.
pub(crate) fn run_attach<W: Write>(
    args: &AttachArgs,
    env: &AttachEnvironment,
    out: &mut W,
) -> Result<(), CliError> {
    if args.dry_run && args.apply {
        return Err(CliError::InvalidArgument(
            "cannot specify both --dry-run and --apply".to_string(),
        ));
    }

    let gateway_url = normalize_gateway_url(&args.gateway_url)?;
    let plugin_path = resolve_plugin_path(args.plugin_path.as_deref(), &env.cwd);
    let targets = discover_targets(args, env);

    let mode_label = if args.apply {
        "apply"
    } else if args.dry_run || args.detect {
        "dry-run"
    } else {
        "detect"
    };

    writeln!(out, "=== Gateway Attach Summary (mode: {mode_label}) ===")?;
    writeln!(out, "Gateway URL : {gateway_url}")?;
    writeln!(out, "Bridge Path : {plugin_path}")?;
    writeln!(out, "Targets:")?;

    for target in &targets {
        if !target.detected {
            writeln!(
                out,
                "  - {} [not detected] ({})",
                target.kind.label(),
                target.path.display()
            )?;
            continue;
        }

        let updated = match target.kind {
            TargetKind::Dsh => render_dsh_patch(&target.path, &gateway_url, &plugin_path)?,
            TargetKind::ClaudeCode => render_claude_json(&target.path, &gateway_url)?,
            TargetKind::CodexCli => render_codex_toml(&target.path, &gateway_url)?,
            TargetKind::GeminiCli => render_gemini_json(&target.path, &gateway_url)?,
        };

        let existing = if target.path.exists() {
            Some(std::fs::read_to_string(&target.path)?)
        } else {
            None
        };
        let changed = existing.as_deref() != Some(updated.as_str());

        if args.apply {
            if changed {
                atomic_write_file(&target.path, &updated)?;
                writeln!(
                    out,
                    "  - {} [applied] ({})",
                    target.kind.label(),
                    target.path.display()
                )?;
            } else {
                writeln!(
                    out,
                    "  - {} [unchanged] ({})",
                    target.kind.label(),
                    target.path.display()
                )?;
            }
        } else {
            let status = if changed { "would-update" } else { "in-sync" };
            writeln!(
                out,
                "  - {} [{status}] ({})",
                target.kind.label(),
                target.path.display()
            )?;
        }
    }

    let db_path = args.db.as_ref().unwrap_or(&env.default_db_path);
    if db_path.exists() {
        let snapshot = load_report_snapshot(db_path)?;
        writeln!(out)?;
        writeln!(out, "{}", format_terminal_report(&snapshot))?;
    }

    out.flush()?;
    Ok(())
}

fn normalize_gateway_url(raw: &str) -> Result<String, CliError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(CliError::InvalidArgument(format!(
            "gateway_url must start with http:// or https:// (got '{raw}')"
        )));
    }
    let after_scheme = trimmed
        .split_once("://")
        .map_or("", |(_, rest)| rest)
        .trim();
    if after_scheme.is_empty() || after_scheme.starts_with('/') {
        return Err(CliError::InvalidArgument(format!(
            "gateway_url missing host (got '{raw}')"
        )));
    }
    Ok(trimmed.to_string())
}

fn resolve_plugin_path(explicit: Option<&Path>, cwd: &Path) -> String {
    let candidate = explicit.map_or_else(
        || cwd.join(DEFAULT_PLUGIN_REL_PATH),
        |p| {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            }
        },
    );
    let resolved = if candidate.exists() {
        std::fs::canonicalize(&candidate).unwrap_or(candidate)
    } else {
        candidate
    };
    strip_windows_verbatim_prefix(&resolved)
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let raw = path.display().to_string();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

fn discover_targets(args: &AttachArgs, env: &AttachEnvironment) -> Vec<AttachTarget> {
    let mut targets = Vec::new();

    let explicit_dsh = args.dsh_home.is_some() || env.dsh_home_env.is_some();
    let dsh_home = args
        .dsh_home
        .clone()
        .or_else(|| env.dsh_home_env.clone())
        .or_else(|| env.home_dir.as_ref().map(|h| h.join(".dsh")));

    if let Some(dsh_dir) = dsh_home {
        let patch_path = dsh_dir.join("cordis.patch.yml");
        let detected = explicit_dsh || dsh_dir.exists() || patch_path.exists();
        targets.push(AttachTarget {
            kind: TargetKind::Dsh,
            path: patch_path,
            detected,
        });
    }

    if let Some(home) = env.home_dir.as_ref() {
        let claude_file = home.join(".claude.json");
        targets.push(AttachTarget {
            kind: TargetKind::ClaudeCode,
            detected: claude_file.exists() || home.join(".claude").exists(),
            path: claude_file,
        });

        let codex_dir = home.join(".codex");
        let codex_file = codex_dir.join("config.toml");
        targets.push(AttachTarget {
            kind: TargetKind::CodexCli,
            detected: codex_file.exists() || codex_dir.exists(),
            path: codex_file,
        });

        let gemini_dir = home.join(".gemini");
        let gemini_file = gemini_dir.join("settings.json");
        targets.push(AttachTarget {
            kind: TargetKind::GeminiCli,
            detected: gemini_file.exists() || gemini_dir.exists(),
            path: gemini_file,
        });
    }

    targets
}

fn render_dsh_patch(path: &Path, gateway_url: &str, plugin_path: &str) -> Result<String, CliError> {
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

fn render_claude_json(path: &Path, gateway_url: &str) -> Result<String, CliError> {
    upsert_json_mcp_server(
        path,
        json!({
            "type": "http",
            "url": format!("{gateway_url}/mcp")
        }),
    )
}

fn render_gemini_json(path: &Path, gateway_url: &str) -> Result<String, CliError> {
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

fn render_codex_toml(path: &Path, gateway_url: &str) -> Result<String, CliError> {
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

fn atomic_write_file(target: &Path, content: &str) -> Result<(), CliError> {
    let parent = target.parent().ok_or_else(|| {
        CliError::Attach(format!(
            "target '{}' has no parent directory",
            target.display()
        ))
    })?;
    std::fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp_name = format!(
        ".tmp.{file_name}.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> Result<(), CliError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, target)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn test_args(
        dsh_home: PathBuf,
        plugin_path: PathBuf,
        dry_run: bool,
        apply: bool,
    ) -> AttachArgs {
        AttachArgs {
            detect: true,
            dry_run,
            apply,
            dsh_home: Some(dsh_home),
            gateway_url: "http://127.0.0.1:8787/".to_string(),
            plugin_path: Some(plugin_path),
            db: None,
        }
    }

    #[test]
    fn attach_dry_run_never_writes_and_apply_is_idempotent_and_non_clobbering() {
        let tmp = TempDir::new().expect("tempdir");
        let home = tmp.path().join("home");
        let dsh_home = tmp.path().join("dsh");
        std::fs::create_dir_all(home.join(".codex")).expect("codex");
        std::fs::create_dir_all(home.join(".gemini")).expect("gemini");
        std::fs::create_dir_all(&dsh_home).expect("dsh");

        let existing_patch = r#"- insert:
    - id: user-custom-plugin
      name: "@user/custom"
      config:
        flag: true
    - id: mcp-manager
      name: "@deepseek-ai/dsh-mcp-manager"
      config:
        servers:
          existing_server:
            transport: stdio
            command: node
"#;
        std::fs::write(dsh_home.join("cordis.patch.yml"), existing_patch).expect("write patch");
        std::fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"user_srv":{"command":"npx"}},"custom":42}"#,
        )
        .expect("claude");
        std::fs::write(
            home.join(".codex").join("config.toml"),
            "# keep comment\n[mcp_servers.user_codex]\ncommand = \"uvx\"\n",
        )
        .expect("codex");
        std::fs::write(
            home.join(".gemini").join("settings.json"),
            r#"{"mcpServers":{"user_gem":{"command":"python"}},"other":"val"}"#,
        )
        .expect("gemini");

        let plugin_path = tmp
            .path()
            .join("companion/dsh-plugin-gateway-bridge/dist/index.js");
        std::fs::create_dir_all(plugin_path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&plugin_path, "// bridge").expect("write dummy bridge");

        let env = AttachEnvironment {
            home_dir: Some(home.clone()),
            dsh_home_env: None,
            cwd: tmp.path().to_path_buf(),
            default_db_path: tmp.path().join("missing.db"),
        };

        // Dry run does not mutate
        let mut dry_out = Vec::new();
        run_attach(
            &test_args(dsh_home.clone(), plugin_path.clone(), true, false),
            &env,
            &mut dry_out,
        )
        .expect("dry run");
        assert_eq!(
            std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read"),
            existing_patch
        );

        // First apply
        let mut apply_out = Vec::new();
        run_attach(
            &test_args(dsh_home.clone(), plugin_path.clone(), false, true),
            &env,
            &mut apply_out,
        )
        .expect("first apply");

        let patch_after_first =
            std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch");
        assert!(patch_after_first.contains("user-custom-plugin"));
        assert!(patch_after_first.contains("existing_server"));
        assert!(patch_after_first.contains("gateway-bridge"));
        assert!(patch_after_first.contains("@deepseek-ai/dsh-llm-pi-ai/provider"));
        assert!(patch_after_first.contains("maxRetries: 0"));
        assert!(!patch_after_first.contains("apiKeyEnv"));
        // Merged into mcp-manager.servers without adding conflicting mcp-server-gateway row
        assert!(!patch_after_first.contains("mcp-server-gateway"));

        // Second apply is idempotent
        let mut second_out = Vec::new();
        run_attach(
            &test_args(dsh_home.clone(), plugin_path, false, true),
            &env,
            &mut second_out,
        )
        .expect("second apply");
        let patch_after_second =
            std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch 2");
        assert_eq!(patch_after_first, patch_after_second);
        assert!(String::from_utf8(second_out)
            .expect("utf8")
            .contains("[unchanged]"));

        // Codex comment and existing table preserved
        let codex_after =
            std::fs::read_to_string(home.join(".codex").join("config.toml")).expect("codex");
        assert!(codex_after.contains("# keep comment"));
        assert!(codex_after.contains("[mcp_servers.user_codex]"));
        assert!(codex_after.contains("url = \"http://127.0.0.1:8787/mcp\""));
    }

    #[test]
    fn attach_initializes_absent_cordis_patch_with_standalone_mcp_server_row() {
        let tmp = TempDir::new().expect("tempdir");
        let dsh_home = tmp.path().join("fresh_dsh");
        let plugin_path = tmp.path().join("dist/index.js");

        let env = AttachEnvironment {
            home_dir: Some(tmp.path().join("home")),
            dsh_home_env: None,
            cwd: tmp.path().to_path_buf(),
            default_db_path: tmp.path().join("missing.db"),
        };

        let mut out = Vec::new();
        run_attach(
            &test_args(dsh_home.clone(), plugin_path, false, true),
            &env,
            &mut out,
        )
        .expect("apply fresh dsh");

        let content =
            std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch");
        assert!(content.contains("gateway-bridge"));
        assert!(content.contains("llm-pi-ai-gateway"));
        assert!(content.contains("mcp-server-gateway"));
        assert!(content.contains("@deepseek-ai/dsh-mcp-manager/server"));
        assert!(!content.contains("apiKeyEnv"));
    }
}
