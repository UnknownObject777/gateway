use gw_core::ChatMessageIr;
use serde_json::Value;

use crate::folding::{contains_token_excluding_zero, has_nonzero_exit_code};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CallSignature {
    messages_len: usize,
    trailing_count: usize,
    tool_call_ids: Vec<Option<String>>,
    hash_a: u64,
    hash_b: u64,
}

pub(super) fn trailing_tool_messages(messages: &[ChatMessageIr]) -> &[ChatMessageIr] {
    let split = messages
        .iter()
        .rposition(|m| m.role != "tool")
        .map_or(0, |idx| idx + 1);
    &messages[split..]
}

pub(super) fn compute_call_signature(
    messages_len: usize,
    trailing: &[ChatMessageIr],
) -> CallSignature {
    let mut hash_a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut hash_b: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut tool_call_ids = Vec::with_capacity(trailing.len());

    for msg in trailing {
        tool_call_ids.push(msg.tool_call_id.clone());
        let text = extract_message_text(&msg.content);
        let serialized = if text.is_empty() {
            msg.content.to_string()
        } else {
            text
        };
        let normalized = normalize_blob_tokens(&serialized);
        if let Some(tool_call_id) = &msg.tool_call_id {
            fnv_mix(&mut hash_a, tool_call_id.as_bytes());
            fnv_mix(&mut hash_b, tool_call_id.as_bytes());
        }
        fnv_mix(&mut hash_a, &[0xfe]);
        fnv_mix(&mut hash_b, &[0xfe]);
        fnv_mix(&mut hash_a, normalized.as_bytes());
        fnv_mix(&mut hash_b, normalized.as_bytes());
        fnv_mix(&mut hash_b, &[0xff]);
    }

    CallSignature {
        messages_len,
        trailing_count: trailing.len(),
        tool_call_ids,
        hash_a,
        hash_b,
    }
}

pub(super) fn collect_failure_fingerprints(trailing: &[ChatMessageIr]) -> Vec<String> {
    let mut fps = Vec::new();
    for msg in trailing {
        let text = extract_message_text(&msg.content);
        if is_tool_failure(&text, &msg.content) {
            fps.push(normalize_error_fingerprint(&text, &msg.content));
        }
    }
    fps
}

fn is_blob_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn normalize_blob_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i..].starts_with(b"blob_")
            && i.checked_sub(1)
                .is_none_or(|prev| !bytes[prev].is_ascii_alphanumeric() && bytes[prev] != b'_')
            && bytes.get(i + 5).is_some_and(|&b| is_blob_token_char(b))
        {
            out.push_str(&input[last..i]);
            out.push_str("blob_<id>");
            i += 5;
            while i < bytes.len() && is_blob_token_char(bytes[i]) {
                i += 1;
            }
            last = i;
        } else {
            i += 1;
        }
    }

    out.push_str(&input[last..]);
    out
}

fn fnv_mix(state: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *state ^= u64::from(b);
        *state = state.wrapping_mul(0x0100_0000_01b3);
    }
}

fn extract_message_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => map
            .get("content")
            .map(extract_message_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| content.to_string()),
        _ => String::new(),
    }
}

fn is_tool_failure(text: &str, raw_content: &Value) -> bool {
    if let Value::Object(map) = raw_content {
        if map.get("isError").and_then(Value::as_bool) == Some(true)
            || map.get("is_error").and_then(Value::as_bool) == Some(true)
        {
            return true;
        }
    }

    let lower = text.to_ascii_lowercase();
    if lower.contains("\"iserror\":true")
        || lower.contains("\"iserror\": true")
        || lower.contains("\"is_error\":true")
        || lower.contains("\"is_error\": true")
        || lower.contains("panicked")
        || lower.contains("traceback")
        || lower.contains("gateway_lock_denied")
        || lower.contains("exception")
        || lower.contains("fatal")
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

fn extract_folded_diagnostics(source: &str) -> Option<&str> {
    const MARKER: &str = "--- EXTRACTED ERRORS/WARNINGS ---\n";
    if !source.starts_with("[GATEWAY_FOLDED_LOG ") {
        return None;
    }
    let start = source.find(MARKER)? + MARKER.len();
    let rest = &source[start..];
    let end = rest
        .find("\n--- TAIL (lines ")
        .or_else(|| rest.find("\nUse inspect_archived_log(blob_id=\""))
        .unwrap_or(rest.len());
    let section = rest[..end].trim();
    if section.is_empty() {
        None
    } else {
        Some(section)
    }
}

fn normalize_error_fingerprint(text: &str, raw_content: &Value) -> String {
    let source = if text.is_empty() {
        raw_content.to_string()
    } else {
        text.to_string()
    };
    let effective = extract_folded_diagnostics(&source).unwrap_or(&source);
    let lower = effective.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(lower.len());
    let mut i = 0;

    while i < bytes.len() {
        if let Some(ts_len) = match_iso_timestamp(bytes, i) {
            i += ts_len;
            continue;
        }

        if bytes[i..].starts_with(b"0x")
            && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
            && i.checked_sub(1)
                .is_none_or(|prev| !bytes[prev].is_ascii_alphanumeric())
        {
            out.push_str("<hex>");
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            continue;
        }

        if bytes[i..].starts_with(b"blob_")
            && bytes
                .get(i + 5)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        {
            out.push_str("<blob>");
            i += 5;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
            {
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'l'
            && i.checked_sub(1)
                .is_none_or(|prev| !bytes[prev].is_ascii_alphanumeric())
        {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && bytes.get(j) == Some(&b':') {
                out.push_str("l<n>:");
                i = j + 1;
                continue;
            }
        }

        if bytes[i].is_ascii_digit() {
            let prev_is_alpha = i
                .checked_sub(1)
                .is_some_and(|prev| bytes[prev].is_ascii_alphabetic());
            if prev_is_alpha {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    out.push(char::from(bytes[i]));
                    i += 1;
                }
            } else {
                out.push_str("<n>");
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            continue;
        }

        if bytes[i].is_ascii_whitespace() {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }

        let ch = lower[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }

    out.trim().to_string()
}

fn match_iso_timestamp(bytes: &[u8], start: usize) -> Option<usize> {
    if start + 19 > bytes.len() {
        return None;
    }
    let slice = &bytes[start..];
    let is_date_time = slice[0..4].iter().all(u8::is_ascii_digit)
        && slice[4] == b'-'
        && slice[5..7].iter().all(u8::is_ascii_digit)
        && slice[7] == b'-'
        && slice[8..10].iter().all(u8::is_ascii_digit)
        && (slice[10] == b't' || slice[10] == b' ')
        && slice[11..13].iter().all(u8::is_ascii_digit)
        && slice[13] == b':'
        && slice[14..16].iter().all(u8::is_ascii_digit)
        && slice[16] == b':'
        && slice[17..19].iter().all(u8::is_ascii_digit);

    if !is_date_time {
        return None;
    }

    let mut len = 19;
    if len < slice.len() && slice[len] == b'.' {
        let frac_start = len + 1;
        let mut frac_end = frac_start;
        while frac_end < slice.len() && slice[frac_end].is_ascii_digit() {
            frac_end += 1;
        }
        if frac_end > frac_start {
            len = frac_end;
        }
    }
    if len < slice.len() && slice[len] == b'z' {
        len += 1;
    } else if len + 6 <= slice.len()
        && (slice[len] == b'+' || slice[len] == b'-')
        && slice[len + 1..len + 3].iter().all(u8::is_ascii_digit)
        && slice[len + 3] == b':'
        && slice[len + 4..len + 6].iter().all(u8::is_ascii_digit)
    {
        len += 6;
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_blob_tokens_replaces_blob_ids_only() {
        let a = "[GATEWAY_FOLDED_LOG blob_id=blob_1111aaaa total_lines=250]\nUse inspect_archived_log(blob_id=\"blob_1111aaaa\") or GET /api/blobs/blob_1111aaaa";
        let b = "[GATEWAY_FOLDED_LOG blob_id=blob_2222bbbb-cc total_lines=250]\nUse inspect_archived_log(blob_id=\"blob_2222bbbb-cc\") or GET /api/blobs/blob_2222bbbb-cc";
        assert_eq!(normalize_blob_tokens(a), normalize_blob_tokens(b));
        assert_eq!(normalize_blob_tokens("my_blob_keep"), "my_blob_keep");
    }

    #[test]
    fn normalize_error_fingerprint_normalizes_line_prefixes_and_preserves_alnum_versions() {
        let fp_l9 = normalize_error_fingerprint(
            "L9: error[E0308] v2 sha256 http2 url2: failed",
            &Value::Null,
        );
        let fp_l42 = normalize_error_fingerprint(
            "L42: error[E0308] v2 sha256 http2 url2: failed",
            &Value::Null,
        );
        let fp_l120 = normalize_error_fingerprint(
            "L120: error[E0308] v2 sha256 http2 url2: failed",
            &Value::Null,
        );
        assert_eq!(fp_l9, fp_l42);
        assert_eq!(fp_l42, fp_l120);
        assert!(fp_l9.starts_with("l<n>: "));
        assert!(fp_l9.contains("v2"));
        assert!(fp_l9.contains("http2"));
        assert!(fp_l9.contains("url2:"));
        assert!(fp_l9.contains("sha256"));
    }
}
