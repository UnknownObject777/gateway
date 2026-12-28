use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use gw_core::TelemetrySink;
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};

use crate::error::McpError;

/// Maximum bytes read from a single `SKILL.md` file (256 KiB).
pub const MAX_SKILL_BYTES: usize = 256 * 1024;
const MAX_SUMMARY_READ_BYTES: usize = 64 * 1024;
const MAX_DESCRIPTION_CHARS: usize = 240;

/// Summary metadata for a discovered skill entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub relative_path: String,
}

/// Output payload returned by `skills_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillsListOutput {
    pub skills: Vec<SkillSummary>,
}

/// Output payload returned by `skills_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillsReadOutput {
    pub name: String,
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
struct SkillFrontmatter {
    description: Option<String>,
}

pub(crate) fn validate_skill_name(name: &str) -> Result<(), McpError> {
    if name.is_empty() || name.len() > 128 {
        return Err(McpError::PathTraversal(
            "skill name must be between 1 and 128 characters".to_string(),
        ));
    }
    if name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains(':')
    {
        return Err(McpError::PathTraversal(format!(
            "rejected disallowed path characters in skill name '{name}'"
        )));
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(McpError::PathTraversal(
            "skill name must not be empty".to_string(),
        ));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(McpError::PathTraversal(format!(
            "skill name '{name}' must start with an ASCII alphanumeric character"
        )));
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')) {
        return Err(McpError::PathTraversal(format!(
            "skill name '{name}' contains unsupported characters"
        )));
    }
    Ok(())
}

pub(crate) fn scrub_error(
    err: &McpError,
    redactor: &SecretRedactor,
    telemetry: Option<&TelemetrySink>,
) -> McpError {
    let raw = err.to_string();
    let (_, count) = redactor.redact_and_count(&raw);
    if count > 0 {
        if let Some(sink) = telemetry {
            sink.increment_redactions(count);
        }
    }
    err.scrubbed(redactor)
}

fn scrub_text(input: &str, redactor: &SecretRedactor, telemetry: Option<&TelemetrySink>) -> String {
    let (scrubbed, count) = redactor.redact_and_count(input);
    if count > 0 {
        if let Some(sink) = telemetry {
            sink.increment_redactions(count);
        }
    }
    scrubbed
}

pub(crate) fn list_skills(
    skills_dirs: &[PathBuf],
    filter: Option<&str>,
    redactor: &SecretRedactor,
    telemetry: Option<&TelemetrySink>,
) -> SkillsListOutput {
    let mut seen = HashSet::new();
    let mut skills = Vec::new();

    for dir in skills_dirs {
        if !dir.exists() {
            continue;
        }
        let Ok(canon_root) = std::fs::canonicalize(dir) else {
            continue;
        };
        if !canon_root.is_dir() {
            continue;
        }
        let Ok(read_dir) = std::fs::read_dir(&canon_root) else {
            continue;
        };

        for entry in read_dir.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if validate_skill_name(name_str).is_err() {
                continue;
            }
            let skill_dir = entry.path();
            let Ok(canon_dir) = std::fs::canonicalize(&skill_dir) else {
                continue;
            };
            if !canon_dir.starts_with(&canon_root) || !canon_dir.is_dir() {
                continue;
            }
            let skill_md = canon_dir.join("SKILL.md");
            let Ok(canon_file) = std::fs::canonicalize(&skill_md) else {
                continue;
            };
            if !canon_file.starts_with(&canon_root) || !canon_file.is_file() {
                continue;
            }
            if !seen.insert(name_str.to_string()) {
                continue;
            }

            let raw_desc = read_bounded_utf8(&canon_file, MAX_SUMMARY_READ_BYTES)
                .map_or_default(|(text, _)| extract_description(&text));

            let scrubbed_name = scrub_text(name_str, redactor, telemetry);
            let scrubbed_desc = scrub_text(&raw_desc, redactor, telemetry);
            let scrubbed_rel = scrub_text(&format!("{name_str}/SKILL.md"), redactor, telemetry);

            skills.push(SkillSummary {
                name: scrubbed_name,
                description: scrubbed_desc,
                relative_path: scrubbed_rel,
            });
        }
    }

    if let Some(needle) = filter.map(str::trim).filter(|s| !s.is_empty()) {
        let needle_lower = needle.to_lowercase();
        skills.retain(|skill| {
            skill.name.to_lowercase().contains(&needle_lower)
                || skill.description.to_lowercase().contains(&needle_lower)
        });
    }

    skills.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });

    SkillsListOutput { skills }
}

pub(crate) fn read_skill(
    skills_dirs: &[PathBuf],
    name: &str,
    redactor: &SecretRedactor,
    telemetry: Option<&TelemetrySink>,
) -> Result<SkillsReadOutput, McpError> {
    if let Err(err) = validate_skill_name(name) {
        return Err(scrub_error(&err, redactor, telemetry));
    }

    for dir in skills_dirs {
        if !dir.exists() {
            continue;
        }
        let Ok(canon_root) = std::fs::canonicalize(dir) else {
            continue;
        };
        if !canon_root.is_dir() {
            continue;
        }

        let candidate_dir = canon_root.join(name);
        if candidate_dir.symlink_metadata().is_ok() {
            match std::fs::canonicalize(&candidate_dir) {
                Ok(canon_dir) if !canon_dir.starts_with(&canon_root) => {
                    let err = McpError::PathTraversal(format!(
                        "skill '{name}' symlink escapes configured skills directory"
                    ));
                    return Err(scrub_error(&err, redactor, telemetry));
                }
                Err(io_err) if io_err.kind() != std::io::ErrorKind::NotFound => {
                    let err = McpError::Io(format!("failed to inspect skill '{name}': {io_err}"));
                    return Err(scrub_error(&err, redactor, telemetry));
                }
                _ => {}
            }
        }

        let candidate_file = candidate_dir.join("SKILL.md");
        let canon_file = match std::fs::canonicalize(&candidate_file) {
            Ok(path) => path,
            Err(io_err) if io_err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(io_err) => {
                let err = McpError::Io(format!("failed to resolve skill '{name}': {io_err}"));
                return Err(scrub_error(&err, redactor, telemetry));
            }
        };

        if !canon_file.starts_with(&canon_root) {
            let err = McpError::PathTraversal(format!(
                "skill '{name}' file escapes configured skills directory"
            ));
            return Err(scrub_error(&err, redactor, telemetry));
        }
        if !canon_file.is_file() {
            continue;
        }

        let (raw_content, truncated) = read_bounded_utf8(&canon_file, MAX_SKILL_BYTES)
            .map_err(|err| scrub_error(&err, redactor, telemetry))?;

        let scrubbed_name = scrub_text(name, redactor, telemetry);
        let scrubbed_rel = scrub_text(&format!("{name}/SKILL.md"), redactor, telemetry);
        let scrubbed_content = scrub_text(&raw_content, redactor, telemetry);

        return Ok(SkillsReadOutput {
            name: scrubbed_name,
            relative_path: scrubbed_rel,
            content: scrubbed_content,
            truncated,
        });
    }

    let err = McpError::NotFound(format!("skill '{name}' not found"));
    Err(scrub_error(&err, redactor, telemetry))
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Result<(String, bool), McpError> {
    let file = File::open(path)
        .map_err(|err| McpError::Io(format!("failed to open {}: {err}", path.display())))?;
    let mut buf = Vec::with_capacity(max_bytes.min(16 * 1024));
    file.take(u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX))
        .read_to_end(&mut buf)
        .map_err(|err| McpError::Io(format!("failed to read {}: {err}", path.display())))?;

    let truncated = buf.len() > max_bytes;
    if truncated {
        buf.truncate(max_bytes);
        match std::str::from_utf8(&buf) {
            Ok(_) => {}
            Err(utf_err) if utf_err.error_len().is_none() => {
                buf.truncate(utf_err.valid_up_to());
            }
            Err(_) => {
                return Err(McpError::InvalidInput(format!(
                    "skill file '{}' is not valid UTF-8",
                    path.display()
                )));
            }
        }
    }

    let text = String::from_utf8(buf).map_err(|_| {
        McpError::InvalidInput(format!(
            "skill file '{}' is not valid UTF-8",
            path.display()
        ))
    })?;
    Ok((text, truncated))
}

fn extract_description(markdown: &str) -> String {
    let normalized = markdown.replace("\r\n", "\n");
    if let Some(rest) = normalized.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---") {
            let yaml_block = &rest[..end_idx];
            if let Ok(frontmatter) = serde_yaml::from_str::<SkillFrontmatter>(yaml_block) {
                if let Some(desc) = frontmatter.description {
                    let trimmed = desc.trim();
                    if !trimmed.is_empty() {
                        return truncate_chars(trimmed, MAX_DESCRIPTION_CHARS);
                    }
                }
            }
            let body = &rest[end_idx + 4..];
            return first_body_summary(body);
        }
    }
    first_body_summary(&normalized)
}

fn first_body_summary(body: &str) -> String {
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" {
            continue;
        }
        return truncate_chars(trimmed, MAX_DESCRIPTION_CHARS);
    }
    String::new()
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in input.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}
