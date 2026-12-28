//! `Credential Broker` seam (`SecretProvider`), `vault://` URI validation, `.env` fallback,
//! and SIMD secret redaction (`SecretRedactor` + `StreamingRedactor`).

mod broker;
mod error;
mod provider;
mod redactor;
mod uri;

pub use broker::{CredentialBroker, CredentialBrokerOptions, SecretResolution, SecretSource};
pub use error::VaultError;
pub use provider::{
    InMemorySecretProvider, KeyringSecretProvider, SecretProvider, KEYRING_SERVICE,
};
pub use redactor::{
    SecretRedactor, StreamingRedactor, MIN_REDACTABLE_SECRET_LEN, REDACTION_MARKER,
};
pub use uri::VaultUri;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;

    struct UnavailableSecretProvider;

    impl SecretProvider for UnavailableSecretProvider {
        fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError> {
            Err(VaultError::Unavailable {
                key_name: key_name.to_string(),
                reason: "simulated headless keyring unavailable".to_string(),
            })
        }

        fn set_secret(&self, _key_name: &str, _value: &str) -> Result<(), VaultError> {
            Err(VaultError::Backend(
                "read-only simulated backend".to_string(),
            ))
        }

        fn delete_secret(&self, _key_name: &str) -> Result<(), VaultError> {
            Err(VaultError::Backend(
                "read-only simulated backend".to_string(),
            ))
        }
    }

    #[test]
    fn vault_uri_validation_rejects_traversal_and_uppercase() {
        let valid = VaultUri::parse("vault://nvidia_nim").expect("valid uri");
        assert_eq!(valid.key_name(), "nvidia_nim");
        assert_eq!(valid.to_string(), "vault://nvidia_nim");
        assert!(VaultUri::parse("nvidia_nim").is_err());
        assert!(VaultUri::parse("vault://INVALID").is_err());
        assert!(VaultUri::parse("vault://../secret").is_err());
        assert!(VaultUri::parse("vault://").is_err());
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

    #[test]
    fn streaming_redactor_passes_through_immediately_when_no_secrets_loaded() {
        let redactor = SecretRedactor::new();
        assert_eq!(redactor.max_secret_len(), 0);
        let mut stream = redactor.new_stream_scrubber();
        assert_eq!(stream.push_str("hello "), "hello ");
        assert_eq!(stream.push_str("world!"), "world!");
        let (tail, count) = stream.finish();
        assert_eq!(tail, "");
        assert_eq!(count, 0);
    }

    #[test]
    fn streaming_redactor_scrubs_secrets_split_across_arbitrary_chunks_and_utf8() {
        let redactor = SecretRedactor::new();
        let secret = "dummy-split-secret-987654321";
        redactor.register_secret(secret).expect("register");

        let input = format!("前缀🚀 data={secret} 后缀✅ end");
        let mut stream = redactor.new_stream_scrubber();
        let mut output = String::new();
        for ch in input.chars() {
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            output.push_str(&stream.push_str(s));
        }
        let (tail, count) = stream.finish();
        output.push_str(&tail);

        assert!(!output.contains(secret));
        assert_eq!(output, format!("前缀🚀 data={REDACTION_MARKER} 后缀✅ end"));
        assert_eq!(count, 1);
    }

    #[test]
    fn streaming_redactor_never_bisects_marker_across_chunks() {
        let redactor = SecretRedactor::new();
        let secret = "dummy_long_secret_for_marker_boundary_check";
        redactor.register_secret(secret).expect("register");

        let mut stream = redactor.new_stream_scrubber();
        let c1 = stream.push_str(&format!("start:{secret}:middle:"));
        let c2 = stream.push_str("tail_padding_text_long_enough_to_flush_marker_cleanly");
        let (c3, count) = stream.finish();

        for piece in [&c1, &c2, &c3] {
            if piece.contains("[GATEWAY_") {
                assert!(
                    piece.contains(REDACTION_MARKER),
                    "redaction marker was bisected in piece: {piece}"
                );
            }
        }
        let combined = format!("{c1}{c2}{c3}");
        assert_eq!(
            combined,
            format!("start:{REDACTION_MARKER}:middle:tail_padding_text_long_enough_to_flush_marker_cleanly")
        );
        assert_eq!(count, 1);
    }

    #[test]
    fn streaming_redactor_snaps_marker_search_start_to_utf8_char_boundary() {
        let redactor = SecretRedactor::new();
        // 25-byte secret => holdback = 24 bytes
        let secret = "dummy_secret_len_25_bytes";
        assert_eq!(secret.len(), 25);
        redactor.register_secret(secret).expect("register");

        // Case 1: `safe_limit` lands mid-character (byte 2 of 3-byte '界'),
        // while the full secret is already present so REDACTION_MARKER is emitted atomically.
        let mut stream = redactor.new_stream_scrubber();
        let prefix = format!("界{}", "a".repeat(22));
        assert_eq!(prefix.len(), 25);
        let c1 = stream.push_str(&format!("{prefix}{secret}"));
        let (c2, count) = stream.finish();
        assert_eq!(format!("{c1}{c2}"), format!("{prefix}{REDACTION_MARKER}"));
        assert!(
            !c1.contains("[GATEWAY_") || c1.contains(REDACTION_MARKER),
            "redaction marker was bisected in c1: {c1}"
        );
        assert_eq!(count, 1);

        // Case 2: `safe_limit` lands mid-character without a secret match,
        // verifying lossless streaming output across multi-byte UTF-8 boundaries.
        let mut passthrough = redactor.new_stream_scrubber();
        let plain_chunk = format!("界{}尾", "b".repeat(47));
        let p1 = passthrough.push_str(&plain_chunk);
        let (p2, p_count) = passthrough.finish();
        assert_eq!(format!("{p1}{p2}"), plain_chunk);
        assert_eq!(p_count, 0);
    }

    #[test]
    fn streaming_redactor_overlapping_prefix_never_leaks_suffix_at_any_split() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("secret_a").expect("short");
        redactor.register_secret("secret_a_longer").expect("long");

        let input = "before:secret_a_longer:after:secret_a:end";
        let expected = format!("before:{REDACTION_MARKER}:after:{REDACTION_MARKER}:end");

        // Test every 2-chunk split offset 0..=input.len()
        for split in 0..=input.len() {
            if !input.is_char_boundary(split) {
                continue;
            }
            let mut stream = redactor.new_stream_scrubber();
            let p1 = stream.push_str(&input[..split]);
            let p2 = stream.push_str(&input[split..]);
            let (tail, count) = stream.finish();
            let combined = format!("{p1}{p2}{tail}");
            assert_eq!(combined, expected, "split={split}");
            assert!(
                !combined.contains("_longer"),
                "leaked suffix at split={split}"
            );
            assert_eq!(count, 2, "split={split}");
        }

        // Test 1-char-at-a-time streaming
        let mut stream = redactor.new_stream_scrubber();
        let mut streamed = String::new();
        for ch in input.chars() {
            let mut buf = [0_u8; 4];
            streamed.push_str(&stream.push_str(ch.encode_utf8(&mut buf)));
        }
        let (tail, count) = stream.finish();
        streamed.push_str(&tail);
        assert_eq!(streamed, expected);
        assert!(!streamed.contains("_longer"));
        assert_eq!(count, 2);
    }

    #[test]
    fn streaming_redactor_never_double_redacts_marker_overlapping_secret() {
        let redactor = SecretRedactor::new();
        redactor
            .register_secret("ED_SECRET]")
            .expect("marker overlap");
        redactor.register_secret("tok_12345678").expect("token");
        assert!(REDACTION_MARKER.contains("ED_SECRET]"));

        let input = "auth=tok_12345678 trailing_padding_to_trigger_multiple_flushes";
        let expected =
            format!("auth={REDACTION_MARKER} trailing_padding_to_trigger_multiple_flushes");

        let mut stream = redactor.new_stream_scrubber();
        let mut out = String::new();
        for chunk in input.as_bytes().chunks(3) {
            let s = std::str::from_utf8(chunk).expect("ascii");
            out.push_str(&stream.push_str(s));
        }
        let (tail, count) = stream.finish();
        out.push_str(&tail);

        assert_eq!(out, expected);
        assert_eq!(count, 1, "REDACTION_MARKER must never be double-redacted");
    }

    #[test]
    fn streaming_redactor_shifted_prefix_secret_never_leaks() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("secret_a").expect("short");
        redactor
            .register_secret("xsecret_a_longer")
            .expect("shifted long");

        let input = "pre:xsecret_a_longer:post";
        let expected = format!("pre:{REDACTION_MARKER}:post");

        for split in 0..=input.len() {
            if !input.is_char_boundary(split) {
                continue;
            }
            let mut stream = redactor.new_stream_scrubber();
            let p1 = stream.push_str(&input[..split]);
            let p2 = stream.push_str(&input[split..]);
            let (tail, count) = stream.finish();
            let combined = format!("{p1}{p2}{tail}");
            assert_eq!(combined, expected, "split={split}");
            assert!(
                !combined.contains("_longer"),
                "leaked suffix at split={split}"
            );
            assert_eq!(count, 1, "split={split}");
        }

        let mut stream = redactor.new_stream_scrubber();
        let mut streamed = String::new();
        for ch in input.chars() {
            let mut buf = [0_u8; 4];
            streamed.push_str(&stream.push_str(ch.encode_utf8(&mut buf)));
        }
        let (tail, count) = stream.finish();
        streamed.push_str(&tail);
        assert_eq!(streamed, expected);
        assert!(!streamed.contains("_longer"));
        assert_eq!(count, 1);
    }

    #[test]
    fn redactor_redact_and_count_is_idempotent_with_marker_overlapping_secret() {
        let redactor = SecretRedactor::new();
        redactor
            .register_secret("ED_SECRET]")
            .expect("marker overlap");
        redactor.register_secret("tok_12345678").expect("token");

        let input = "prefix tok_12345678 suffix";
        let (first, count1) = redactor.redact_and_count(input);
        assert_eq!(first, format!("prefix {REDACTION_MARKER} suffix"));
        assert_eq!(count1, 1);

        let (second, count2) = redactor.redact_and_count(&first);
        assert_eq!(second, first);
        assert_eq!(count2, 0);

        let (mixed, count3) = redactor.redact_and_count(&format!("{first} and tok_12345678"));
        assert_eq!(
            mixed,
            format!("prefix {REDACTION_MARKER} suffix and {REDACTION_MARKER}")
        );
        assert_eq!(count3, 1);
    }

    #[test]
    fn streaming_redactor_preserves_existing_marker_one_char_at_a_time() {
        let redactor = SecretRedactor::new();
        redactor
            .register_secret("ED_SECRET]")
            .expect("marker overlap");
        redactor.register_secret("tok_12345678").expect("token");
        // Also register a prefix of REDACTION_MARKER to ensure partial markers are held intact
        redactor
            .register_secret("GATEWAY_RE")
            .expect("marker prefix");

        let input = format!("prev={REDACTION_MARKER} next=tok_12345678");
        let expected = format!("prev={REDACTION_MARKER} next={REDACTION_MARKER}");

        let mut stream = redactor.new_stream_scrubber();
        let mut out = String::new();
        for ch in input.chars() {
            let mut buf = [0_u8; 4];
            out.push_str(&stream.push_str(ch.encode_utf8(&mut buf)));
        }
        let (tail, count) = stream.finish();
        out.push_str(&tail);

        assert_eq!(out, expected);
        assert_eq!(count, 1);
    }

    #[test]
    fn broker_falls_back_from_unavailable_provider_to_process_env_then_dotenv() {
        let temp = TempDir::new().expect("tempdir");
        let dotenv_path = temp.path().join(".env");
        std::fs::write(
            &dotenv_path,
            "GW_TEST_FALLBACK_ONLY=\"dummy-dotenv-secret-001\"\r\nGW_TEST_PRECEDENCE='dummy-dotenv-shadowed'\r\n",
        )
        .expect("write dotenv");

        std::env::set_var("GW_TEST_PRECEDENCE", "dummy-process-env-wins-002");

        let mut env_mappings = BTreeMap::new();
        env_mappings.insert("track_a".to_string(), "GW_TEST_FALLBACK_ONLY".to_string());
        env_mappings.insert("track_b".to_string(), "GW_TEST_PRECEDENCE".to_string());

        let redactor = Arc::new(SecretRedactor::new());
        let broker = CredentialBroker::new(
            Arc::new(UnavailableSecretProvider),
            Arc::clone(&redactor),
            CredentialBrokerOptions {
                allow_env_fallback: true,
                env_mappings,
                dotenv_path: Some(dotenv_path),
            },
        );

        let res_a = broker
            .resolve_with_source("vault://track_a")
            .expect("dotenv fallback");
        assert_eq!(res_a.value, "dummy-dotenv-secret-001");
        assert_eq!(res_a.source, SecretSource::Dotenv);

        let res_b = broker
            .resolve_with_source("vault://track_b")
            .expect("process env wins");
        assert_eq!(res_b.value, "dummy-process-env-wins-002");
        assert_eq!(res_b.source, SecretSource::ProcessEnv);

        // Both resolved secrets must now be eagerly registered in SecretRedactor
        let scrubbed =
            redactor.redact("leaked dummy-dotenv-secret-001 & dummy-process-env-wins-002");
        assert_eq!(
            scrubbed,
            format!("leaked {REDACTION_MARKER} & {REDACTION_MARKER}")
        );

        std::env::remove_var("GW_TEST_PRECEDENCE");
    }

    #[test]
    fn broker_tolerates_missing_dotenv_and_respects_disabled_fallback() {
        let temp = TempDir::new().expect("tempdir");
        let missing_dotenv = temp.path().join(".env.nonexistent");
        let provider = Arc::new(InMemorySecretProvider::new());
        let redactor = Arc::new(SecretRedactor::new());

        let broker = CredentialBroker::new(
            provider,
            redactor,
            CredentialBrokerOptions {
                allow_env_fallback: true,
                env_mappings: BTreeMap::new(),
                dotenv_path: Some(missing_dotenv),
            },
        );
        let err = broker
            .resolve("vault://gw_missing_key_999")
            .expect_err("must fail with MissingSecret");
        assert!(matches!(err, VaultError::MissingSecret(ref k) if k == "gw_missing_key_999"));

        // With allow_env_fallback = false, even process env must be ignored
        std::env::set_var("GW_TEST_DISABLED_FALLBACK", "dummy-should-not-resolve");
        let mut mappings = BTreeMap::new();
        mappings.insert(
            "disabled_track".to_string(),
            "GW_TEST_DISABLED_FALLBACK".to_string(),
        );
        broker
            .reload_options(CredentialBrokerOptions {
                allow_env_fallback: false,
                env_mappings: mappings,
                dotenv_path: None,
            })
            .expect("reload");
        assert!(matches!(
            broker.resolve("vault://disabled_track"),
            Err(VaultError::MissingSecret(_))
        ));
        std::env::remove_var("GW_TEST_DISABLED_FALLBACK");
    }

    #[test]
    fn broker_set_secret_updates_provider_and_registers_redactor() {
        let provider = Arc::new(InMemorySecretProvider::new());
        let redactor = Arc::new(SecretRedactor::new());
        let broker = CredentialBroker::new(
            provider,
            Arc::clone(&redactor),
            CredentialBrokerOptions::default(),
        );

        let dummy_val = "dummy-newly-stored-secret-777";
        broker.set_secret("nvidia_nim", dummy_val).expect("set");
        assert_eq!(
            broker.check_secret("vault://nvidia_nim").expect("check"),
            SecretSource::Provider
        );
        assert_eq!(
            redactor.redact(&format!("key={dummy_val}")),
            format!("key={REDACTION_MARKER}")
        );

        broker.delete_secret("nvidia_nim").expect("delete");
        assert!(broker.resolve("vault://nvidia_nim").is_err());
    }

    #[test]
    fn secret_resolution_debug_redacts_plaintext_value() {
        let secret_val = "dummy-debug-redact-secret-4242";
        let res = SecretResolution {
            key_name: "nvidia_nim".to_string(),
            value: secret_val.to_string(),
            source: SecretSource::Provider,
        };
        let formatted = format!("{res:?}");
        assert!(!formatted.contains(secret_val));
        assert!(formatted.contains("[REDACTED]"));
        assert!(formatted.contains("nvidia_nim"));
    }
}
