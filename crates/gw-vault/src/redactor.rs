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
    #[must_use]
    pub fn redact_and_count(&self, input: &str) -> (String, u64) {
        let guard = self.inner.state.load();
        let Some(automaton) = &guard.automaton else {
            return (input.to_string(), 0);
        };
        let mut count: u64 = 0;
        let mut output = String::with_capacity(input.len());
        automaton.replace_all_with(input, &mut output, |_, _, dst| {
            count += 1;
            dst.push_str(REDACTION_MARKER);
            true
        });
        (output, count)
    }

    /// Creates a stateful streaming scrubber holding a bounded overlap tail across arbitrary chunk boundaries.
    #[must_use]
    pub fn new_stream_scrubber(&self) -> StreamingRedactor {
        StreamingRedactor {
            redactor: self.clone(),
            tail: String::new(),
            redactions_count: 0,
        }
    }
}

/// Stateful streaming scrubber preserving a bounded overlap tail of `max_secret_len.saturating_sub(1)` bytes.
#[derive(Debug, Clone)]
pub struct StreamingRedactor {
    redactor: SecretRedactor,
    tail: String,
    redactions_count: u64,
}

impl StreamingRedactor {
    /// Pushes an arbitrary chunk and returns the safe, already-scrubbed UTF-8 prefix.
    pub fn push_str(&mut self, chunk: &str) -> String {
        if !chunk.is_empty() {
            self.tail.push_str(chunk);
        }
        let guard = self.redactor.inner.state.load();
        let holdback = guard.max_secret_len.saturating_sub(1);
        if let Some(automaton) = &guard.automaton {
            let mut scrubbed = String::with_capacity(self.tail.len());
            automaton.replace_all_with(&self.tail, &mut scrubbed, |_, _, dst| {
                self.redactions_count += 1;
                dst.push_str(REDACTION_MARKER);
                true
            });
            self.tail = scrubbed;
        }

        if holdback == 0 {
            return std::mem::take(&mut self.tail);
        }
        if self.tail.len() <= holdback {
            return String::new();
        }

        let mut split_at = self.tail.len().saturating_sub(holdback);
        split_at = adjust_split_for_utf8_and_marker(&self.tail, split_at);

        if split_at == 0 {
            return String::new();
        }

        let emitted = self.tail[..split_at].to_string();
        self.tail.drain(..split_at);
        emitted
    }

    /// Flushes and scrubs any remaining buffered tail at stream EOF (`[DONE]` or close).
    #[must_use]
    pub fn finish(mut self) -> (String, u64) {
        if self.tail.is_empty() {
            return (String::new(), self.redactions_count);
        }
        let (scrubbed, count) = self.redactor.redact_and_count(&self.tail);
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

fn adjust_split_for_utf8_and_marker(buf: &str, mut split_at: usize) -> usize {
    while split_at > 0 && !buf.is_char_boundary(split_at) {
        split_at -= 1;
    }
    if split_at == 0 {
        return 0;
    }
    // Never bisect an already-emitted REDACTION_MARKER across a chunk boundary.
    let marker_len = REDACTION_MARKER.len();
    let mut search_start = split_at.saturating_sub(marker_len.saturating_sub(1));
    while search_start > 0 && !buf.is_char_boundary(search_start) {
        search_start -= 1;
    }
    for (rel_idx, _) in buf[search_start..].match_indices(REDACTION_MARKER) {
        let marker_start = search_start + rel_idx;
        let marker_end = marker_start + marker_len;
        if split_at > marker_start && split_at < marker_end {
            split_at = marker_start;
            break;
        }
        if marker_start >= split_at {
            break;
        }
    }
    split_at
}
