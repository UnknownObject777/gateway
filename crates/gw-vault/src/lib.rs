//! `Credential Broker` seam (`SecretProvider`), `vault://` URI validation, and SIMD secret redaction.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use aho_corasick::AhoCorasick;
use arc_swap::ArcSwap;
use thiserror::Error;

/// Canonical replacement token emitted whenever a managed secret is scrubbed.
pub const REDACTION_MARKER: &str = "[GATEWAY_REDACTED_SECRET]";
const VAULT_SCHEME: &str = "vault://";
const MIN_REDACTABLE_SECRET_LEN: usize = 8;

/// Validated `vault://<key_name>` reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VaultUri {
    key_name: String,
}

impl VaultUri {
    /// Parses a `vault://<key_name>` URI (`^[a-z0-9][a-z0-9_-]{0,63}$`).
    pub fn parse(raw: &str) -> Result<Self, VaultError> {
        let Some(name) = raw.strip_prefix(VAULT_SCHEME) else {
            return Err(VaultError::InvalidUri(raw.to_string()));
        };
        if !is_valid_key_name(name) {
            return Err(VaultError::InvalidUri(raw.to_string()));
        }
        Ok(Self {
            key_name: name.to_string(),
        })
    }

    #[must_use]
    pub fn key_name(&self) -> &str {
        &self.key_name
    }
}

fn is_valid_key_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// Abstract secret storage backend seam (OS keyring in production, in-memory fake in tests).
pub trait SecretProvider: Send + Sync {
    fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError>;
    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError>;
    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError>;
}

/// Deterministic in-memory `SecretProvider` for unit and integration tests.
#[derive(Debug, Default)]
pub struct InMemorySecretProvider {
    entries: RwLock<HashMap<String, String>>,
}

impl InMemorySecretProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretProvider for InMemorySecretProvider {
    fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError> {
        let guard = self
            .entries
            .read()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        Ok(guard.get(key_name).cloned())
    }

    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("{VAULT_SCHEME}{key_name}")));
        }
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        guard.insert(key_name.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        guard.remove(key_name);
        Ok(())
    }
}

#[derive(Debug)]
struct RedactorState {
    automaton: Option<AhoCorasick>,
    patterns: Vec<String>,
    replacements: Vec<&'static str>,
}

/// Thread-safe, lock-free Aho-Corasick redactor replacing managed secrets with `[GATEWAY_REDACTED_SECRET]`.
#[derive(Debug)]
pub struct SecretRedactor {
    state: ArcSwap<RedactorState>,
    write_lock: Mutex<()>,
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
            state: ArcSwap::from_pointee(RedactorState {
                automaton: None,
                patterns: Vec::new(),
                replacements: Vec::new(),
            }),
            write_lock: Mutex::new(()),
        }
    }

    /// Registers a secret value for outbound/inbound scrubbing (ignores values shorter than 8 chars).
    pub fn register_secret(&self, secret: &str) -> Result<(), VaultError> {
        if secret.len() < MIN_REDACTABLE_SECRET_LEN {
            return Ok(());
        }
        let _write_guard = self
            .write_lock
            .lock()
            .map_err(|_| VaultError::Backend("redactor write lock poisoned".to_string()))?;
        let current = self.state.load();
        if current.patterns.iter().any(|p| p == secret) {
            return Ok(());
        }
        let mut next_patterns = current.patterns.clone();
        next_patterns.push(secret.to_string());
        let automaton = AhoCorasick::builder()
            .match_kind(aho_corasick::MatchKind::LeftmostLongest)
            .build(&next_patterns)
            .map_err(|err| VaultError::Backend(format!("aho-corasick build failed: {err}")))?;
        let replacements = vec![REDACTION_MARKER; next_patterns.len()];
        self.state.store(Arc::new(RedactorState {
            automaton: Some(automaton),
            patterns: next_patterns,
            replacements,
        }));
        Ok(())
    }

    /// Replaces all registered secret patterns in `input` with `[GATEWAY_REDACTED_SECRET]`.
    #[must_use]
    pub fn redact(&self, input: &str) -> String {
        let guard = self.state.load();
        let Some(automaton) = &guard.automaton else {
            return input.to_string();
        };
        automaton.replace_all(input, &guard.replacements)
    }
}

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("invalid vault URI: {0}")]
    InvalidUri(String),
    #[error("missing secret: {0}")]
    MissingSecret(String),
    #[error("vault backend error: {0}")]
    Backend(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_uri_validation_rejects_traversal_and_uppercase() {
        let valid = VaultUri::parse("vault://nvidia_nim").expect("valid uri");
        assert_eq!(valid.key_name(), "nvidia_nim");
        assert!(VaultUri::parse("nvidia_nim").is_err());
        assert!(VaultUri::parse("vault://INVALID").is_err());
        assert!(VaultUri::parse("vault://../secret").is_err());
    }

    #[test]
    fn redactor_scrubs_registered_dummy_secrets() {
        let redactor = SecretRedactor::new();
        let dummy = "dummy-gateway-test-token-0001";
        redactor.register_secret(dummy).expect("register dummy");
        let output = redactor.redact(&format!("upstream error using {dummy} failed"));
        assert!(!output.contains(dummy));
        assert!(output.contains(REDACTION_MARKER));
    }

    #[test]
    fn in_memory_provider_round_trip() {
        let provider = InMemorySecretProvider::new();
        provider
            .set_secret("openrouter", "dummy-openrouter-val")
            .expect("set secret");
        assert_eq!(
            provider.get_secret("openrouter").expect("get"),
            Some("dummy-openrouter-val".to_string())
        );
        provider.delete_secret("openrouter").expect("delete");
        assert_eq!(provider.get_secret("openrouter").expect("get after"), None);
    }

    #[test]
    fn redactor_overlapping_prefix_scrubs_longest_match() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("tok_prefix").expect("short");
        redactor
            .register_secret("tok_prefix_longer_secret")
            .expect("long");
        redactor
            .register_secret("rev_prefix_longer_secret")
            .expect("long reverse");
        redactor
            .register_secret("rev_prefix")
            .expect("short reverse");

        let scrubbed = redactor.redact("a=tok_prefix_longer_secret b=rev_prefix_longer_secret");
        assert_eq!(
            scrubbed,
            format!("a={REDACTION_MARKER} b={REDACTION_MARKER}")
        );
        assert!(!scrubbed.contains("_longer_secret"));
    }

    #[test]
    fn redactor_concurrent_registrations_preserve_all_patterns() {
        let redactor = Arc::new(SecretRedactor::new());
        let threads: Vec<_> = (0..8)
            .map(|tid| {
                let shared = Arc::clone(&redactor);
                std::thread::spawn(move || {
                    for idx in 0..16 {
                        let secret = format!("dummy-thread-{tid}-secret-{idx:02}");
                        shared.register_secret(&secret).expect("register");
                    }
                })
            })
            .collect();

        for handle in threads {
            handle.join().expect("thread join");
        }

        for tid in 0..8 {
            for idx in 0..16 {
                let secret = format!("dummy-thread-{tid}-secret-{idx:02}");
                let output = redactor.redact(&format!("leak:{secret}:end"));
                assert_eq!(
                    output,
                    format!("leak:{REDACTION_MARKER}:end"),
                    "dropped pattern for {secret}"
                );
            }
        }
    }
}
