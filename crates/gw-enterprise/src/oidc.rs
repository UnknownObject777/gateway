use std::path::{Path, PathBuf};
use std::sync::Arc;

use gw_vault::CredentialBroker;
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet};
use jsonwebtoken::{decode, decode_header, Algorithm, AlgorithmFamily, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::EnterpriseError;

fn default_role_claim() -> String {
    "role".to_string()
}

/// Verified OIDC / JWT caller identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub subject: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
}

/// Configuration for [`OidcAuthenticator`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key_pem_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_json_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default = "default_role_claim")]
    pub role_claim: String,
}

impl Default for OidcConfig {
    fn default() -> Self {
        Self {
            hmac_secret_ref: None,
            public_key_pem_path: None,
            public_key_pem: None,
            jwks_json_path: None,
            jwks_json: None,
            issuer: None,
            audience: None,
            role_claim: default_role_claim(),
        }
    }
}

/// Evaluates the OIDC Bearer route-protection boundary (`enterprise-governance-and-dlp.md` §1.1.2).
#[must_use]
pub fn is_route_exempt_from_oidc(method: &str, path: &str, is_loopback_bind: bool) -> bool {
    if path == "/v1" || path.starts_with("/v1/") {
        return false;
    }
    if method.eq_ignore_ascii_case("GET")
        && (path == "/healthz"
            || path == "/"
            || path == "/console"
            || path == "/console/"
            || path.starts_with("/assets/"))
    {
        return true;
    }
    is_loopback_bind
        && (path == "/mcp"
            || path.starts_with("/mcp/")
            || path == "/api"
            || path.starts_with("/api/"))
}

#[derive(Clone)]
struct VerificationKey {
    kid: Option<String>,
    alg: Algorithm,
    decoding_key: DecodingKey,
}

struct OidcAuthenticatorInner {
    keys: Vec<VerificationKey>,
    issuer: Option<String>,
    audience: Option<String>,
    role_claim: String,
}

/// Pure-Rust (`jsonwebtoken` `rust_crypto`) Bearer JWT authenticator (`HS256`, `RS256`, `ES256`).
#[derive(Clone)]
pub struct OidcAuthenticator {
    inner: Arc<OidcAuthenticatorInner>,
}

impl std::fmt::Debug for OidcAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcAuthenticator")
            .field("verification_keys_count", &self.inner.keys.len())
            .field("issuer", &self.inner.issuer)
            .field("audience", &self.inner.audience)
            .finish_non_exhaustive()
    }
}

impl OidcAuthenticator {
    /// Builds an [`OidcAuthenticator`], failing closed if zero valid verification key sources exist.
    pub fn new(
        config: &OidcConfig,
        broker: Option<&CredentialBroker>,
    ) -> Result<Self, EnterpriseError> {
        let role_claim = config.role_claim.trim();
        if role_claim.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "oidc role_claim must not be empty".to_string(),
            ));
        }
        let mut keys = Vec::new();

        if let Some(trimmed_ref) = config
            .hmac_secret_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let cred_broker = broker.ok_or_else(|| {
                EnterpriseError::InvalidConfig(
                    "CredentialBroker is required to resolve oidc.hmac_secret_ref".to_string(),
                )
            })?;
            let secret_val = cred_broker.resolve(trimmed_ref).map_err(|err| {
                EnterpriseError::InvalidConfig(format!(
                    "failed to resolve oidc.hmac_secret_ref '{trimmed_ref}': {err}"
                ))
            })?;
            let decoding_key = DecodingKey::from_secret(secret_val.as_bytes()).map_err(|err| {
                EnterpriseError::InvalidConfig(format!("invalid HMAC secret key: {err}"))
            })?;
            keys.push(VerificationKey {
                kid: None,
                alg: Algorithm::HS256,
                decoding_key,
            });
        }

        if let Some(ref pem_path) = config.public_key_pem_path {
            keys.push(parse_public_key_pem(&read_non_empty_file(
                pem_path,
                "oidc.public_key_pem_path",
            )?)?);
        }
        if let Some(inline_pem) = config
            .public_key_pem
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            keys.push(parse_public_key_pem(inline_pem)?);
        }
        if let Some(ref jwks_path) = config.jwks_json_path {
            keys.extend(parse_jwks_json(&read_non_empty_file(
                jwks_path,
                "oidc.jwks_json_path",
            )?)?);
        }
        if let Some(inline_jwks) = config.jwks_json.as_deref().filter(|s| !s.trim().is_empty()) {
            keys.extend(parse_jwks_json(inline_jwks)?);
        }

        if keys.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "OIDC enabled with zero verification key sources configured".to_string(),
            ));
        }

        Ok(Self {
            inner: Arc::new(OidcAuthenticatorInner {
                keys,
                issuer: non_empty_opt(config.issuer.as_deref()),
                audience: non_empty_opt(config.audience.as_deref()),
                role_claim: role_claim.to_string(),
            }),
        })
    }

    /// Validates an HTTP `Authorization: Bearer <jwt>` header Fail-Closed.
    pub fn authenticate_header(
        &self,
        authorization_header: Option<&str>,
    ) -> Result<Principal, EnterpriseError> {
        let raw = authorization_header.map(str::trim).ok_or_else(|| {
            EnterpriseError::Unauthorized("missing Authorization Bearer header".to_string())
        })?;
        let mut parts = raw.splitn(2, char::is_whitespace);
        let scheme = parts.next().unwrap_or("");
        let token = parts.next().map_or("", str::trim);
        if !scheme.eq_ignore_ascii_case("Bearer") || token.is_empty() {
            return Err(EnterpriseError::Unauthorized(
                "Authorization header must use 'Bearer <jwt>' scheme".to_string(),
            ));
        }
        self.verify_token(token)
    }

    /// Verifies a raw JWT (`HS256` / `RS256` / `ES256`), checking `exp`, `iss`, and `aud`.
    pub fn verify_token(&self, token: &str) -> Result<Principal, EnterpriseError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(EnterpriseError::Unauthorized("empty Bearer token".into()));
        }
        let header = decode_header(trimmed)
            .map_err(|err| EnterpriseError::Unauthorized(format!("malformed JWT header: {err}")))?;
        if !matches!(
            header.alg,
            Algorithm::HS256 | Algorithm::RS256 | Algorithm::ES256
        ) {
            return Err(EnterpriseError::Unauthorized(format!(
                "unsupported JWT algorithm '{:?}'",
                header.alg
            )));
        }

        let mut validation = Validation::new(header.alg);
        validation.leeway = 0;
        validation.validate_exp = true;
        let mut required_claims = vec!["exp", "sub"];
        if let Some(ref iss) = self.inner.issuer {
            required_claims.push("iss");
            validation.set_issuer(&[iss.as_str()]);
        }
        if let Some(ref aud) = self.inner.audience {
            required_claims.push("aud");
            validation.set_audience(&[aud.as_str()]);
        } else {
            validation.validate_aud = false;
        }
        validation.set_required_spec_claims(&required_claims);

        let candidates = self.select_candidate_keys(header.alg, header.kid.as_deref());
        if candidates.is_empty() {
            return Err(EnterpriseError::Unauthorized(format!(
                "no verification key matches algorithm '{:?}' and kid '{:?}'",
                header.alg, header.kid
            )));
        }

        let mut last_err = String::from("signature verification failed");
        for candidate in candidates {
            match decode::<Map<String, Value>>(trimmed, &candidate.decoding_key, &validation) {
                Ok(token_data) => return self.extract_principal(&token_data.claims),
                Err(err) => last_err = err.to_string(),
            }
        }
        Err(EnterpriseError::Unauthorized(format!(
            "JWT verification failed: {last_err}"
        )))
    }

    fn select_candidate_keys(&self, alg: Algorithm, kid: Option<&str>) -> Vec<&VerificationKey> {
        let mut out = Vec::new();
        if let Some(token_kid) = kid {
            out.extend(
                self.inner
                    .keys
                    .iter()
                    .filter(|k| k.alg == alg && k.kid.as_deref() == Some(token_kid)),
            );
            out.extend(
                self.inner
                    .keys
                    .iter()
                    .filter(|k| k.alg == alg && k.kid.is_none()),
            );
        } else {
            out.extend(self.inner.keys.iter().filter(|k| k.alg == alg));
        }
        out
    }

    fn extract_principal(&self, claims: &Map<String, Value>) -> Result<Principal, EnterpriseError> {
        if let Some(ref expected_iss) = self.inner.issuer {
            let actual_iss =
                non_empty_opt(claims.get("iss").and_then(Value::as_str)).ok_or_else(|| {
                    EnterpriseError::Unauthorized("JWT missing non-empty 'iss' claim".to_string())
                })?;
            if actual_iss != *expected_iss {
                return Err(EnterpriseError::Unauthorized(
                    "JWT 'iss' claim does not match configured issuer".to_string(),
                ));
            }
        }
        if let Some(ref expected_aud) = self.inner.audience {
            if !claim_contains_audience(claims.get("aud"), expected_aud) {
                return Err(EnterpriseError::Unauthorized(
                    "JWT missing or mismatched 'aud' claim".to_string(),
                ));
            }
        }
        let subject =
            non_empty_opt(claims.get("sub").and_then(Value::as_str)).ok_or_else(|| {
                EnterpriseError::Unauthorized("JWT missing non-empty 'sub' claim".to_string())
            })?;
        let role = extract_role_value(claims.get(&self.inner.role_claim)).ok_or_else(|| {
            EnterpriseError::Unauthorized(format!(
                "JWT missing non-empty '{}' claim",
                self.inner.role_claim
            ))
        })?;
        let tenant_id = non_empty_opt(claims.get("tenant_id").and_then(Value::as_str));
        Ok(Principal {
            subject,
            role,
            tenant_id,
        })
    }
}

fn claim_contains_audience(val: Option<&Value>, expected: &str) -> bool {
    match val {
        Some(Value::String(s)) => !s.trim().is_empty() && s == expected,
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .any(|s| !s.trim().is_empty() && s == expected),
        _ => false,
    }
}

fn non_empty_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn extract_role_value(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => non_empty_opt(Some(s)),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .find_map(|s| non_empty_opt(Some(s))),
        _ => None,
    }
}

fn read_non_empty_file(path: &Path, label: &str) -> Result<String, EnterpriseError> {
    let content = std::fs::read_to_string(path).map_err(|err| {
        EnterpriseError::InvalidConfig(format!(
            "failed to read {label} '{}': {err}",
            path.display()
        ))
    })?;
    if content.trim().is_empty() {
        return Err(EnterpriseError::InvalidConfig(format!(
            "{label} '{}' must not be empty",
            path.display()
        )));
    }
    Ok(content)
}

fn parse_public_key_pem(pem_text: &str) -> Result<VerificationKey, EnterpriseError> {
    let bytes = pem_text.as_bytes();
    if let Ok(decoding_key) = DecodingKey::from_rsa_pem(bytes) {
        return Ok(VerificationKey {
            kid: None,
            alg: Algorithm::RS256,
            decoding_key,
        });
    }
    if let Ok(decoding_key) = DecodingKey::from_ec_pem(bytes) {
        return Ok(VerificationKey {
            kid: None,
            alg: Algorithm::ES256,
            decoding_key,
        });
    }
    Err(EnterpriseError::InvalidConfig(
        "failed to parse public key PEM as RSA (RS256) or EC P-256 (ES256)".to_string(),
    ))
}

fn parse_jwks_json(jwks_text: &str) -> Result<Vec<VerificationKey>, EnterpriseError> {
    let jwk_set: JwkSet = serde_json::from_str(jwks_text).map_err(|err| {
        EnterpriseError::InvalidConfig(format!("failed to parse JWKS JSON: {err}"))
    })?;
    if jwk_set.keys.is_empty() {
        return Err(EnterpriseError::InvalidConfig(
            "JWKS JSON contains zero keys".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(jwk_set.keys.len());
    for jwk in &jwk_set.keys {
        if matches!(jwk.algorithm, AlgorithmParameters::OctetKey(_)) {
            return Err(EnterpriseError::InvalidConfig(
                "symmetric oct JWK prohibited in JWKS; use vault:// hmac_secret_ref".to_string(),
            ));
        }
        let decoding_key = DecodingKey::from_jwk(jwk).map_err(|err| {
            EnterpriseError::InvalidConfig(format!("invalid JWK key material: {err}"))
        })?;
        let alg = match decoding_key.family() {
            AlgorithmFamily::Rsa => Algorithm::RS256,
            AlgorithmFamily::Ec => Algorithm::ES256,
            AlgorithmFamily::Hmac => {
                return Err(EnterpriseError::InvalidConfig(
                    "symmetric oct JWK prohibited in JWKS; use vault:// hmac_secret_ref"
                        .to_string(),
                ));
            }
            other @ AlgorithmFamily::Ed => {
                return Err(EnterpriseError::InvalidConfig(format!(
                    "unsupported JWK algorithm family '{other:?}'"
                )));
            }
        };
        if let Some(key_alg) = jwk.common.key_algorithm {
            let declared = Algorithm::try_from(key_alg).map_err(|err| {
                EnterpriseError::InvalidConfig(format!("unsupported JWK 'alg': {err}"))
            })?;
            if declared != alg {
                return Err(EnterpriseError::InvalidConfig(format!(
                    "JWK declared alg '{declared:?}' mismatches supported asymmetric family (RS256, ES256)"
                )));
            }
        }
        out.push(VerificationKey {
            kid: jwk.common.key_id.clone(),
            alg,
            decoding_key,
        });
    }
    Ok(out)
}
