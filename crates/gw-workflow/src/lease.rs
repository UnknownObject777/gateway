use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::KanbanError;
use crate::model::{DEFAULT_LEASE_TTL_MS, MAX_LEASE_TTL_MS};

pub(crate) fn validate_lease_ttl_ms(lease_ttl_ms: Option<i64>) -> Result<i64, KanbanError> {
    let ttl = lease_ttl_ms.unwrap_or(DEFAULT_LEASE_TTL_MS);
    if !(1..=MAX_LEASE_TTL_MS).contains(&ttl) {
        return Err(KanbanError::InvalidInput(format!(
            "lease_ttl_ms must be between 1 and {MAX_LEASE_TTL_MS} (got {ttl})"
        )));
    }
    Ok(ttl)
}

pub(crate) fn generate_lease_token() -> String {
    format!(
        "gw_lease_{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

pub(crate) fn hash_lease_token(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    format!("{:x}", hasher.finalize())
}
