use std::collections::HashMap;
use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};
use gw_core::PseudonymRuleKind;
use gw_vault::REDACTION_MARKER;

use crate::pseudonym::RegisteredRule;

#[derive(Default)]
pub(crate) struct SessionBuilder {
    rule_to_placeholder: HashMap<usize, String>,
    placeholders: Vec<String>,
    originals: Vec<String>,
    dom_seq: usize,
    ident_seq: usize,
    outbound_replacements: u64,
}

impl SessionBuilder {
    pub(crate) fn replace_in_slice(
        &mut self,
        automaton: &AhoCorasick,
        rules: &[RegisteredRule],
        input: &str,
        dst: &mut String,
    ) {
        automaton.replace_all_with(input, dst, |mat, _, out| {
            let rule_idx = mat.pattern().as_usize();
            let placeholder = if let Some(existing) = self.rule_to_placeholder.get(&rule_idx) {
                existing.clone()
            } else {
                let rule = &rules[rule_idx];
                let assigned = match rule.kind {
                    PseudonymRuleKind::Domain => {
                        self.dom_seq += 1;
                        format!("gw_dom_{:04}.example", self.dom_seq)
                    }
                    PseudonymRuleKind::Literal => {
                        self.ident_seq += 1;
                        format!("gw_ident_{:04}", self.ident_seq)
                    }
                };
                self.rule_to_placeholder.insert(rule_idx, assigned.clone());
                self.placeholders.push(assigned.clone());
                self.originals.push(rule.pattern.clone());
                assigned
            };
            self.outbound_replacements += 1;
            out.push_str(&placeholder);
            true
        });
    }

    pub(crate) fn build(self) -> PseudonymSession {
        if self.placeholders.is_empty() {
            return PseudonymSession::default();
        }
        let max_placeholder_len = self.placeholders.iter().map(String::len).max().unwrap_or(0);
        let automaton = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(&self.placeholders)
            .ok();
        let json_escaped_originals = self
            .originals
            .iter()
            .map(|orig| escape_json_string_content(orig))
            .collect();
        PseudonymSession {
            inner: Some(Arc::new(PseudonymSessionInner {
                automaton,
                originals: self.originals,
                json_escaped_originals,
                max_placeholder_len,
                outbound_replacements: self.outbound_replacements,
            })),
        }
    }
}

struct PseudonymSessionInner {
    automaton: Option<AhoCorasick>,
    originals: Vec<String>,
    json_escaped_originals: Vec<String>,
    max_placeholder_len: usize,
    outbound_replacements: u64,
}

/// Per-request bidirectional placeholder mapping table produced by [`crate::ReversiblePseudonymizer::pseudonymize_messages`].
#[derive(Clone, Default)]
pub struct PseudonymSession {
    inner: Option<Arc<PseudonymSessionInner>>,
}

impl std::fmt::Debug for PseudonymSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PseudonymSession")
            .field("mapping_count", &self.mapping_count())
            .field("outbound_replacements", &self.outbound_replacements())
            .finish_non_exhaustive()
    }
}

impl PseudonymSession {
    #[must_use]
    pub fn mapping_count(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.originals.len())
    }

    #[must_use]
    pub fn outbound_replacements(&self) -> u64 {
        self.inner.as_ref().map_or(0, |s| s.outbound_replacements)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.mapping_count() == 0
    }

    /// Restores placeholders in plain text (`content` or `reasoning_content`).
    #[must_use]
    pub fn restore_text(&self, input: &str) -> (String, u64) {
        self.restore_with_mode(input, false)
    }

    /// Restores placeholders inside JSON-encoded `tool_calls[*].function.arguments`,
    /// escaping `"`, `\`, and `0x00..=0x1F` in restored values so JSON validity is preserved.
    #[must_use]
    pub fn restore_json_string_content(&self, input: &str) -> (String, u64) {
        self.restore_with_mode(input, true)
    }

    /// Creates a bounded sliding-window streaming restorer (`max_placeholder_len.saturating_sub(1)` holdback).
    #[must_use]
    pub fn new_stream_restorer(&self, json_escape_values: bool) -> StreamingPseudonymRestorer {
        StreamingPseudonymRestorer {
            session: self.clone(),
            pending: String::new(),
            json_escape_values,
            restorations_count: 0,
        }
    }

    fn restore_with_mode(&self, input: &str, json_escape_values: bool) -> (String, u64) {
        let Some(inner) = &self.inner else {
            return (input.to_string(), 0);
        };
        let Some(automaton) = &inner.automaton else {
            return (input.to_string(), 0);
        };
        let values = if json_escape_values {
            &inner.json_escaped_originals
        } else {
            &inner.originals
        };
        let mut count = 0_u64;
        let mut out = String::with_capacity(input.len());
        automaton.replace_all_with(input, &mut out, |mat, _, dst| {
            count += 1;
            dst.push_str(&values[mat.pattern().as_usize()]);
            true
        });
        (out, count)
    }
}

/// Stateful streaming restorer holding up to `max_placeholder_len.saturating_sub(1)` UTF-8 bytes
/// across arbitrary SSE chunk splits.
#[derive(Clone)]
pub struct StreamingPseudonymRestorer {
    session: PseudonymSession,
    pending: String,
    json_escape_values: bool,
    restorations_count: u64,
}

impl std::fmt::Debug for StreamingPseudonymRestorer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingPseudonymRestorer")
            .field("pending_bytes", &self.pending.len())
            .field("json_escape_values", &self.json_escape_values)
            .field("restorations_count", &self.restorations_count)
            .finish_non_exhaustive()
    }
}

impl StreamingPseudonymRestorer {
    /// Pushes an arbitrary UTF-8 stream chunk and returns the safe, already-restored prefix.
    pub fn push_str(&mut self, chunk: &str) -> String {
        if !chunk.is_empty() {
            self.pending.push_str(chunk);
        }
        let Some(inner) = &self.session.inner else {
            return std::mem::take(&mut self.pending);
        };
        let Some(automaton) = &inner.automaton else {
            return std::mem::take(&mut self.pending);
        };

        let holdback = inner.max_placeholder_len.saturating_sub(1);
        let raw_limit =
            floor_char_boundary(&self.pending, self.pending.len().saturating_sub(holdback));
        let safe_flush_limit = adjust_flush_limit_for_redaction_marker(&self.pending, raw_limit);
        let values = if self.json_escape_values {
            &inner.json_escaped_originals
        } else {
            &inner.originals
        };

        let mut out = String::new();
        let mut cursor = 0_usize;
        let mut held_at_tentative = false;

        for mat in automaton.find_iter(&self.pending) {
            if mat.start() + inner.max_placeholder_len <= self.pending.len() {
                out.push_str(&self.pending[cursor..mat.start()]);
                out.push_str(&values[mat.pattern().as_usize()]);
                self.restorations_count += 1;
                cursor = mat.end();
            } else {
                let flush_to =
                    floor_char_boundary(&self.pending, mat.start().min(safe_flush_limit));
                if flush_to > cursor {
                    out.push_str(&self.pending[cursor..flush_to]);
                    cursor = flush_to;
                }
                held_at_tentative = true;
                break;
            }
        }

        if !held_at_tentative && safe_flush_limit > cursor {
            out.push_str(&self.pending[cursor..safe_flush_limit]);
            cursor = safe_flush_limit;
        }
        if cursor > 0 {
            self.pending.drain(..cursor);
        }
        out
    }

    /// Flushes and restores any remaining buffered tail on tool-slot rotation or stream EOF.
    #[must_use]
    pub fn finish(mut self) -> (String, u64) {
        if self.pending.is_empty() {
            return (String::new(), self.restorations_count);
        }
        let (tail, count) = self
            .session
            .restore_with_mode(&self.pending, self.json_escape_values);
        self.restorations_count += count;
        (tail, self.restorations_count)
    }

    #[must_use]
    pub fn finish_text(self) -> String {
        self.finish().0
    }

    #[must_use]
    pub const fn restorations_count(&self) -> u64 {
        self.restorations_count
    }
}

pub(crate) fn escape_json_string_content(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0C' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) <= 0x1F => {
                let code = c as u32;
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{code:04x}"));
            }
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn floor_char_boundary(buf: &str, mut idx: usize) -> usize {
    if idx >= buf.len() {
        return buf.len();
    }
    while idx > 0 && !buf.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Ensures `StreamingPseudonymRestorer` never bisects `[GATEWAY_REDACTED_SECRET]` across chunks.
fn adjust_flush_limit_for_redaction_marker(buf: &str, mut limit: usize) -> usize {
    let mut search_from = 0usize;
    while let Some(rel) = buf[search_from..].find(REDACTION_MARKER) {
        let start = search_from + rel;
        let end = start + REDACTION_MARKER.len();
        if limit > start && limit < end {
            limit = end;
            break;
        }
        search_from = end;
    }
    let min_tail = buf.len().saturating_sub(REDACTION_MARKER.len() - 1);
    for idx in min_tail..buf.len() {
        if buf.is_char_boundary(idx) && REDACTION_MARKER.starts_with(&buf[idx..]) {
            limit = limit.min(idx);
            break;
        }
    }
    floor_char_boundary(buf, limit)
}
