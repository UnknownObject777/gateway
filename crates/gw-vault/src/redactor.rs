use std::sync::{Arc, Mutex};

use aho_corasick::{AhoCorasick, MatchKind};
use arc_swap::ArcSwap;

use crate::error::VaultError;

/// Canonical replacement token emitted whenever a managed secret is scrubbed.
pub const REDACTION_MARKER: &str = "[GATEWAY_REDACTED_SECRET]";
/// Minimum secret length eligible for automatic scrubbing.
pub const MIN_REDACTABLE_SECRET_LEN: usize = 8;

#[derive(Debug)]
struct RedactorState {
    automaton: Option<AhoCorasick>,
    patterns: Vec<String>,
    max_secret_len: usize,
}

#[derive(Debug)]
struct SecretRedactorInner {
    state: ArcSwap<RedactorState>,
    write_lock: Mutex<()>,
}

/// Thread-safe, lock-free Aho-Corasick redactor replacing managed secrets with `[GATEWAY_REDACTED_SECRET]`.
#[derive(Debug, Clone)]
pub struct SecretRedactor {
    inner: Arc<SecretRedactorInner>,
}

impl Default for SecretRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretRedactor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(SecretRedactorInner {
                state: ArcSwap::from_pointee(RedactorState {
                    automaton: None,
                    patterns: Vec::new(),
                    max_secret_len: 0,
                }),
                write_lock: Mutex::new(()),
            }),
        }
    }

    /// Registers a secret value for outbound/inbound scrubbing (ignores values shorter than 8 bytes).
    pub fn register_secret(&self, secret: &str) -> Result<(), VaultError> {
        if secret.len() < MIN_REDACTABLE_SECRET_LEN {
            return Ok(());
        }
        let _write_guard = self
            .inner
            .write_lock
            .lock()
            .map_err(|_| VaultError::Backend("redactor write lock poisoned".to_string()))?;
        let current = self.inner.state.load();
        if current.patterns.iter().any(|p| p == secret) {
            return Ok(());
        }
        let mut next_patterns = current.patterns.clone();
        next_patterns.push(secret.to_string());
        let max_secret_len = next_patterns.iter().map(String::len).max().unwrap_or(0);
        let automaton = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(&next_patterns)
            .map_err(|err| VaultError::Backend(format!("aho-corasick build failed: {err}")))?;
        self.inner.state.store(Arc::new(RedactorState {
            automaton: Some(automaton),
            patterns: next_patterns,
            max_secret_len,
        }));
        Ok(())
    }

    /// Returns the maximum registered secret byte length (`0` when empty).
    #[must_use]
    pub fn max_secret_len(&self) -> usize {
        self.inner.state.load().max_secret_len
    }

    /// Replaces all registered secret patterns in `input` with `[GATEWAY_REDACTED_SECRET]`.
    #[must_use]
    pub fn redact(&self, input: &str) -> String {
        self.redact_and_count(input).0
    }

    /// Replaces all registered secret patterns in `input` and returns `(scrubbed, replacement_count)`.
    /// Preserves existing `REDACTION_MARKER` spans intact so repeated invocations are idempotent.
    #[must_use]
    pub fn redact_and_count(&self, input: &str) -> (String, u64) {
        let guard = self.inner.state.load();
        let Some(automaton) = &guard.automaton else {
            return (input.to_string(), 0);
        };
        let mut count: u64 = 0;
        let mut output = String::with_capacity(input.len());
        let mut cursor = 0usize;
        while cursor < input.len() {
            let search_slice = &input[cursor..];
            if let Some(rel_marker) = search_slice.find(REDACTION_MARKER) {
                let marker_start = cursor + rel_marker;
                let marker_end = marker_start + REDACTION_MARKER.len();
                let prefix = &input[cursor..marker_start];
                if !prefix.is_empty() {
                    automaton.replace_all_with(prefix, &mut output, |_, _, dst| {
                        count += 1;
                        dst.push_str(REDACTION_MARKER);
                        true
                    });
                }
                output.push_str(REDACTION_MARKER);
                cursor = marker_end;
            } else {
                automaton.replace_all_with(search_slice, &mut output, |_, _, dst| {
                    count += 1;
                    dst.push_str(REDACTION_MARKER);
                    true
                });
                break;
            }
        }
        (output, count)
    }

    /// Creates a stateful streaming scrubber holding raw pending input across arbitrary chunk boundaries.
    #[must_use]
    pub fn new_stream_scrubber(&self) -> StreamingRedactor {
        StreamingRedactor {
            redactor: self.clone(),
            pending: String::new(),
            redactions_count: 0,
        }
    }
}

/// Stateful streaming scrubber preserving raw unredacted pending input of up to `max_secret_len.saturating_sub(1)` bytes.
#[derive(Debug, Clone)]
pub struct StreamingRedactor {
    redactor: SecretRedactor,
    pending: String,
    redactions_count: u64,
}

impl StreamingRedactor {
    /// Pushes an arbitrary chunk and returns the safe, already-scrubbed UTF-8 prefix.
    pub fn push_str(&mut self, chunk: &str) -> String {
        if !chunk.is_empty() {
            self.pending.push_str(chunk);
        }
        let state = self.redactor.inner.state.load();
        let Some(automaton) = &state.automaton else {
            let limit = floor_char_boundary(&self.pending, self.pending.len());
            if limit == 0 {
                return String::new();
            }
            let emitted = self.pending[..limit].to_string();
            self.pending.drain(..limit);
            return emitted;
        };

        let holdback = state
            .max_secret_len
            .max(REDACTION_MARKER.len())
            .saturating_sub(1);
        let mut out = String::new();
        let mut cursor = 0usize;

        // Preserve any complete REDACTION_MARKER spans already present in raw input verbatim,
        // scrubbing only the non-marker spans before them.
        while let Some(rel_marker) = self.pending[cursor..].find(REDACTION_MARKER) {
            let marker_start = cursor + rel_marker;
            let marker_end = marker_start + REDACTION_MARKER.len();
            let prefix = &self.pending[cursor..marker_start];
            if !prefix.is_empty() {
                automaton.replace_all_with(prefix, &mut out, |_, _, dst| {
                    self.redactions_count += 1;
                    dst.push_str(REDACTION_MARKER);
                    true
                });
            }
            out.push_str(REDACTION_MARKER);
            cursor = marker_end;
        }

        let tail = &self.pending[cursor..];
        let safe_limit = floor_char_boundary(tail, tail.len().saturating_sub(holdback));
        let partial_marker_start = earliest_partial_marker_start(tail);
        let safe_flush_limit = safe_limit.min(floor_char_boundary(tail, partial_marker_start));

        let mut tail_cursor = 0usize;
        let mut held_at_tentative = false;

        for m in automaton.find_iter(tail) {
            if m.end() <= partial_marker_start && m.start() + state.max_secret_len <= tail.len() {
                out.push_str(&tail[tail_cursor..m.start()]);
                out.push_str(REDACTION_MARKER);
                self.redactions_count += 1;
                tail_cursor = m.end();
            } else {
                // A longer overlapping/shifted secret or an incomplete REDACTION_MARKER prefix
                // may complete in a subsequent chunk; never flush past `safe_flush_limit`.
                let flush_to = floor_char_boundary(tail, m.start().min(safe_flush_limit));
                if flush_to > tail_cursor {
                    out.push_str(&tail[tail_cursor..flush_to]);
                    tail_cursor = flush_to;
                }
                held_at_tentative = true;
                break;
            }
        }

        if !held_at_tentative && safe_flush_limit > tail_cursor {
            out.push_str(&tail[tail_cursor..safe_flush_limit]);
            tail_cursor = safe_flush_limit;
        }

        let drain_to = cursor + tail_cursor;
        if drain_to > 0 {
            self.pending.drain(..drain_to);
        }
        out
    }

    /// Flushes and scrubs any remaining buffered tail at stream EOF (`[DONE]` or close).
    #[must_use]
    pub fn finish(mut self) -> (String, u64) {
        if self.pending.is_empty() {
            return (String::new(), self.redactions_count);
        }
        let (scrubbed, count) = self.redactor.redact_and_count(&self.pending);
        self.redactions_count += count;
        (scrubbed, self.redactions_count)
    }

    /// Flushes and returns only the scrubbed trailing text (convenience wrapper over [`Self::finish`]).
    #[must_use]
    pub fn finish_text(self) -> String {
        self.finish().0
    }

    /// Number of secret occurrences replaced so far in this stream.
    #[must_use]
    pub const fn redactions_count(&self) -> u64 {
        self.redactions_count
    }
}

fn earliest_partial_marker_start(tail: &str) -> usize {
    let min_start = tail.len().saturating_sub(REDACTION_MARKER.len() - 1);
    for idx in min_start..tail.len() {
        if tail.is_char_boundary(idx) && REDACTION_MARKER.starts_with(&tail[idx..]) {
            return idx;
        }
    }
    tail.len()
}

fn floor_char_boundary(buf: &str, mut idx: usize) -> usize {
    if idx >= buf.len() {
        return buf.len();
    }
    while idx > 0 && !buf.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}
