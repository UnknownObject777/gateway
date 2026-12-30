use std::sync::Arc;

use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde::{Deserialize, Serialize};

use crate::domain::MemoryFuture;
use crate::error::MemoryError;

const FNV_OFFSET_BASIS_64: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME_64: u64 = 0x0100_0000_01b3;

/// Dyn-compatible vector embedding seam used by [`crate::SqliteMemoryStore`] and [`crate::PostgresRedisMemoryStore`].
pub trait EmbeddingProvider: Send + Sync {
    fn dim(&self) -> usize;

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Vec<f32>>;
}

/// Zero-network deterministic signed feature-hashing embedder (default `64` dimensions, L2-normalized).
#[derive(Debug, Clone)]
pub struct DeterministicHashEmbedder {
    dim: usize,
}

impl DeterministicHashEmbedder {
    pub const DEFAULT_DIM: usize = 64;

    pub fn new(dim: usize) -> Result<Self, MemoryError> {
        if dim == 0 {
            return Err(MemoryError::Validation(
                "embedding dimension must be greater than zero".to_string(),
            ));
        }
        Ok(Self { dim })
    }

    #[must_use]
    pub(crate) fn embed_sync(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; self.dim];
        let lowered = text.to_lowercase();

        // 1. Identifier / word tokens (weight 2.0) + snake_case sub-tokens (weight 1.25).
        for token in lowered.split(|ch: char| !(ch.is_alphanumeric() || ch == '_')) {
            if token.is_empty() {
                continue;
            }
            accumulate_feature(&mut vec, "tok:", token, 2.0);
            if token.contains('_') {
                for sub in token.split('_') {
                    if sub.len() >= 2 {
                        accumulate_feature(&mut vec, "sub:", sub, 1.25);
                    }
                }
            }
        }

        // 2. Character 3-grams over compact non-whitespace sequence (weight 0.75).
        let compact: Vec<char> = lowered.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compact.len() < 3 {
            if !compact.is_empty() {
                let s: String = compact.into_iter().collect();
                accumulate_feature(&mut vec, "chr:", &s, 0.75);
            }
        } else {
            let mut trigram = String::with_capacity(12);
            for window in compact.windows(3) {
                trigram.clear();
                for ch in window {
                    trigram.push(*ch);
                }
                accumulate_feature(&mut vec, "tri:", &trigram, 0.75);
            }
        }

        l2_normalize_in_place(&mut vec);
        vec
    }
}

impl Default for DeterministicHashEmbedder {
    fn default() -> Self {
        Self {
            dim: Self::DEFAULT_DIM,
        }
    }
}

impl EmbeddingProvider for DeterministicHashEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Vec<f32>> {
        let vector = self.embed_sync(text);
        Box::pin(async move { Ok(vector) })
    }
}

#[derive(Debug, Serialize)]
struct OpenAiEmbeddingRequest<'a> {
    model: &'a str,
    input: &'a str,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbeddingResponse {
    data: Vec<OpenAiEmbeddingDatum>,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbeddingDatum {
    embedding: Vec<f32>,
}

/// OpenAI-compatible HTTP `/v1/embeddings` adapter backed by `reqwest::Client` (`rustls-tls`).
#[derive(Clone)]
pub struct HttpOpenAiEmbedder {
    client: reqwest::Client,
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
    dim: usize,
    redactor: Arc<SecretRedactor>,
}

impl std::fmt::Debug for HttpOpenAiEmbedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has_api_key = self
            .api_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty());
        let masked_api_key = if has_api_key {
            Some("[REDACTED]")
        } else {
            None
        };
        f.debug_struct("HttpOpenAiEmbedder")
            .field("endpoint_url", &self.redactor.redact(&self.endpoint_url))
            .field("model", &self.model)
            .field("api_key", &masked_api_key)
            .field("has_api_key", &has_api_key)
            .field("dim", &self.dim)
            .finish_non_exhaustive()
    }
}

impl HttpOpenAiEmbedder {
    pub fn new(
        client: reqwest::Client,
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
        dim: usize,
        redactor: Arc<SecretRedactor>,
    ) -> Result<Self, MemoryError> {
        if dim == 0 {
            return Err(MemoryError::Validation(
                "embedding dimension must be greater than zero".to_string(),
            ));
        }
        let raw_base = base_url.into();
        let trimmed_base = raw_base.trim().trim_end_matches('/');
        if trimmed_base.is_empty() {
            return Err(MemoryError::Validation(
                "embedding base_url must not be empty".to_string(),
            ));
        }
        let model_str = model.into();
        if model_str.trim().is_empty() {
            return Err(MemoryError::Validation(
                "embedding model must not be empty".to_string(),
            ));
        }
        let normalized_api_key = api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        if let Some(ref secret) = normalized_api_key {
            redactor.register_secret(secret).map_err(|err| {
                MemoryError::Embedding(format!(
                    "failed registering embedder secret: {}",
                    redactor.redact(&err.to_string())
                ))
            })?;
        }
        let endpoint_url = if trimmed_base.ends_with("/v1/embeddings") {
            trimmed_base.to_string()
        } else if trimmed_base.ends_with("/v1") {
            format!("{trimmed_base}/embeddings")
        } else {
            format!("{trimmed_base}/v1/embeddings")
        };

        Ok(Self {
            client,
            endpoint_url,
            model: model_str,
            api_key: normalized_api_key,
            dim,
            redactor,
        })
    }

    fn scrub_error(&self, raw: &str) -> String {
        let scrubbed = self.redactor.redact(raw);
        if let Some(token) = self.api_key.as_deref() {
            if !token.is_empty() && scrubbed.contains(token) {
                return scrubbed.replace(token, REDACTION_MARKER);
            }
        }
        scrubbed
    }
}

impl EmbeddingProvider for HttpOpenAiEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Vec<f32>> {
        Box::pin(async move {
            let mut req = self
                .client
                .post(&self.endpoint_url)
                .json(&OpenAiEmbeddingRequest {
                    model: &self.model,
                    input: text,
                });
            if let Some(token) = self.api_key.as_deref() {
                if !token.trim().is_empty() {
                    req = req.bearer_auth(token);
                }
            }

            let resp = req.send().await.map_err(|err| {
                MemoryError::Embedding(self.scrub_error(&format!("http request failed: {err}")))
            })?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                let scrubbed_body = self.scrub_error(&body);
                return Err(MemoryError::Embedding(format!(
                    "embeddings endpoint returned HTTP {status}: {scrubbed_body}"
                )));
            }

            let parsed: OpenAiEmbeddingResponse = resp.json().await.map_err(|err| {
                MemoryError::Embedding(
                    self.scrub_error(&format!("invalid embeddings JSON payload: {err}")),
                )
            })?;
            let Some(first) = parsed.data.into_iter().next() else {
                return Err(MemoryError::Embedding(
                    "embeddings response contained empty data array".to_string(),
                ));
            };
            if first.embedding.len() != self.dim {
                return Err(MemoryError::Embedding(format!(
                    "expected embedding dimension {}, received {}",
                    self.dim,
                    first.embedding.len()
                )));
            }
            if first.embedding.iter().any(|v| !v.is_finite()) {
                return Err(MemoryError::Embedding(
                    "embeddings response contained non-finite float".to_string(),
                ));
            }
            let mut vector = first.embedding;
            if l2_normalize_in_place(&mut vector) <= 1e-12 {
                return Err(MemoryError::Embedding(
                    "embeddings response contained zero-norm vector".to_string(),
                ));
            }
            Ok(vector)
        })
    }
}

fn fnv1a64(prefix: &str, token: &str) -> u64 {
    let mut hash = FNV_OFFSET_BASIS_64;
    for byte in prefix.as_bytes().iter().chain(token.as_bytes().iter()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME_64);
    }
    hash
}

fn accumulate_feature(vec: &mut [f32], prefix: &str, feature: &str, weight: f32) {
    if vec.is_empty() {
        return;
    }
    let hash = fnv1a64(prefix, feature);
    let dim_u64 = u64::try_from(vec.len()).unwrap_or(1);
    let bucket = usize::try_from(hash % dim_u64).unwrap_or(0);
    let sign = if ((hash >> 63) & 1) == 0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    if let Some(slot) = vec.get_mut(bucket) {
        *slot += sign * weight;
    }
}

pub(crate) fn l2_normalize_in_place(vec: &mut [f32]) -> f64 {
    let norm_sq: f64 = vec.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    let norm = norm_sq.sqrt();
    if norm > 1e-12 {
        #[allow(clippy::cast_possible_truncation)]
        let inv = (1.0 / norm) as f32;
        for val in vec.iter_mut() {
            *val *= inv;
        }
    }
    norm
}

pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let xf = f64::from(*x);
        let yf = f64::from(*y);
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

pub(crate) fn encode_f32_le_blob(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len().saturating_mul(4));
    for val in vec {
        out.extend_from_slice(&val.to_le_bytes());
    }
    out
}

pub(crate) fn decode_f32_le_blob(bytes: &[u8], expected_dim: usize) -> Option<Vec<f32>> {
    if bytes.len() != expected_dim.saturating_mul(4) {
        return None;
    }
    let (chunks, remainder) = bytes.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(expected_dim);
    for arr in chunks {
        let val = f32::from_le_bytes(*arr);
        if !val.is_finite() {
            return None;
        }
        out.push(val);
    }
    Some(out)
}
