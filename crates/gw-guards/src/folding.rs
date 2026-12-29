use std::fmt::Write as _;

use gw_core::ChatMessageIr;
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::archive::LogArchiveStore;
use crate::error::GuardError;

const FOLDED_LOG_PREFIX: &str = "[GATEWAY_FOLDED_LOG blob_id=";
const HEAD_LINE_COUNT: usize = 15;
const TAIL_LINE_COUNT: usize = 25;
const MAX_DIAGNOSTIC_LINES: usize = 40;
const MAX_EXCERPT_LINE_CHARS: usize = 512;

/// Summary metrics produced by [`fold_oversized_tool_messages`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldedMessageStats {
    pub messages_inspected: usize,
    pub messages_folded: usize,
    pub original_bytes: usize,
    pub folded_bytes: usize,
    pub blob_ids: Vec<String>,
}

/// Inspects inbound `role == "tool"` messages (string or `OpenAI` text-part arrays), archives
/// oversized payloads into `archive` after [`SecretRedactor`] scrubbing, and rewrites their
/// content into compact head/error/tail surgical summaries.
pub fn fold_oversized_tool_messages(
    messages: &mut [ChatMessageIr],
    workflow_run_id: Option<&str>,
    archive: &LogArchiveStore,
    redactor: &SecretRedactor,
) -> Result<FoldedMessageStats, GuardError> {
    let policy = archive.policy();
    let mut stats = FoldedMessageStats::default();

    for message in messages {
        if message.role != "tool" {
            continue;
        }
        stats.messages_inspected += 1;

        let Some(extracted) = extract_tool_text(&message.content) else {
            continue;
        };
        if extracted.starts_with(FOLDED_LOG_PREFIX) {
            continue;
        }

        let line_count = extracted.lines().count();
        let byte_len = extracted.len();
        if line_count <= policy.fold_max_lines && byte_len <= policy.fold_max_bytes {
            continue;
        }

        let archived = archive.archive_log(workflow_run_id, &extracted, redactor)?;
        let summary = build_surgical_summary(
            &archived.blob_id,
            archived.total_lines,
            archived.total_bytes,
            &archived.scrubbed_content,
        );

        stats.messages_folded += 1;
        stats.original_bytes += byte_len;
        stats.folded_bytes += summary.len();
        stats.blob_ids.push(archived.blob_id);

        replace_tool_text(&mut message.content, summary);
    }

    Ok(stats)
}

fn extract_tool_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let mut texts = Vec::new();
            for part in parts {
                if part.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                        texts.push(text);
                    }
                }
            }
            if texts.is_empty() {
                None
            } else {
                Some(texts.join("\n"))
            }
        }
        _ => None,
    }
}

fn replace_tool_text(content: &mut Value, summary: String) {
    match content {
        Value::String(_) => {
            *content = Value::String(summary);
        }
        Value::Array(parts) => {
            let mut new_parts = Vec::with_capacity(parts.len().max(1));
            let mut inserted = false;
            for part in parts.drain(..) {
                let is_text = part.get("type").and_then(Value::as_str) == Some("text")
                    && part.get("text").and_then(Value::as_str).is_some();
                if is_text {
                    if !inserted {
                        new_parts.push(json!({ "type": "text", "text": summary }));
                        inserted = true;
                    }
                } else {
                    new_parts.push(part);
                }
            }
            if !inserted {
                new_parts.push(json!({ "type": "text", "text": summary }));
            }
            *parts = new_parts;
        }
        _ => {}
    }
}

fn build_surgical_summary(
    blob_id: &str,
    total_lines: usize,
    total_bytes: usize,
    scrubbed_content: &str,
) -> String {
    let lines: Vec<&str> = scrubbed_content.lines().collect();
    let head_end = total_lines.min(HEAD_LINE_COUNT);
    let tail_start_1based =
        (head_end + 1).max(total_lines.saturating_sub(TAIL_LINE_COUNT - 1).max(1));

    let mut out = String::new();
    let _ = writeln!(
        out,
        "[GATEWAY_FOLDED_LOG blob_id={blob_id} total_lines={total_lines} total_bytes={total_bytes}]"
    );

    if head_end > 0 {
        let _ = writeln!(out, "--- HEAD (lines 1..={head_end}) ---");
        for line in lines.iter().take(head_end) {
            out.push_str(&truncate_chars(line, MAX_EXCERPT_LINE_CHARS));
            out.push('\n');
        }
    }

    let mut diagnostics = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if is_diagnostic_line(line) {
            let line_no = idx + 1;
            let prefix = format!("L{line_no}: ");
            let max_body = MAX_EXCERPT_LINE_CHARS.saturating_sub(prefix.chars().count());
            diagnostics.push(format!("{prefix}{}", truncate_chars(line, max_body)));
            if diagnostics.len() >= MAX_DIAGNOSTIC_LINES {
                break;
            }
        }
    }
    if !diagnostics.is_empty() {
        out.push_str("--- EXTRACTED ERRORS/WARNINGS ---\n");
        for diag in diagnostics {
            out.push_str(&diag);
            out.push('\n');
        }
    }

    if total_lines > 0 && tail_start_1based <= total_lines {
        let _ = writeln!(
            out,
            "--- TAIL (lines {tail_start_1based}..={total_lines}) ---"
        );
        for line in lines.iter().skip(tail_start_1based - 1) {
            out.push_str(&truncate_chars(line, MAX_EXCERPT_LINE_CHARS));
            out.push('\n');
        }
    }

    let _ = write!(
        out,
        "Use inspect_archived_log(blob_id=\"{blob_id}\", start_line=1, end_line=200) or GET /api/blobs/{blob_id}?start_line=1&end_line=200."
    );
    out
}

fn is_diagnostic_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("panicked")
        || lower.contains("traceback")
        || lower.contains("exception")
        || lower.contains("fatal")
        || lower.contains("gateway_lock_denied")
        || lower.contains("warning")
        || lower.contains("warn:")
        || lower.contains("warn[")
    {
        return true;
    }
    if contains_token_excluding_zero(&lower, "error")
        || contains_token_excluding_zero(&lower, "failed")
    {
        return true;
    }
    has_nonzero_exit_code(&lower)
}

pub(crate) fn contains_token_excluding_zero(lower: &str, needle: &str) -> bool {
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(needle) {
        let pos = search_from + rel;
        let prefix = lower[..pos].trim_end();
        let preceded_by_zero = prefix.ends_with('0')
            && prefix
                .as_bytes()
                .iter()
                .rev()
                .nth(1)
                .is_none_or(|b| !b.is_ascii_alphanumeric());
        let preceded_by_no = prefix.ends_with("no")
            && prefix
                .as_bytes()
                .iter()
                .rev()
                .nth(2)
                .is_none_or(|b| !b.is_ascii_alphanumeric());
        let preceded_by_without = prefix.ends_with("without")
            && prefix
                .as_bytes()
                .iter()
                .rev()
                .nth(7)
                .is_none_or(|b| !b.is_ascii_alphanumeric());

        if !preceded_by_zero && !preceded_by_no && !preceded_by_without {
            return true;
        }
        search_from = pos + needle.len();
    }
    false
}

pub(crate) fn has_nonzero_exit_code(lower: &str) -> bool {
    for marker in ["exit code", "exit status", "exited with code"] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(marker) {
            let after_start = search_from + rel + marker.len();
            let rest = lower[after_start..].trim_start_matches([':', ' ', '=']);
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() && digits != "0" {
                return true;
            }
            search_from = after_start;
        }
    }
    false
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = s.char_indices();
    if chars.nth(max_chars).is_some() {
        if max_chars <= 3 {
            let end_byte = s.char_indices().nth(max_chars).map_or(s.len(), |(b, _)| b);
            return s[..end_byte].to_string();
        }
        let keep = max_chars - 3;
        let end_byte = s.char_indices().nth(keep).map_or(s.len(), |(b, _)| b);
        let mut out = String::with_capacity(end_byte + 3);
        out.push_str(&s[..end_byte]);
        out.push_str("...");
        out
    } else {
        s.to_string()
    }
}
