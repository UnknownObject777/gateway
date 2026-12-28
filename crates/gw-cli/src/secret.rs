use std::io::{BufRead, Write};

use gw_vault::{CredentialBroker, SecretSource, VaultError, VaultUri};

use crate::cli::SecretAction;
use crate::error::CliError;

/// Runs `gw secret <set|check|delete>` using the provided `CredentialBroker` and I/O streams.
pub(crate) fn run_secret<R: BufRead, W: Write>(
    action: &SecretAction,
    broker: &CredentialBroker,
    stdin: &mut R,
    out: &mut W,
) -> Result<(), CliError> {
    match action {
        SecretAction::Set {
            name,
            value,
            stdin: use_stdin,
        } => {
            if value.is_some() && *use_stdin {
                return Err(CliError::InvalidArgument(
                    "specify either --value or --stdin, not both".to_string(),
                ));
            }
            let key_name = canonical_key_name(name)?;
            let secret_value = match value {
                Some(raw) => raw.clone(),
                None => read_secret_from_reader(stdin)?,
            };
            if secret_value.trim().is_empty() {
                return Err(CliError::InvalidArgument(
                    "secret value must not be empty".to_string(),
                ));
            }
            broker.set_secret(&key_name, &secret_value)?;
            writeln!(out, "stored vault://{key_name} in keyring")?;
        }
        SecretAction::Check { name } => {
            let key_name = canonical_key_name(name)?;
            match broker.check_secret(&key_name) {
                Ok(source) => {
                    writeln!(
                        out,
                        "vault://{key_name}: ok (source: {})",
                        source_label(source)
                    )?;
                }
                Err(VaultError::MissingSecret(_)) => {
                    writeln!(out, "vault://{key_name}: missing")?;
                    out.flush()?;
                    return Err(CliError::MissingSecret(format!("vault://{key_name}")));
                }
                Err(err) => return Err(err.into()),
            }
        }
        SecretAction::Delete { name } => {
            let key_name = canonical_key_name(name)?;
            broker.delete_secret(&key_name)?;
            writeln!(out, "deleted vault://{key_name} from keyring")?;
        }
    }
    out.flush()?;
    Ok(())
}

fn canonical_key_name(raw: &str) -> Result<String, CliError> {
    let normalized = if raw.starts_with("vault://") {
        raw.to_string()
    } else {
        format!("vault://{raw}")
    };
    let parsed = VaultUri::parse(&normalized)?;
    Ok(parsed.key_name().to_string())
}

fn read_secret_from_reader<R: BufRead>(reader: &mut R) -> Result<String, CliError> {
    let mut line = String::new();
    let _ = reader.read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

const fn source_label(source: SecretSource) -> &'static str {
    match source {
        SecretSource::Provider => "keyring",
        SecretSource::ProcessEnv => "env",
        SecretSource::Dotenv => ".env",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Cursor;
    use std::sync::Arc;

    use gw_vault::{CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
    use tempfile::TempDir;

    use super::*;

    fn test_broker(allow_env_fallback: bool) -> (CredentialBroker, Arc<SecretRedactor>) {
        let provider = Arc::new(InMemorySecretProvider::new());
        let redactor = Arc::new(SecretRedactor::new());
        let broker = CredentialBroker::new(
            provider,
            Arc::clone(&redactor),
            CredentialBrokerOptions {
                allow_env_fallback,
                env_mappings: BTreeMap::new(),
                dotenv_path: None,
            },
        );
        (broker, redactor)
    }

    #[test]
    fn secret_set_check_delete_never_echoes_secret_value() {
        let (broker, redactor) = test_broker(false);
        let dummy_secret = "dummy-cli-vault-secret-998877";
        let mut out = Vec::new();
        let mut empty_in = Cursor::new(b"");

        run_secret(
            &SecretAction::Set {
                name: "nvidia_nim".to_string(),
                value: Some(dummy_secret.to_string()),
                stdin: false,
            },
            &broker,
            &mut empty_in,
            &mut out,
        )
        .expect("set secret");

        let mut check_out = Vec::new();
        run_secret(
            &SecretAction::Check {
                name: "vault://nvidia_nim".to_string(),
            },
            &broker,
            &mut empty_in,
            &mut check_out,
        )
        .expect("check secret");

        let check_text = String::from_utf8(check_out).expect("utf8");
        assert!(check_text.contains("keyring"));
        assert!(!check_text.contains(dummy_secret));
        assert!(!String::from_utf8(out).expect("utf8").contains(dummy_secret));
        assert_ne!(redactor.redact(dummy_secret), dummy_secret);

        let mut del_out = Vec::new();
        run_secret(
            &SecretAction::Delete {
                name: "nvidia_nim".to_string(),
            },
            &broker,
            &mut empty_in,
            &mut del_out,
        )
        .expect("delete secret");

        let mut missing_out = Vec::new();
        let err = run_secret(
            &SecretAction::Check {
                name: "nvidia_nim".to_string(),
            },
            &broker,
            &mut empty_in,
            &mut missing_out,
        )
        .expect_err("missing after delete");
        assert!(matches!(err, CliError::MissingSecret(_)));
        assert!(String::from_utf8(missing_out)
            .expect("utf8")
            .contains("missing"));
    }

    #[test]
    fn secret_set_supports_stdin_and_reports_dotenv_source() {
        let tmp = TempDir::new().expect("tempdir");
        let dotenv_path = tmp.path().join(".env");
        std::fs::write(
            &dotenv_path,
            "OPENROUTER_API_KEY=\"dummy-dotenv-token-4455\"\n",
        )
        .expect("write dotenv");

        let mut env_mappings = BTreeMap::new();
        env_mappings.insert("openrouter".to_string(), "OPENROUTER_API_KEY".to_string());

        let provider = Arc::new(InMemorySecretProvider::new());
        let redactor = Arc::new(SecretRedactor::new());
        let broker = CredentialBroker::new(
            provider,
            redactor,
            CredentialBrokerOptions {
                allow_env_fallback: true,
                env_mappings,
                dotenv_path: Some(dotenv_path),
            },
        );

        let mut check_out = Vec::new();
        let mut empty_in = Cursor::new(b"");
        run_secret(
            &SecretAction::Check {
                name: "openrouter".to_string(),
            },
            &broker,
            &mut empty_in,
            &mut check_out,
        )
        .expect("check dotenv");
        let check_str = String::from_utf8(check_out).expect("utf8");
        assert!(check_str.contains(".env"));
        assert!(!check_str.contains("dummy-dotenv-token-4455"));

        let mut stdin_reader = Cursor::new(b"dummy-stdin-secret-1122\r\n");
        let mut set_out = Vec::new();
        run_secret(
            &SecretAction::Set {
                name: "stdin_key".to_string(),
                value: None,
                stdin: true,
            },
            &broker,
            &mut stdin_reader,
            &mut set_out,
        )
        .expect("set via stdin");
        assert!(!String::from_utf8(set_out)
            .expect("utf8")
            .contains("dummy-stdin-secret-1122"));
        assert_eq!(
            broker.resolve("vault://stdin_key").expect("resolved"),
            "dummy-stdin-secret-1122"
        );
    }
}
