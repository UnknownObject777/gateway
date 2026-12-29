use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::otel::GatewaySpan;

pub(crate) enum OtelCommand {
    Span(GatewaySpan),
    Flush(oneshot::Sender<()>),
    Shutdown,
}

pub(crate) struct ExporterWorker {
    client: reqwest::Client,
    endpoint: Option<String>,
    service_name: String,
    max_batch: usize,
    batch: Vec<GatewaySpan>,
    exported_spans: Arc<AtomicU64>,
    dropped_spans: Arc<AtomicU64>,
}

impl ExporterWorker {
    pub(crate) fn new(
        client: reqwest::Client,
        endpoint: Option<String>,
        service_name: String,
        max_batch: usize,
        exported_spans: Arc<AtomicU64>,
        dropped_spans: Arc<AtomicU64>,
    ) -> Self {
        Self {
            client,
            endpoint,
            service_name,
            max_batch,
            batch: Vec::with_capacity(max_batch),
            exported_spans,
            dropped_spans,
        }
    }

    pub(crate) async fn run(mut self, mut receiver: mpsc::Receiver<OtelCommand>) {
        while let Some(first_cmd) = receiver.recv().await {
            if self.handle_command(first_cmd).await {
                return;
            }
            while let Ok(next_cmd) = receiver.try_recv() {
                if self.handle_command(next_cmd).await {
                    return;
                }
            }
            self.flush_batch().await;
        }
        self.flush_batch().await;
    }

    async fn handle_command(&mut self, cmd: OtelCommand) -> bool {
        match cmd {
            OtelCommand::Span(sp) => {
                self.batch.push(sp);
                if self.batch.len() >= self.max_batch {
                    self.flush_batch().await;
                }
                false
            }
            OtelCommand::Flush(tx) => {
                self.flush_batch().await;
                let _ = tx.send(());
                false
            }
            OtelCommand::Shutdown => {
                self.flush_batch().await;
                true
            }
        }
    }

    async fn flush_batch(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        let Some(url) = self.endpoint.as_deref() else {
            self.batch.clear();
            return;
        };

        let count = u64::try_from(self.batch.len()).unwrap_or(0);
        let payload = build_otlp_json_payload(&self.service_name, &self.batch);
        let Ok(body_bytes) = serde_json::to_vec(&payload) else {
            self.dropped_spans.fetch_add(count, Ordering::Relaxed);
            self.batch.clear();
            return;
        };

        match self
            .client
            .post(url)
            .header("content-type", "application/json")
            .body(body_bytes)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                self.exported_spans.fetch_add(count, Ordering::Relaxed);
            }
            Ok(resp) => {
                self.dropped_spans.fetch_add(count, Ordering::Relaxed);
                tracing::warn!(
                    status = %resp.status(),
                    count = self.batch.len(),
                    "OTLP/HTTP trace export returned non-success status"
                );
            }
            Err(err) => {
                self.dropped_spans.fetch_add(count, Ordering::Relaxed);
                tracing::warn!(
                    error = %err,
                    count = self.batch.len(),
                    "OTLP/HTTP trace export request failed"
                );
            }
        }
        self.batch.clear();
    }
}

fn build_otlp_json_payload(service_name: &str, batch: &[GatewaySpan]) -> Value {
    let spans_json: Vec<Value> = batch
        .iter()
        .map(|sp| {
            let attrs: Vec<Value> = sp
                .attributes
                .iter()
                .map(|(k, v)| {
                    json!({
                        "key": k,
                        "value": { "stringValue": v }
                    })
                })
                .collect();
            let otlp_status = if sp.status_code >= 400 { 2 } else { 1 };
            let mut obj = json!({
                "traceId": sp.trace_id,
                "spanId": sp.span_id,
                "name": sp.name,
                "kind": 2,
                "startTimeUnixNano": sp.start_time_unix_nano.to_string(),
                "endTimeUnixNano": sp.end_time_unix_nano.to_string(),
                "attributes": attrs,
                "status": { "code": otlp_status }
            });
            if let Some(ref parent_id) = sp.parent_span_id {
                if let Some(map) = obj.as_object_mut() {
                    map.insert("parentSpanId".to_string(), Value::String(parent_id.clone()));
                }
            }
            obj
        })
        .collect();

    json!({
        "resourceSpans": [
            {
                "resource": {
                    "attributes": [
                        {
                            "key": "service.name",
                            "value": { "stringValue": service_name }
                        }
                    ]
                },
                "scopeSpans": [
                    {
                        "scope": {
                            "name": "gw-enterprise",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "spans": spans_json
                    }
                ]
            }
        ]
    })
}
