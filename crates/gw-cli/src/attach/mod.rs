use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::cli::AttachArgs;
use crate::error::CliError;
use crate::report::{format_terminal_report, load_report_snapshot, redact_report};
use crate::serve::load_gateway_config;
use crate::vault_bootstrap::bootstrap_cli_vault_with_extra_keys;

mod dsh;
mod hosts;

const DEFAULT_PLUGIN_REL_PATH: &str = "companion/dsh-plugin-gateway-bridge/dist/index.js";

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
            TargetKind::Dsh => dsh::render_dsh_patch(&target.path, &gateway_url, &plugin_path)?,
            TargetKind::ClaudeCode => hosts::render_claude_json(&target.path, &gateway_url)?,
            TargetKind::CodexCli => hosts::render_codex_toml(&target.path, &gateway_url)?,
            TargetKind::GeminiCli => hosts::render_gemini_json(&target.path, &gateway_url)?,
        };

        let existing = if target.path.exists() {
            Some(std::fs::read_to_string(&target.path)?)
        } else {
            None
        };
        let changed = existing.as_deref() != Some(updated.as_str());

        let status = if args.apply {
            if changed {
                atomic_write_file(&target.path, &updated)?;
                "applied"
            } else {
                "unchanged"
            }
        } else if changed {
            "would-update"
        } else {
            "in-sync"
        };
        writeln!(
            out,
            "  - {} [{status}] ({})",
            target.kind.label(),
            target.path.display()
        )?;
    }

    let db_path = args.db.as_ref().unwrap_or(&env.default_db_path);
    if db_path.exists() {
        let snapshot = load_report_snapshot(db_path)?;
        let config = load_gateway_config(None).unwrap_or_default();
        let extra_keys = snapshot.tracks.iter().map(|t| t.track_id.as_str());
        let (redactor, _broker) = bootstrap_cli_vault_with_extra_keys(&config, None, extra_keys);
        let rendered = redact_report(&format_terminal_report(&snapshot), &redactor);
        writeln!(out)?;
        writeln!(out, "{rendered}")?;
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

    let existing_mode = target.metadata().ok().map(|meta| meta.permissions());

    let write_res = (|| -> Result<(), CliError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = existing_mode
                .as_ref()
                .map_or(0o600, |perm| perm.mode() & 0o777);
            opts.mode(mode);
        }
        let mut file = opts.open(&tmp_path)?;
        #[cfg(not(unix))]
        let _ = &existing_mode;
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
mod tests;
