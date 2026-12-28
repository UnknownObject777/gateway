use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::error::VaultError;
use crate::provider::{KeyringSecretProvider, SecretProvider};
use crate::redactor::SecretRedactor;
use crate::uri::{parse_key_or_uri, VaultUri};

/// Runtime options controlling `Credential Broker` environment and `.env` fallback behavior.
#[derive(Debug, Clone)]
pub struct CredentialBrokerOptions {
    pub allow_env_fallback: bool,
    pub env_mappings: BTreeMap<String, String>,
    pub dotenv_path: Option<PathBuf>,
}

impl Default for CredentialBrokerOptions {
    fn default() -> Self {
        Self {
            allow_env_fallback: true,
            env_mappings: BTreeMap::new(),
            dotenv_path: Some(PathBuf::from(".env")),
        }
    }
}

/// Diagnostic source from which a credential was resolved (never carries secret material).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretSource {
    Provider,
    ProcessEnv,
    Dotenv,
}

impl SecretSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::ProcessEnv => "process_env",
            Self::Dotenv => "dotenv",
        }
    }
}

/// Result of resolving a credential reference.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretResolution {
    pub key_name: String,
    pub value: String,
    pub source: SecretSource,
}

impl std::fmt::Debug for SecretResolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretResolution")
            .field("key_name", &self.key_name)
            .field("value", &"[REDACTED]")
            .field("source", &self.source)
            .finish()
    }
}

/// Zero-plaintext `Credential Broker` resolving `vault://<key_name>` via `SecretProvider` with
/// controlled fallback to process environment and local `.env`, plus eager `SecretRedactor` registration.
#[derive(Clone)]
pub struct CredentialBroker {
    provider: Arc<dyn SecretProvider>,
    redactor: Arc<SecretRedactor>,
    options: Arc<RwLock<CredentialBrokerOptions>>,
}

impl std::fmt::Debug for CredentialBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialBroker")
            .field("redactor_max_secret_len", &self.redactor.max_secret_len())
            .finish_non_exhaustive()
    }
}

impl CredentialBroker {
    #[must_use]
    pub fn new(
        provider: Arc<dyn SecretProvider>,
        redactor: Arc<SecretRedactor>,
        options: CredentialBrokerOptions,
    ) -> Self {
        Self {
            provider,
            redactor,
            options: Arc::new(RwLock::new(options)),
        }
    }

    #[must_use]
    pub fn with_keyring(redactor: Arc<SecretRedactor>, options: CredentialBrokerOptions) -> Self {
        Self::new(Arc::new(KeyringSecretProvider::new()), redactor, options)
    }

    #[must_use]
    pub fn redactor(&self) -> &Arc<SecretRedactor> {
        &self.redactor
    }

    /// Updates fallback options at runtime.
    pub fn reload_options(&self, options: CredentialBrokerOptions) -> Result<(), VaultError> {
        let mut guard = self
            .options
            .write()
            .map_err(|_| VaultError::Backend("broker options lock poisoned".to_string()))?;
        *guard = options;
        Ok(())
    }

    /// Resolves a `vault://<key_name>` URI (or bare valid `<key_name>`? No: strict `vault://` URI for `resolve`).
    pub fn resolve(&self, vault_uri: &str) -> Result<String, VaultError> {
        Ok(self.resolve_with_source(vault_uri)?.value)
    }

    /// Resolves a `vault://<key_name>` URI and returns both secret value and resolution source.
    pub fn resolve_with_source(&self, vault_uri: &str) -> Result<SecretResolution, VaultError> {
        let parsed = VaultUri::parse(vault_uri)?;
        let key_name = parsed.key_name();
        self.resolve_key_name(key_name)
    }

    /// Checks whether a credential (`vault://<key_name>` or `<key_name>`) is resolvable and returns its source.
    pub fn check_secret(&self, key_or_uri: &str) -> Result<SecretSource, VaultError> {
        let key_name = parse_key_or_uri(key_or_uri)?;
        Ok(self.resolve_key_name(&key_name)?.source)
    }

    /// Stores a secret in the underlying `SecretProvider` and registers it in the shared `SecretRedactor`.
    pub fn set_secret(&self, key_or_uri: &str, value: &str) -> Result<(), VaultError> {
        let key_name = parse_key_or_uri(key_or_uri)?;
        if value.trim().is_empty() {
            return Err(VaultError::Backend(
                "secret value must not be empty".to_string(),
            ));
        }
        self.provider.set_secret(&key_name, value)?;
        self.redactor.register_secret(value)?;
        tracing::info!(key_name = %key_name, "credential updated in vault provider");
        Ok(())
    }

    /// Deletes a secret from the underlying `SecretProvider`.
    pub fn delete_secret(&self, key_or_uri: &str) -> Result<(), VaultError> {
        let key_name = parse_key_or_uri(key_or_uri)?;
        self.provider.delete_secret(&key_name)?;
        tracing::info!(key_name = %key_name, "credential deleted from vault provider");
        Ok(())
    }

    /// Eagerly resolves a list of `(track_id, vault_uri)` pairs, registering all resolved secrets
    /// into `SecretRedactor` without letting one missing track abort sibling tracks.
    #[must_use]
    pub fn register_tracks<'a, I>(
        &self,
        tracks: I,
    ) -> Vec<(String, Result<SecretSource, VaultError>)>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        tracks
            .into_iter()
            .map(|(track_id, api_key_ref)| {
                let outcome = self.resolve_with_source(api_key_ref).map(|res| res.source);
                if let Err(ref err) = outcome {
                    tracing::warn!(
                        track_id = %track_id,
                        api_key_ref = %api_key_ref,
                        reason = %err,
                        "track credential not configured; track will be marked unconfigured"
                    );
                }
                (track_id.to_string(), outcome)
            })
            .collect()
    }

    fn resolve_key_name(&self, key_name: &str) -> Result<SecretResolution, VaultError> {
        let fallback_reason = match self.provider.get_secret(key_name) {
            Ok(Some(val)) if !val.trim().is_empty() => {
                self.redactor.register_secret(&val)?;
                return Ok(SecretResolution {
                    key_name: key_name.to_string(),
                    value: val,
                    source: SecretSource::Provider,
                });
            }
            Ok(Some(_) | None) => "not present in primary vault provider".to_string(),
            Err(VaultError::Unavailable { reason, .. }) => reason,
            Err(VaultError::MissingSecret(_)) => "missing from primary vault provider".to_string(),
            Err(err) => return Err(err),
        };

        let opts = self
            .options
            .read()
            .map_err(|_| VaultError::Backend("broker options lock poisoned".to_string()))?
            .clone();

        if !opts.allow_env_fallback {
            return Err(VaultError::MissingSecret(key_name.to_string()));
        }

        let env_var = opts
            .env_mappings
            .get(key_name)
            .cloned()
            .unwrap_or_else(|| key_name.to_ascii_uppercase());

        if let Ok(val) = std::env::var(&env_var) {
            if !val.trim().is_empty() {
                self.redactor.register_secret(&val)?;
                tracing::info!(
                    key_name = %key_name,
                    env_var = %env_var,
                    source = SecretSource::ProcessEnv.as_str(),
                    fallback_reason = %fallback_reason,
                    "resolved credential via process environment fallback"
                );
                return Ok(SecretResolution {
                    key_name: key_name.to_string(),
                    value: val,
                    source: SecretSource::ProcessEnv,
                });
            }
        }

        if let Some(dotenv_path) = opts.dotenv_path.as_deref() {
            if let Some(val) = read_dotenv_var(dotenv_path, &env_var) {
                self.redactor.register_secret(&val)?;
                tracing::info!(
                    key_name = %key_name,
                    env_var = %env_var,
                    source = SecretSource::Dotenv.as_str(),
                    fallback_reason = %fallback_reason,
                    "resolved credential via local .env fallback"
                );
                return Ok(SecretResolution {
                    key_name: key_name.to_string(),
                    value: val,
                    source: SecretSource::Dotenv,
                });
            }
        }

        Err(VaultError::MissingSecret(key_name.to_string()))
    }
}

fn read_dotenv_var(path: &Path, var_name: &str) -> Option<String> {
    let iter = match dotenvy::from_path_iter(path) {
        Ok(iter) => iter,
        Err(dotenvy::Error::Io(io_err)) if io_err.kind() == std::io::ErrorKind::NotFound => {
            return None;
        }
        Err(err) => {
            tracing::warn!(
                dotenv_path = %path.display(),
                error = %err,
                "failed to open .env file for credential fallback"
            );
            return None;
        }
    };

    for entry in iter {
        match entry {
            Ok((key, value)) if key == var_name => {
                if !value.trim().is_empty() {
                    return Some(value);
                }
                return None;
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(
                    dotenv_path = %path.display(),
                    error = %err,
                    "skipping malformed entry while reading .env"
                );
            }
        }
    }
    None
}
