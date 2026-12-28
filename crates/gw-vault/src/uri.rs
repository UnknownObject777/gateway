use std::fmt;

use crate::error::VaultError;

const VAULT_SCHEME: &str = "vault://";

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

impl fmt::Display for VaultUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{VAULT_SCHEME}{}", self.key_name)
    }
}

pub(crate) fn is_valid_key_name(name: &str) -> bool {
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

pub(crate) fn parse_key_or_uri(raw: &str) -> Result<String, VaultError> {
    if raw.starts_with(VAULT_SCHEME) {
        Ok(VaultUri::parse(raw)?.key_name().to_string())
    } else if is_valid_key_name(raw) {
        Ok(raw.to_string())
    } else {
        Err(VaultError::InvalidUri(format!("{VAULT_SCHEME}{raw}")))
    }
}
