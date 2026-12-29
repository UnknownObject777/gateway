use std::collections::BTreeMap;
use std::sync::Arc;

use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};

use crate::error::BenchError;

/// Rounds a floating-point metric to 4 decimal places.
#[must_use]
pub(crate) fn round4(val: f64) -> f64 {
    (val * 10_000.0).round() / 10_000.0
}

/// Computes `num / den` rounded to 4 decimal places (`0.0` when `den == 0`).
#[must_use]
pub(crate) fn round_ratio(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        round4(
            f64::from(u32::try_from(num).unwrap_or(u32::MAX))
                / f64::from(u32::try_from(den).unwrap_or(u32::MAX)),
        )
    }
}

/// Constructs an isolated `(SecretRedactor, CredentialBroker)` pair for an ephemeral benchmark
/// router so synthetic benchmark credentials never mutate a live host server's `SecretRedactor`.
pub(crate) fn isolated_bench_broker(
    track_secrets: &[(&str, &str)],
    extra_redacted_secrets: &[&str],
) -> Result<(Arc<SecretRedactor>, Arc<CredentialBroker>), BenchError> {
    let redactor = Arc::new(SecretRedactor::new());
    for secret in extra_redacted_secrets {
        redactor
            .register_secret(secret)
            .map_err(|err| BenchError::ProxySetup(err.to_string()))?;
    }
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = Arc::new(CredentialBroker::new(
        provider,
        Arc::clone(&redactor),
        CredentialBrokerOptions {
            allow_env_fallback: false,
            env_mappings: BTreeMap::new(),
            dotenv_path: None,
        },
    ));
    for &(key_name, secret_val) in track_secrets {
        broker
            .set_secret(key_name, secret_val)
            .map_err(|err| BenchError::ProxySetup(err.to_string()))?;
    }
    Ok((redactor, broker))
}
