use std::sync::{Arc, Mutex};

use aho_corasick::{AhoCorasick, MatchKind};
use arc_swap::ArcSwap;
use gw_core::ChatMessageIr;
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::EnterpriseError;
use crate::pseudonym_session::{
    escape_json_string_content, floor_char_boundary, PseudonymSession, SessionBuilder,
};

/// Category of sensitive business token determining syntax-preserving placeholder shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PseudonymRuleKind {
    /// Internal business identifier, table name, or symbol (`gw_ident_0001`).
    Identifier,
    /// Internal domain or hostname (`gw_dom_0001.example`).
    Domain,
}

#[derive(Clone)]
pub(crate) struct RegisteredRule {
    pub(crate) pattern: String,
    pub(crate) kind: PseudonymRuleKind,
    pub(crate) is_dynamic: bool,
}

struct PseudonymizerState {
    automaton: Option<AhoCorasick>,
    rules: Vec<RegisteredRule>,
    dynamic_count: usize,
}

struct ReversiblePseudonymizerInner {
    state: ArcSwap<PseudonymizerState>,
    write_lock: Mutex<()>,
}

/// Thread-safe, lock-free outbound `Reversible Pseudonymization` engine (`ArcSwap` + `AhoCorasick`).
#[derive(Clone)]
pub struct ReversiblePseudonymizer {
    inner: Arc<ReversiblePseudonymizerInner>,
}

impl Default for ReversiblePseudonymizer {
    fn default() -> Self {
        Self::empty()
    }
}

impl std::fmt::Debug for ReversiblePseudonymizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.inner.state.load();
        f.debug_struct("ReversiblePseudonymizer")
            .field("pattern_count", &state.rules.len())
            .field("approved_dynamic_rules_count", &state.dynamic_count)
            .finish_non_exhaustive()
    }
}

impl ReversiblePseudonymizer {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(ReversiblePseudonymizerInner {
                state: ArcSwap::from_pointee(PseudonymizerState {
                    automaton: None,
                    rules: Vec::new(),
                    dynamic_count: 0,
                }),
                write_lock: Mutex::new(()),
            }),
        }
    }

    /// Initializes a [`ReversiblePseudonymizer`] from static `sensitive_literals` and `sensitive_domains`.
    /// Rejects empty or control-character (`0x00..=0x1F`) tokens Fail-Closed.
    pub fn new<L, D, S1, S2>(
        sensitive_literals: L,
        sensitive_domains: D,
    ) -> Result<Self, EnterpriseError>
    where
        L: IntoIterator<Item = S1>,
        D: IntoIterator<Item = S2>,
        S1: Into<String>,
        S2: Into<String>,
    {
        let mut rules: Vec<RegisteredRule> = Vec::new();
        append_validated_rules(
            &mut rules,
            sensitive_literals,
            PseudonymRuleKind::Identifier,
        )?;
        append_validated_rules(&mut rules, sensitive_domains, PseudonymRuleKind::Domain)?;
        let state = build_pseudonymizer_state(rules)?;
        Ok(Self {
            inner: Arc::new(ReversiblePseudonymizerInner {
                state: ArcSwap::from_pointee(state),
                write_lock: Mutex::new(()),
            }),
        })
    }

    /// Hot-registers an approved dynamic `pseudonym_rule` atomically without blocking active readers.
    pub fn register_rule(
        &self,
        kind: PseudonymRuleKind,
        pattern: &str,
    ) -> Result<(), EnterpriseError> {
        validate_pseudonym_pattern(pattern)?;
        let _guard = self.inner.write_lock.lock().map_err(|_| {
            EnterpriseError::PseudonymRuleRejected("pseudonymizer write lock poisoned".to_string())
        })?;
        let current = self.inner.state.load();
        if current.rules.iter().any(|r| r.pattern == pattern) {
            return Ok(());
        }
        let mut next_rules = current.rules.clone();
        next_rules.push(RegisteredRule {
            pattern: pattern.to_string(),
            kind,
            is_dynamic: true,
        });
        let next_state = build_pseudonymizer_state(next_rules)?;
        self.inner.state.store(Arc::new(next_state));
        Ok(())
    }

    #[must_use]
    pub fn pattern_count(&self) -> usize {
        self.inner.state.load().rules.len()
    }

    #[must_use]
    pub fn approved_dynamic_rules_count(&self) -> usize {
        self.inner.state.load().dynamic_count
    }

    /// Executes the 3-step outbound sanitization pass across `messages`.
    #[must_use]
    pub fn pseudonymize_messages(
        &self,
        messages: &mut [ChatMessageIr],
        skip_leading_system_prefix_bytes: usize,
        redactor: &SecretRedactor,
    ) -> PseudonymSession {
        let state = self.inner.state.load();
        let mut builder = SessionBuilder::default();

        for (idx, msg) in messages.iter_mut().enumerate() {
            let skip_bytes = if idx == 0 && (msg.role == "system" || msg.role == "developer") {
                skip_leading_system_prefix_bytes
            } else {
                0
            };

            sanitize_message_content(&mut msg.content, skip_bytes, redactor, &state, &mut builder);

            if let Some(ref mut reasoning) = msg.reasoning_content {
                *reasoning = sanitize_dynamic_span(reasoning, redactor, &state, &mut builder);
            }

            if let Some(ref mut calls) = msg.tool_calls {
                for call in calls.iter_mut() {
                    if let Some(args_val) = call
                        .get_mut("function")
                        .and_then(|f| f.get_mut("arguments"))
                    {
                        if let Some(raw_args) = args_val.as_str() {
                            let sanitized = sanitize_json_arguments_str(
                                raw_args,
                                redactor,
                                &state,
                                &mut builder,
                            );
                            *args_val = Value::String(sanitized);
                        }
                    }
                }
            }
        }

        builder.build()
    }
}

fn append_validated_rules<I, S>(
    rules: &mut Vec<RegisteredRule>,
    patterns: I,
    kind: PseudonymRuleKind,
) -> Result<(), EnterpriseError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    for raw in patterns {
        let pat = raw.into();
        validate_pseudonym_pattern(&pat)?;
        if !rules.iter().any(|r| r.pattern == pat) {
            rules.push(RegisteredRule {
                pattern: pat,
                kind,
                is_dynamic: false,
            });
        }
    }
    Ok(())
}

fn validate_pseudonym_pattern(pattern: &str) -> Result<(), EnterpriseError> {
    if pattern.is_empty() {
        return Err(EnterpriseError::PseudonymRuleRejected(
            "pseudonym pattern must not be empty".to_string(),
        ));
    }
    if pattern.bytes().any(|b| b <= 0x1F) {
        return Err(EnterpriseError::PseudonymRuleRejected(
            "pseudonym pattern must be single-line without ASCII control characters (0x00..=0x1F)"
                .to_string(),
        ));
    }
    Ok(())
}

fn build_pseudonymizer_state(
    rules: Vec<RegisteredRule>,
) -> Result<PseudonymizerState, EnterpriseError> {
    let dynamic_count = rules.iter().filter(|r| r.is_dynamic).count();
    let automaton = if rules.is_empty() {
        None
    } else {
        let patterns: Vec<&str> = rules.iter().map(|r| r.pattern.as_str()).collect();
        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(&patterns)
            .map_err(|err| {
                EnterpriseError::PseudonymRuleRejected(format!("aho-corasick build failed: {err}"))
            })?;
        Some(ac)
    };
    Ok(PseudonymizerState {
        automaton,
        rules,
        dynamic_count,
    })
}

fn sanitize_str_after_prefix(
    text: &mut String,
    skip_bytes: usize,
    redactor: &SecretRedactor,
    state: &PseudonymizerState,
    builder: &mut SessionBuilder,
) -> usize {
    let split_at = floor_char_boundary(text, skip_bytes.min(text.len()));
    if split_at < text.len() {
        let sanitized_suffix = sanitize_dynamic_span(&text[split_at..], redactor, state, builder);
        if split_at == 0 {
            *text = sanitized_suffix;
        } else {
            text.truncate(split_at);
            text.push_str(&sanitized_suffix);
        }
    }
    split_at
}

fn sanitize_message_content(
    content: &mut Value,
    skip_bytes: usize,
    redactor: &SecretRedactor,
    state: &PseudonymizerState,
    builder: &mut SessionBuilder,
) {
    match content {
        Value::String(ref mut text) => {
            sanitize_str_after_prefix(text, skip_bytes, redactor, state, builder);
        }
        Value::Array(ref mut parts) => {
            let mut remaining_skip = skip_bytes;
            for part in parts.iter_mut() {
                if part.get("type").and_then(Value::as_str) != Some("text") {
                    continue;
                }
                if let Some(Value::String(ref mut part_text)) = part.get_mut("text") {
                    let skipped = sanitize_str_after_prefix(
                        part_text,
                        remaining_skip,
                        redactor,
                        state,
                        builder,
                    );
                    remaining_skip = remaining_skip.saturating_sub(skipped);
                }
            }
        }
        _ => {}
    }
}

enum JsonLexSegment<'a> {
    Verbatim(&'a str),
    StringLiteral(String),
}

fn lex_json_string_literals(raw: &str) -> Option<Vec<JsonLexSegment<'_>>> {
    serde_json::from_str::<serde::de::IgnoredAny>(raw).ok()?;
    let bytes = raw.as_bytes();
    let mut segments = Vec::new();
    let mut cursor = 0_usize;
    let mut i = 0_usize;

    while i < bytes.len() {
        if bytes[i] == b'"' {
            if i > cursor {
                segments.push(JsonLexSegment::Verbatim(&raw[cursor..i]));
            }
            let quote_start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => {
                        closed = true;
                        break;
                    }
                    _ => i += 1,
                }
            }
            if !closed || i >= bytes.len() {
                return None;
            }
            let literal_slice = &raw[quote_start..=i];
            let unescaped: String = serde_json::from_str(literal_slice).ok()?;
            segments.push(JsonLexSegment::StringLiteral(unescaped));
            i += 1;
            cursor = i;
        } else {
            i += 1;
        }
    }

    if cursor < bytes.len() {
        segments.push(JsonLexSegment::Verbatim(&raw[cursor..]));
    }
    Some(segments)
}

fn sanitize_json_arguments_str(
    raw_args: &str,
    redactor: &SecretRedactor,
    state: &PseudonymizerState,
    builder: &mut SessionBuilder,
) -> String {
    let Some(segments) = lex_json_string_literals(raw_args) else {
        return sanitize_dynamic_span(raw_args, redactor, state, builder);
    };
    let mut out = String::with_capacity(raw_args.len());
    for seg in segments {
        match seg {
            JsonLexSegment::Verbatim(verbatim) => out.push_str(verbatim),
            JsonLexSegment::StringLiteral(unescaped) => {
                let sanitized = sanitize_dynamic_span(&unescaped, redactor, state, builder);
                out.push('"');
                out.push_str(&escape_json_string_content(&sanitized));
                out.push('"');
            }
        }
    }
    out
}

fn sanitize_dynamic_span(
    raw: &str,
    redactor: &SecretRedactor,
    state: &PseudonymizerState,
    builder: &mut SessionBuilder,
) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let scrubbed = redactor.redact(raw);
    let Some(automaton) = &state.automaton else {
        return scrubbed;
    };

    let mut out = String::with_capacity(scrubbed.len());
    let mut cursor = 0_usize;
    while cursor < scrubbed.len() {
        let slice = &scrubbed[cursor..];
        if let Some(rel_marker) = slice.find(REDACTION_MARKER) {
            let marker_start = cursor + rel_marker;
            let marker_end = marker_start + REDACTION_MARKER.len();
            let before_marker = &scrubbed[cursor..marker_start];
            if !before_marker.is_empty() {
                builder.replace_in_slice(automaton, &state.rules, before_marker, &mut out);
            }
            out.push_str(REDACTION_MARKER);
            cursor = marker_end;
        } else {
            builder.replace_in_slice(automaton, &state.rules, slice, &mut out);
            break;
        }
    }
    out
}
