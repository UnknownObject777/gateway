use std::collections::HashMap;
use std::sync::RwLock;

use crate::error::VaultError;
use crate::uri::is_valid_key_name;

/// Fixed OS keyring service identifier for `Credential Broker`.
pub const KEYRING_SERVICE: &str = "agentic-ai-gateway";

/// Abstract secret storage backend seam (OS keyring in production, in-memory fake in tests).
pub trait SecretProvider: Send + Sync {
    fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError>;
    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError>;
    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError>;
}

/// Production OS keyring provider backed by `keyring::Entry::new("agentic-ai-gateway", key_name)`.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecretProvider;

impl KeyringSecretProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SecretProvider for KeyringSecretProvider {
    fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key_name).map_err(|err| {
            VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("keyring entry error: {err}"),
            }
        })?;
        match entry.get_password() {
            Ok(secret) if secret.is_empty() => Ok(None),
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(keyring::Error::PlatformFailure(err)) => Err(VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("platform keyring failure: {err}"),
            }),
            Err(keyring::Error::NoStorageAccess(err)) => Err(VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("no keyring storage access: {err}"),
            }),
            Err(err) => Err(VaultError::Backend(format!(
                "keyring read failed for '{key_name}': {err}"
            ))),
        }
    }

    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        if value.is_empty() {
            return Err(VaultError::Backend(
                "secret value must not be empty".to_string(),
            ));
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key_name).map_err(|err| {
            VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("keyring entry error: {err}"),
            }
        })?;
        entry.set_password(value).map_err(|err| match err {
            keyring::Error::PlatformFailure(inner) => VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("platform keyring failure: {inner}"),
            },
            keyring::Error::NoStorageAccess(inner) => VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("no keyring storage access: {inner}"),
            },
            other => VaultError::Backend(format!("keyring write failed for '{key_name}': {other}")),
        })
    }

    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key_name).map_err(|err| {
            VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("keyring entry error: {err}"),
            }
        })?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(keyring::Error::PlatformFailure(err)) => Err(VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("platform keyring failure: {err}"),
            }),
            Err(keyring::Error::NoStorageAccess(err)) => Err(VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: format!("no keyring storage access: {err}"),
            }),
            Err(err) => Err(VaultError::Backend(format!(
                "keyring delete failed for '{key_name}': {err}"
            ))),
        }
    }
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
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        let guard = self
            .entries
            .read()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        Ok(guard.get(key_name).cloned())
    }

    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        guard.insert(key_name.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError> {
        if !is_valid_key_name(key_name) {
            return Err(VaultError::InvalidUri(format!("vault://{key_name}")));
        }
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Backend("lock poisoned".to_string()))?;
        guard.remove(key_name);
        Ok(())
    }
}
