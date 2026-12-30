use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::casbin_gov::EgressMode;
use crate::error::EnterpriseError;
use crate::otel_export::{ExporterWorker, OtelCommand};

pub const OTEL_ATTR_EGRESS_MODE: &str = "gw.egress_mode";
pub const OTEL_ATTR_PSEUDONYM_REPLACEMENTS: &str = "gw.pseudonym_replacements";
pub const OTEL_ATTR_SCENE: &str = "gw.scene";
pub const OTEL_ATTR_CLASSIFICATION: &str = "gw.classification";
pub const OTEL_ATTR_ROLE: &str = "gw.role";
pub const OTEL_ATTR_TRACK_ID: &str = "gw.track_id";
pub const OTEL_ATTR_TIER: &str = "gw.tier";
pub const OTEL_ATTR_CASBIN_VERDICT: &str = "gw.casbin_verdict";

const FORBIDDEN_RAW_PROMPT_ATTR_KEYS: &[&str] = &[
    "prompt",
    "raw_prompt",
    "messages",
    "gw.prompt",
    "gw.raw_prompt",
    "gw.messages",
];

/// W3C Trace Context (`00-<32hex>-<16hex>-<2hex>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    pub trace_flags: u8,
}

impl TraceContext {
    /// Generates a fresh root W3C [`TraceContext`] backed by `Uuid::new_v4`.
    #[must_use]
    pub fn new_root() -> Self {
        Self {
            trace_id: generate_non_zero_hex_32(),
            span_id: generate_non_zero_hex_16(),
            parent_span_id: None,
            trace_flags: 0x01,
        }
    }

    /// Parses a W3C `traceparent` header (`00-<32hex>-<16hex>-<2hex>`), rejecting
    /// malformed formats and all-zero `trace_id` / `span_id` values per W3C Trace Context spec.
    #[must_use]
    pub fn parse_traceparent(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().split('-');
        let version = parts.next()?;
        let trace_raw = parts.next()?;
        let span_raw = parts.next()?;
        let flags_raw = parts.next()?;
        if parts.next().is_some()
            || version != "00"
            || trace_raw.len() != 32
            || span_raw.len() != 16
            || flags_raw.len() != 2
        {
            return None;
        }
        if !trace_raw.bytes().all(|b| b.is_ascii_hexdigit())
            || trace_raw.bytes().all(|b| b == b'0')
            || !span_raw.bytes().all(|b| b.is_ascii_hexdigit())
            || span_raw.bytes().all(|b| b == b'0')
            || !flags_raw.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let trace_flags = u8::from_str_radix(flags_raw, 16).ok()?;
        Some(Self {
            trace_id: trace_raw.to_ascii_lowercase(),
            span_id: span_raw.to_ascii_lowercase(),
            parent_span_id: None,
            trace_flags,
        })
    }

    /// Parses an incoming `traceparent` header or falls back to a fresh UUID-backed root context.
    #[must_use]
    pub fn from_traceparent(header: Option<&str>) -> Self {
        header
            .and_then(Self::parse_traceparent)
            .unwrap_or_else(Self::new_root)
    }

    /// Derives a child span context preserving `trace_id` and `trace_flags`.
    #[must_use]
    pub fn child_span(&self) -> Self {
        Self {
            trace_id: self.trace_id.clone(),
            span_id: generate_non_zero_hex_16(),
            parent_span_id: Some(self.span_id.clone()),
            trace_flags: self.trace_flags,
        }
    }

    /// Formats as canonical W3C `traceparent` header (`00-<32hex>-<16hex>-<2hex>`).
    #[must_use]
    pub fn to_traceparent(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            self.trace_id, self.span_id, self.trace_flags
        )
    }
}

/// Scrubbed metadata-only span exported via OTLP/HTTP JSON and exposed on `/api/governance/traces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewaySpan {
    pub trace_id: String,
    pub span_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    pub name: String,
    pub start_time_unix_nano: u64,
    pub end_time_unix_nano: u64,
    pub status_code: u16,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
}

impl GatewaySpan {
    /// Attaches canonical governance DLP metadata (`gw.egress_mode`, `gw.pseudonym_replacements`).
    #[must_use]
    pub fn with_governance_metadata(
        mut self,
        egress_mode: EgressMode,
        pseudonym_replacements: u64,
    ) -> Self {
        self.attributes.insert(
            OTEL_ATTR_EGRESS_MODE.to_string(),
            egress_mode.as_str().to_string(),
        );
        self.attributes.insert(
            OTEL_ATTR_PSEUDONYM_REPLACEMENTS.to_string(),
            pseudonym_replacements.to_string(),
        );
        self
    }
}

/// Point-in-time snapshot returned by `GET /api/governance/traces`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtelTracesSnapshot {
    pub spans: Vec<GatewaySpan>,
    pub exported_spans: u64,
    pub dropped_spans: u64,
}

/// Configuration for [`OtelTracer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtelTracerConfig {
    pub service_name: String,
    pub otlp_http_endpoint: Option<String>,
    pub ring_capacity: usize,
    pub channel_capacity: usize,
    pub max_batch_size: usize,
}

impl Default for OtelTracerConfig {
    fn default() -> Self {
        Self {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some("http://127.0.0.1:4318/v1/traces".to_string()),
            ring_capacity: 128,
            channel_capacity: 1024,
            max_batch_size: 64,
        }
    }
}

struct OtelTracerInner {
    sender: RwLock<Option<mpsc::Sender<OtelCommand>>>,
    redactor: SecretRedactor,
    ring: RwLock<VecDeque<GatewaySpan>>,
    ring_capacity: usize,
    exported_spans: Arc<AtomicU64>,
    dropped_spans: Arc<AtomicU64>,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for OtelTracerInner {
    fn drop(&mut self) {
        let maybe_tx = self.sender.get_mut().ok().and_then(Option::take);
        if let Some(tx) = maybe_tx {
            let _ = tx.try_send(OtelCommand::Shutdown);
            drop(tx);
        }
        if let Ok(guard) = self.worker_handle.get_mut() {
            if let Some(handle) = guard.take() {
                if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
                    drop(rt_handle.spawn_blocking(move || {
                        let _ = handle.join();
                    }));
                } else {
                    let _ = handle.join();
                }
            }
        }
    }
}

/// Non-blocking OTLP/HTTP JSON (`POST /v1/traces`) batch exporter and bounded ring buffer.
#[derive(Clone)]
pub struct OtelTracer {
    inner: Arc<OtelTracerInner>,
}

impl std::fmt::Debug for OtelTracer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OtelTracer")
            .field(
                "exported_spans",
                &self.inner.exported_spans.load(Ordering::Relaxed),
            )
            .field(
                "dropped_spans",
                &self.inner.dropped_spans.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl OtelTracer {
    #[must_use]
    pub fn new(config: OtelTracerConfig, redactor: SecretRedactor) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self::with_client(config, redactor, client)
    }

    #[must_use]
    pub fn with_client(
        config: OtelTracerConfig,
        redactor: SecretRedactor,
        client: reqwest::Client,
    ) -> Self {
        let channel_cap = config.channel_capacity.max(1);
        let ring_cap = config.ring_capacity;
        let max_batch = config.max_batch_size.max(1);
        let service_name = if config.service_name.trim().is_empty() {
            "agentic-ai-gateway".to_string()
        } else {
            config.service_name.trim().to_string()
        };
        let endpoint = config
            .otlp_http_endpoint
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let (sender, receiver) = mpsc::channel(channel_cap);
        let exported_spans = Arc::new(AtomicU64::new(0));
        let dropped_spans = Arc::new(AtomicU64::new(0));
        let worker = ExporterWorker::new(
            client,
            endpoint,
            service_name,
            max_batch,
            Arc::clone(&exported_spans),
            Arc::clone(&dropped_spans),
        );

        let worker_handle = std::thread::Builder::new()
            .name("gw-otel-exporter".to_string())
            .spawn(move || {
                if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    runtime.block_on(worker.run(receiver));
                }
            })
            .ok();

        Self {
            inner: Arc::new(OtelTracerInner {
                sender: RwLock::new(Some(sender)),
                redactor,
                ring: RwLock::new(VecDeque::with_capacity(ring_cap.min(256))),
                ring_capacity: ring_cap,
                exported_spans,
                dropped_spans,
                worker_handle: Mutex::new(worker_handle),
            }),
        }
    }

    /// Scrubs all span attribute keys/values via [`SecretRedactor::redact`], strips raw-prompt
    /// keys, unconditionally updates the bounded in-memory ring, and enqueues non-blocking OTLP export.
    pub fn record_span_non_blocking(&self, span: GatewaySpan) {
        let scrubbed = scrub_span(span, &self.inner.redactor);
        if self.inner.ring_capacity > 0 {
            if let Ok(mut ring) = self.inner.ring.write() {
                if ring.len() >= self.inner.ring_capacity {
                    ring.pop_front();
                }
                ring.push_back(scrubbed.clone());
            }
        }

        let send_ok = self.inner.sender.read().is_ok_and(|guard| {
            guard
                .as_ref()
                .is_some_and(|tx| tx.try_send(OtelCommand::Span(scrubbed)).is_ok())
        });

        if !send_ok {
            let dropped = self.inner.dropped_spans.fetch_add(1, Ordering::Relaxed) + 1;
            tracing::warn!(
                dropped_spans = dropped,
                "otel span channel full or closed; dropping external export to keep hot path non-blocking"
            );
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> OtelTracesSnapshot {
        let spans = self
            .inner
            .ring
            .read()
            .map_or_else(|_| Vec::new(), |g| g.iter().cloned().collect());
        OtelTracesSnapshot {
            spans,
            exported_spans: self.inner.exported_spans.load(Ordering::Relaxed),
            dropped_spans: self.inner.dropped_spans.load(Ordering::Relaxed),
        }
    }

    pub async fn flush(&self) -> Result<(), EnterpriseError> {
        let (tx, rx) = oneshot::channel();
        let sender = self
            .inner
            .sender
            .read()
            .map_err(|_| EnterpriseError::Otel("otel sender lock poisoned".to_string()))?
            .clone()
            .ok_or_else(|| EnterpriseError::Otel("otel exporter channel closed".to_string()))?;
        sender
            .send(OtelCommand::Flush(tx))
            .await
            .map_err(|_| EnterpriseError::Otel("otel exporter channel closed".to_string()))?;
        rx.await
            .map_err(|_| EnterpriseError::Otel("otel flush interrupted".to_string()))
    }

    /// Gracefully flushes remaining queued spans, closes the exporter channel, and awaits the
    /// background exporter thread via `tokio::task::spawn_blocking` without blocking Tokio workers.
    pub async fn shutdown(&self) -> Result<(), EnterpriseError> {
        let maybe_sender = self
            .inner
            .sender
            .write()
            .map_err(|_| EnterpriseError::Otel("otel sender lock poisoned".to_string()))?
            .take();
        if let Some(sender) = maybe_sender {
            let _ = sender.send(OtelCommand::Shutdown).await;
            drop(sender);
        }
        let maybe_handle = self
            .inner
            .worker_handle
            .lock()
            .map_err(|_| EnterpriseError::Otel("otel worker handle lock poisoned".to_string()))?
            .take();
        if let Some(handle) = maybe_handle {
            tokio::task::spawn_blocking(move || {
                let _ = handle.join();
            })
            .await
            .map_err(|err| {
                EnterpriseError::Otel(format!("otel exporter shutdown task failed: {err}"))
            })?;
        }
        Ok(())
    }
}

fn scrub_span(span: GatewaySpan, redactor: &SecretRedactor) -> GatewaySpan {
    let mut clean_attrs = BTreeMap::new();
    for (k, v) in span.attributes {
        let trimmed_key = k.trim();
        if FORBIDDEN_RAW_PROMPT_ATTR_KEYS
            .iter()
            .any(|banned| trimmed_key.eq_ignore_ascii_case(banned))
        {
            continue;
        }
        clean_attrs.insert(redactor.redact(trimmed_key), redactor.redact(&v));
    }
    GatewaySpan {
        trace_id: span.trace_id,
        span_id: span.span_id,
        parent_span_id: span.parent_span_id,
        name: redactor.redact(&span.name),
        start_time_unix_nano: span.start_time_unix_nano,
        end_time_unix_nano: span.end_time_unix_nano,
        status_code: span.status_code,
        attributes: clean_attrs,
    }
}

fn generate_non_zero_hex_32() -> String {
    let s = Uuid::new_v4().simple().to_string();
    if s.bytes().all(|b| b == b'0') {
        "00000000000000000000000000000001".to_string()
    } else {
        s
    }
}

fn generate_non_zero_hex_16() -> String {
    let full = Uuid::new_v4().simple().to_string();
    let half = &full[..16];
    if half.bytes().all(|b| b == b'0') {
        "0000000000000001".to_string()
    } else {
        half.to_string()
    }
}
