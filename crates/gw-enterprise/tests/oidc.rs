use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use gw_enterprise::{
    is_route_exempt_from_oidc, EnterpriseError, OidcAuthenticator, OidcConfig, Principal,
};
use gw_vault::{CredentialBroker, CredentialBrokerOptions, InMemorySecretProvider, SecretRedactor};
use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{encode, Algorithm, DecodingKey, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TestClaims {
    sub: String,
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    iss: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aud: Option<String>,
    exp: u64,
}

fn synthetic_ec_p256_keys() -> (EncodingKey, String, JwkSet) {
    let priv_der_b64 = concat!(
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgWTFfCGljY6aw3Hrt",
        "kHmPRiazukxPLb6ilpRAewjW8nihRANCAATDskChT+Altkm9X7MI69T3IUmrQU0L",
        "950IxEzvw/x5BMEINRMrXLBJhqzO9Bm+d6JbqA21YQmd1Kt4RzLJR1W+"
    );
    let pub_der_b64 = concat!(
        "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEw7JAoU/gJbZJvV+zCOvU9yFJq0FN",
        "C/edCMRM78P8eQTBCDUTK1ywSYaszvQZvneiW6gNtWEJndSreEcyyUdVvg=="
    );
    let priv_der = BASE64_STD.decode(priv_der_b64).expect("decode test ec der");
    let enc_key = EncodingKey::from_ec_der(&priv_der);
    let pub_pem = format!(
        "-----BEGIN {}-----\n{}\n-----END {}-----\n",
        "PUBLIC KEY", pub_der_b64, "PUBLIC KEY"
    );
    let dec_key = DecodingKey::from_ec_pem(pub_pem.as_bytes()).expect("decode ec pub pem");
    let mut jwk = Jwk::from_decoding_key(&dec_key, Some(Algorithm::ES256)).expect("to jwk");
    jwk.common.key_id = Some("ec-kid-01".to_string());
    let jwks = JwkSet { keys: vec![jwk] };
    (enc_key, pub_pem, jwks)
}

#[test]
fn oidc_startup_fails_closed_and_route_exemptions_match_contract() {
    let empty_cfg = OidcConfig::default();
    let err = OidcAuthenticator::new(&empty_cfg, None).expect_err("must fail closed");
    assert!(matches!(err, EnterpriseError::InvalidConfig(_)));

    assert!(!is_route_exempt_from_oidc(
        "POST",
        "/v1/chat/completions",
        true
    ));
    assert!(!is_route_exempt_from_oidc("GET", "/v1/models", true));
    assert!(is_route_exempt_from_oidc("GET", "/healthz", false));
    assert!(is_route_exempt_from_oidc("GET", "/console", false));
    assert!(is_route_exempt_from_oidc("GET", "/assets/app.js", false));
    assert!(is_route_exempt_from_oidc(
        "GET",
        "/api/governance/status",
        true
    ));
    assert!(!is_route_exempt_from_oidc(
        "GET",
        "/api/governance/status",
        false
    ));
    assert!(is_route_exempt_from_oidc("POST", "/mcp", true));
    assert!(!is_route_exempt_from_oidc("POST", "/mcp", false));
}

#[test]
fn oidc_verifies_valid_hs256_via_vault_and_es256_via_pem_and_jwks() {
    let now = jsonwebtoken::get_current_timestamp();
    let provider = Arc::new(InMemorySecretProvider::new());
    let redactor = Arc::new(SecretRedactor::new());
    let broker = CredentialBroker::new(provider, redactor, CredentialBrokerOptions::default());
    let hmac_secret = "dummy-enterprise-oidc-hmac-secret-2026";
    broker
        .set_secret("oidc_hmac", hmac_secret)
        .expect("store vault hmac");

    let temp = TempDir::new().expect("tempdir");
    let (ec_enc, ec_pub_pem, ec_jwks) = synthetic_ec_p256_keys();
    let pem_path = temp.path().join("idp_pub.pem");
    let jwks_path = temp.path().join("jwks.json");
    std::fs::write(&pem_path, &ec_pub_pem).expect("write pem");
    std::fs::write(
        &jwks_path,
        serde_json::to_string(&ec_jwks).expect("serialize jwks"),
    )
    .expect("write jwks");

    let auth = OidcAuthenticator::new(
        &OidcConfig {
            hmac_secret_ref: Some("vault://oidc_hmac".to_string()),
            public_key_pem_path: Some(pem_path),
            jwks_json_path: Some(jwks_path),
            issuer: Some("https://idp.example.internal".to_string()),
            audience: Some("agentic-ai-gateway".to_string()),
            ..OidcConfig::default()
        },
        Some(&broker),
    )
    .expect("valid oidc authenticator");

    let hs_claims = TestClaims {
        sub: "user_alice".to_string(),
        role: "architect".to_string(),
        tenant_id: Some("org_core".to_string()),
        iss: Some("https://idp.example.internal".to_string()),
        aud: Some("agentic-ai-gateway".to_string()),
        exp: now + 300,
    };
    let hs_enc = EncodingKey::from_secret(hmac_secret.as_bytes()).expect("hs enc");
    let hs_token = encode(&Header::new(Algorithm::HS256), &hs_claims, &hs_enc).expect("encode hs");
    let hmac_principal = auth
        .authenticate_header(Some(&format!("Bearer {hs_token}")))
        .expect("verify hs256");
    assert_eq!(
        hmac_principal,
        Principal {
            subject: "user_alice".to_string(),
            role: "architect".to_string(),
            tenant_id: Some("org_core".to_string()),
        }
    );

    let mut es_header = Header::new(Algorithm::ES256);
    es_header.kid = Some("ec-kid-01".to_string());
    let es_claims = TestClaims {
        sub: "user_bob".to_string(),
        role: "developer".to_string(),
        tenant_id: None,
        ..hs_claims
    };
    let es_token = encode(&es_header, &es_claims, &ec_enc).expect("encode es256");
    let ecdsa_principal = auth
        .authenticate_header(Some(&format!("Bearer {es_token}")))
        .expect("verify es256");
    assert_eq!(ecdsa_principal.subject, "user_bob");
    assert_eq!(ecdsa_principal.role, "developer");
    assert_eq!(ecdsa_principal.tenant_id, None);
}

#[test]
fn oidc_rejects_missing_expired_wrong_audience_and_tampered_tokens_fail_closed() {
    let now = jsonwebtoken::get_current_timestamp();
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = CredentialBroker::new(
        provider,
        Arc::new(SecretRedactor::new()),
        CredentialBrokerOptions::default(),
    );
    let hmac_secret = "dummy-enterprise-oidc-hmac-secret-2026";
    broker.set_secret("oidc_hmac", hmac_secret).expect("store");
    let (ec_enc, ec_pub_pem, _) = synthetic_ec_p256_keys();

    let auth = OidcAuthenticator::new(
        &OidcConfig {
            hmac_secret_ref: Some("vault://oidc_hmac".to_string()),
            public_key_pem: Some(ec_pub_pem),
            issuer: Some("https://idp.example.internal".to_string()),
            audience: Some("agentic-ai-gateway".to_string()),
            ..OidcConfig::default()
        },
        Some(&broker),
    )
    .expect("auth");

    assert!(matches!(
        auth.authenticate_header(None),
        Err(EnterpriseError::Unauthorized(_))
    ));
    assert!(matches!(
        auth.authenticate_header(Some("Basic dXNlcjpwYXNz")),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let hs_enc = EncodingKey::from_secret(hmac_secret.as_bytes()).expect("hs enc");
    let base_claims = TestClaims {
        sub: "user_alice".to_string(),
        role: "architect".to_string(),
        tenant_id: None,
        iss: Some("https://idp.example.internal".to_string()),
        aud: Some("agentic-ai-gateway".to_string()),
        exp: now + 300,
    };

    let expired_tok = encode(
        &Header::new(Algorithm::HS256),
        &TestClaims {
            exp: now.saturating_sub(10),
            ..base_claims.clone()
        },
        &hs_enc,
    )
    .expect("expired");
    assert!(matches!(
        auth.authenticate_header(Some(&format!("Bearer {expired_tok}"))),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let wrong_aud_tok = encode(
        &Header::new(Algorithm::HS256),
        &TestClaims {
            aud: Some("other-service".to_string()),
            ..base_claims.clone()
        },
        &hs_enc,
    )
    .expect("wrong aud");
    assert!(matches!(
        auth.authenticate_header(Some(&format!("Bearer {wrong_aud_tok}"))),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let tampered_tok = encode(&Header::new(Algorithm::ES256), &base_claims, &ec_enc)
        .map(|t| format!("{}tamper", &t[..t.len() - 6]))
        .expect("tamper");
    assert!(matches!(
        auth.verify_token(&tampered_tok),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let wrong_enc = EncodingKey::from_secret(b"wrong-signing-secret-0000000000").expect("wrong");
    let forged_tok =
        encode(&Header::new(Algorithm::HS256), &base_claims, &wrong_enc).expect("forged");
    assert!(matches!(
        auth.verify_token(&forged_tok),
        Err(EnterpriseError::Unauthorized(_))
    ));
}

#[test]
fn oidc_rejects_valid_signature_jwts_omitting_configured_iss_or_aud_fail_closed() {
    let now = jsonwebtoken::get_current_timestamp();
    let provider = Arc::new(InMemorySecretProvider::new());
    let broker = CredentialBroker::new(
        provider,
        Arc::new(SecretRedactor::new()),
        CredentialBrokerOptions::default(),
    );
    let hmac_secret = "dummy-enterprise-oidc-hmac-secret-2026";
    broker.set_secret("oidc_hmac", hmac_secret).expect("store");
    let (ec_enc, ec_pub_pem, _) = synthetic_ec_p256_keys();

    let auth = OidcAuthenticator::new(
        &OidcConfig {
            hmac_secret_ref: Some("vault://oidc_hmac".to_string()),
            public_key_pem: Some(ec_pub_pem),
            issuer: Some("https://idp.example.internal".to_string()),
            audience: Some("agentic-ai-gateway".to_string()),
            ..OidcConfig::default()
        },
        Some(&broker),
    )
    .expect("auth");

    let hs_enc = EncodingKey::from_secret(hmac_secret.as_bytes()).expect("hs enc");
    let base_claims = TestClaims {
        sub: "user_alice".to_string(),
        role: "architect".to_string(),
        tenant_id: None,
        iss: Some("https://idp.example.internal".to_string()),
        aud: Some("agentic-ai-gateway".to_string()),
        exp: now + 300,
    };

    let hmac_no_issuer = encode(
        &Header::new(Algorithm::HS256),
        &TestClaims {
            iss: None,
            ..base_claims.clone()
        },
        &hs_enc,
    )
    .expect("missing iss hs256");
    assert!(matches!(
        auth.verify_token(&hmac_no_issuer),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let ecdsa_no_issuer = encode(
        &Header::new(Algorithm::ES256),
        &TestClaims {
            iss: None,
            ..base_claims.clone()
        },
        &ec_enc,
    )
    .expect("missing iss es256");
    assert!(matches!(
        auth.verify_token(&ecdsa_no_issuer),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let hmac_no_audience = encode(
        &Header::new(Algorithm::HS256),
        &TestClaims {
            aud: None,
            ..base_claims.clone()
        },
        &hs_enc,
    )
    .expect("missing aud hs256");
    assert!(matches!(
        auth.verify_token(&hmac_no_audience),
        Err(EnterpriseError::Unauthorized(_))
    ));

    let ecdsa_no_audience = encode(
        &Header::new(Algorithm::ES256),
        &TestClaims {
            aud: None,
            ..base_claims
        },
        &ec_enc,
    )
    .expect("missing aud es256");
    assert!(matches!(
        auth.verify_token(&ecdsa_no_audience),
        Err(EnterpriseError::Unauthorized(_))
    ));
}

#[test]
fn oidc_verifies_rs256_pem_and_jwks_and_blocks_algorithm_confusion() {
    let priv_rsa_b64 = concat!(
        "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDJETqse41HRBsc",
        "7cfcq3ak4oZWFCoZlcic525A3FfO4qW9BMtRO/iXiyCCHn8JhiL9y8j5JdVP2Q9Z",
        "IpfElcFd3/guS9w+5RqQGgCR+H56IVUyHZWtTJbKPcwWXQdNUX0rBFcsBzCRESJL",
        "eelOEdHIjG7LRkx5l/FUvlqsyHDVJEQsHwegZ8b8C0fz0EgT2MMEdn10t6Ur1rXz",
        "jMB/wvCg8vG8lvciXmedyo9xJ8oMOh0wUEgxziVDMMovmC+aJctcHUAYubwoGN8T",
        "yzcvnGqL7JSh36Pwy28iPzXZ2RLhAyJFU39vLaHdljwthUaupldlNyCfa6Ofy4qN",
        "ctlUPlN1AgMBAAECggEAdESTQjQ70O8QIp1ZSkCYXeZjuhj081CK7jhhp/4ChK7J",
        "GlFQZMwiBze7d6K84TwAtfQGZhQ7km25E1kOm+3hIDCoKdVSKch/oL54f/BK6sKl",
        "qlIzQEAenho4DuKCm3I4yAw9gEc0DV70DuMTR0LEpYyXcNJY3KNBOTjN5EYQAR9s",
        "2MeurpgK2MdJlIuZaIbzSGd+diiz2E6vkmcufJLtmYUT/k/ddWvEtz+1DnO6bRHh",
        "xuuDMeJA/lGB/EYloSLtdyCF6sII6C6slJJtgfb0bPy7l8VtL5iDyz46IKyzdyzW",
        "tKAn394dm7MYR1RlUBEfqFUyNK7C+pVMVoTwCC2V4QKBgQD64syfiQ2oeUlLYDm4",
        "CcKSP3RnES02bcTyEDFSuGyyS1jldI4A8GXHJ/lG5EYgiYa1RUivge4lJrlNfjyf",
        "dV230xgKms7+JiXqag1FI+3mqjAgg4mYiNjaao8N8O3/PD59wMPeWYImsWXNyeHS",
        "55rUKiHERtCcvdzKl4u35ZtTqQKBgQDNKnX2bVqOJ4WSqCgHRhOm386ugPHfy+8j",
        "m6cicmUR46ND6ggBB03bCnEG9OtGisxTo/TuYVRu3WP4KjoJs2LD5fwdwJqpgtHl",
        "yVsk45Y1Hfo+7M6lAuR8rzCi6kHHNb0HyBmZjysHWZsn79ZM+sQnLpgaYgQGRbKV",
        "DZWlbw7g7QKBgQCl1u+98UGXAP1jFutwbPsx40IVszP4y5ypCe0gqgon3UiY/G+1",
        "zTLp79GGe/SjI2VpQ7AlW7TI2A0bXXvDSDi3/5Dfya9ULnFXv9yfvH1QwWToySpW",
        "Kvd1gYSoiX84/WCtjZOr0e0HmLIb0vw0hqZA4szJSqoxQgvF22EfIWaIaQKBgQCf",
        "34+OmMYw8fEvSCPxDxVvOwW2i7pvV14hFEDYIeZKW2W1HWBhVMzBfFB5SE8yaCQy",
        "pRfOzj9aKOCm2FjjiErVNpkQoi6jGtLvScnhZAt/lr2TXTrl8OwVkPrIaN0bG/AS",
        "aUYxmBPCpXu3UjhfQiWqFq/mFyzlqlgvuCc9g95HPQKBgAscKP8mLxdKwOgX8yFW",
        "GcZ0izY/30012ajdHY+/QK5lsMoxTnn0skdS+spLxaS5ZEO4qvPVb8RAoCkWMMal",
        "2pOhmquJQVDPDLuZHdrIiKiDM20dy9sMfHygWcZjQ4WSxf/J7T9canLZIXFhHAZT",
        "3wc9h4G8BBCtWN2TN/LsGZdB"
    );
    let pub_rsa_b64 = concat!(
        "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAyRE6rHuNR0QbHO3H3Kt2",
        "pOKGVhQqGZXInOduQNxXzuKlvQTLUTv4l4sggh5/CYYi/cvI+SXVT9kPWSKXxJXB",
        "Xd/4LkvcPuUakBoAkfh+eiFVMh2VrUyWyj3MFl0HTVF9KwRXLAcwkREiS3npThHR",
        "yIxuy0ZMeZfxVL5arMhw1SRELB8HoGfG/AtH89BIE9jDBHZ9dLelK9a184zAf8Lw",
        "oPLxvJb3Il5nncqPcSfKDDodMFBIMc4lQzDKL5gvmiXLXB1AGLm8KBjfE8s3L5xq",
        "i+yUod+j8MtvIj812dkS4QMiRVN/by2h3ZY8LYVGrqZXZTcgn2ujn8uKjXLZVD5T",
        "dQIDAQAB"
    );

    let priv_pem = format!(
        "-----BEGIN {}-----\n{}\n-----END {}-----\n",
        "PRIVATE KEY", priv_rsa_b64, "PRIVATE KEY"
    );
    let rsa_enc = EncodingKey::from_rsa_pem(priv_pem.as_bytes()).expect("rsa priv pem");
    let pub_pem = format!(
        "-----BEGIN {}-----\n{}\n-----END {}-----\n",
        "PUBLIC KEY", pub_rsa_b64, "PUBLIC KEY"
    );
    let rsa_dec = DecodingKey::from_rsa_pem(pub_pem.as_bytes()).expect("rsa pub pem");
    let mut rsa_jwk = Jwk::from_decoding_key(&rsa_dec, Some(Algorithm::RS256)).expect("rsa jwk");
    rsa_jwk.common.key_id = Some("rsa-kid-01".to_string());
    let jwks_json = serde_json::to_string(&JwkSet {
        keys: vec![rsa_jwk],
    })
    .expect("jwks str");

    let auth = OidcAuthenticator::new(
        &OidcConfig {
            public_key_pem: Some(pub_pem.clone()),
            jwks_json: Some(jwks_json),
            ..OidcConfig::default()
        },
        None,
    )
    .expect("rsa auth");

    let claims = TestClaims {
        sub: "svc_ci".to_string(),
        role: "reviewer_bot".to_string(),
        tenant_id: Some("ci_tenant".to_string()),
        iss: None,
        aud: None,
        exp: jsonwebtoken::get_current_timestamp() + 300,
    };
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("rsa-kid-01".to_string());
    let rs256_tok = encode(&header, &claims, &rsa_enc).expect("encode rs256");
    let principal = auth.verify_token(&rs256_tok).expect("verify rs256");
    assert_eq!(principal.subject, "svc_ci");
    assert_eq!(principal.role, "reviewer_bot");

    let confusion_enc = EncodingKey::from_secret(pub_pem.as_bytes()).expect("confusion hs256");
    let confusion_tok =
        encode(&Header::new(Algorithm::HS256), &claims, &confusion_enc).expect("encode confusion");
    assert!(matches!(
        auth.verify_token(&confusion_tok),
        Err(EnterpriseError::Unauthorized(_))
    ));
}

#[test]
fn oidc_rejects_symmetric_oct_jwk_in_jwks_fail_closed() {
    let oct_jwks = r#"{
        "keys": [
            {
                "kty": "oct",
                "kid": "sym-01",
                "alg": "HS256",
                "k": "ZHVtbXktc3ltbWV0cmljLWp3ay1zZWNyZXQta2V5LTAw"
            }
        ]
    }"#;
    let err = OidcAuthenticator::new(
        &OidcConfig {
            jwks_json: Some(oct_jwks.to_string()),
            ..OidcConfig::default()
        },
        None,
    )
    .expect_err("symmetric oct JWK in JWKS must be rejected Fail-Closed");
    match err {
        EnterpriseError::InvalidConfig(msg) => {
            assert!(
                msg.contains("symmetric oct JWK prohibited in JWKS"),
                "unexpected error message: {msg}"
            );
        }
        other => panic!("expected InvalidConfig, got {other:?}"),
    }
}
