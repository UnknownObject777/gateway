use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use gw_core::WorkflowScene;
use serde::{Deserialize, Serialize};

const MAX_SKILL_FILE_BYTES: usize = 256 * 1024;
const MAX_SINGLE_EXCERPT_CHARS: usize = 800;

/// Bounded `SKILL.md` excerpt matched to the active `WorkflowScene` and user prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSnippet {
    pub name: String,
    pub description: String,
    pub excerpt: String,
    pub score: usize,
}

/// Discovers, matches, bounds, and optionally scrubs `SKILL.md` rule snippets from `skills_dirs`.
#[must_use]
pub fn load_matching_skill_snippets(
    skills_dirs: &[PathBuf],
    scene: WorkflowScene,
    query_text: &str,
    max_snippets: usize,
    max_total_chars: usize,
    redact: Option<&dyn Fn(&str) -> String>,
) -> Vec<SkillSnippet> {
    if max_snippets == 0 || max_total_chars == 0 || skills_dirs.is_empty() {
        return Vec::new();
    }

    let query_terms = extract_query_terms(query_text);
    let scene_token = scene.as_header_value();
    let mut seen_names = HashSet::new();
    let mut candidates = Vec::new();

    for dir in skills_dirs {
        collect_dir_candidates(
            dir,
            scene_token,
            &query_terms,
            &mut seen_names,
            &mut candidates,
        );
    }

    candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));

    let mut selected = Vec::new();
    let mut remaining_chars = max_total_chars;

    for mut item in candidates.into_iter().take(max_snippets) {
        if remaining_chars == 0 {
            break;
        }
        if let Some(scrub) = redact {
            item.name = scrub(&item.name);
            item.description = scrub(&item.description);
            item.excerpt = scrub(&item.excerpt);
        }

        let item_budget = remaining_chars.min(MAX_SINGLE_EXCERPT_CHARS);
        item.excerpt = truncate_chars(&item.excerpt, item_budget);
        let used = item.excerpt.chars().count();
        remaining_chars = remaining_chars.saturating_sub(used);
        selected.push(item);
    }

    selected
}

fn collect_dir_candidates(
    dir: &Path,
    scene_token: &str,
    query_terms: &[String],
    seen_names: &mut HashSet<String>,
    out: &mut Vec<SkillSnippet>,
) {
    if !dir.exists() {
        return;
    }
    let Ok(canon_root) = std::fs::canonicalize(dir) else {
        return;
    };
    if !canon_root.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&canon_root) else {
        return;
    };

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(skill_name) = file_name.to_str() else {
            continue;
        };
        if !is_valid_skill_dir_name(skill_name) {
            continue;
        }
        let skill_dir = entry.path();
        let Ok(canon_dir) = std::fs::canonicalize(&skill_dir) else {
            continue;
        };
        if !canon_dir.starts_with(&canon_root) || !canon_dir.is_dir() {
            continue;
        }
        let skill_file = canon_dir.join("SKILL.md");
        let Ok(canon_file) = std::fs::canonicalize(&skill_file) else {
            continue;
        };
        if !canon_file.starts_with(&canon_root) || !canon_file.is_file() {
            continue;
        }
        if !seen_names.insert(skill_name.to_string()) {
            continue;
        }

        let Some(raw_md) = read_bounded_utf8(&canon_file, MAX_SKILL_FILE_BYTES) else {
            continue;
        };
        let (description, body) = parse_frontmatter_and_body(&raw_md);
        let score = score_skill(skill_name, &description, &body, scene_token, query_terms);
        if score == 0 {
            continue;
        }

        let excerpt = build_excerpt(&description, &body);
        out.push(SkillSnippet {
            name: skill_name.to_string(),
            description,
            excerpt,
            score,
        });
    }
}

fn is_valid_skill_dir_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    if name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains(':')
    {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(max_bytes.min(16 * 1024));
    file.take(u64::try_from(max_bytes).unwrap_or(u64::MAX))
        .read_to_end(&mut buf)
        .ok()?;
    match std::str::from_utf8(&buf) {
        Ok(valid) => Some(valid.to_string()),
        Err(err) if err.error_len().is_none() => {
            buf.truncate(err.valid_up_to());
            String::from_utf8(buf).ok()
        }
        Err(_) => None,
    }
}

fn parse_frontmatter_and_body(markdown: &str) -> (String, String) {
    let normalized = markdown.replace("\r\n", "\n");
    if let Some(rest) = normalized.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---") {
            let yaml_block = &rest[..end_idx];
            let body = rest[end_idx + 4..].trim().to_string();
            let desc = extract_yaml_description(yaml_block).unwrap_or_default();
            return (desc, body);
        }
    }
    (String::new(), normalized.trim().to_string())
}

fn extract_yaml_description(yaml_block: &str) -> Option<String> {
    for line in yaml_block.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("description:") {
            let unquoted = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !unquoted.is_empty() {
                return Some(truncate_chars(unquoted, 240));
            }
        }
    }
    None
}

fn extract_query_terms(query_text: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "the", "and", "for", "with", "this", "that", "from", "into", "please", "check", "what",
        "when", "where", "how",
    ];
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for raw in query_text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
    {
        let lower = raw.trim_matches('-').to_ascii_lowercase();
        if lower.len() < 3 || STOP_WORDS.contains(&lower.as_str()) {
            continue;
        }
        if seen.insert(lower.clone()) {
            terms.push(lower);
        }
    }
    terms
}

fn score_skill(
    name: &str,
    description: &str,
    body: &str,
    scene_token: &str,
    query_terms: &[String],
) -> usize {
    let header_lower = format!(
        "{} {}",
        name.to_ascii_lowercase(),
        description.to_ascii_lowercase()
    );
    let body_lower = body.to_ascii_lowercase();

    let mut score = 0usize;
    let mut matched_term = false;

    for term in query_terms {
        if header_lower.contains(term) {
            score += 3;
            matched_term = true;
        } else if body_lower.contains(term) {
            score += 1;
            matched_term = true;
        }
    }

    if matched_term && (header_lower.contains(scene_token) || body_lower.contains(scene_token)) {
        score += 2;
    }

    score
}

fn build_excerpt(description: &str, body: &str) -> String {
    if description.is_empty() {
        truncate_chars(body.trim(), MAX_SINGLE_EXCERPT_CHARS)
    } else if body.is_empty() {
        description.to_string()
    } else {
        let combined = format!("{description}\n{}", body.trim());
        truncate_chars(&combined, MAX_SINGLE_EXCERPT_CHARS)
    }
}

pub(crate) fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::new();
    for ch in input.chars().take(max_chars.saturating_sub(1)) {
        out.push(ch);
    }
    out.push('…');
    out
}
