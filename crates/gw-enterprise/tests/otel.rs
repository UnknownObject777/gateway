use std::collections::BTreeMap;
use std::time::Duration;

use gw_enterprise::{
    EgressMode, GatewaySpan, OtelTracer, OtelTracerConfig, TraceContext, OTEL_ATTR_CASBIN_VERDICT,
    OTEL_ATTR_CLASSIFICATION, OTEL_ATTR_EGRESS_MODE, OTEL_ATTR_PSEUDONYM_REPLACEMENTS,
    OTEL_ATTR_ROLE, OTEL_ATTR_SCENE, OTEL_ATTR_TIER, OTEL_ATTR_TRACK_ID,
};
use gw_vault::{SecretRedactor, REDACTION_MARKER};
use serde_json::Value;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn w3c_traceparent_roundtrips_and_rejects_all_zero_identifiers() {
    let valid_tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let parsed = TraceContext::from_traceparent(Some(valid_tp));
    assert_eq!(parsed.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(parsed.span_id, "00f067aa0ba902b7");
    assert_eq!(parsed.trace_flags, 0x01);
    assert_eq!(parsed.to_traceparent(), valid_tp);

    let child = parsed.child_span();
    assert_eq!(child.trace_id, parsed.trace_id);
    assert_eq!(child.parent_span_id.as_deref(), Some("00f067aa0ba902b7"));
    assert_ne!(child.span_id, parsed.span_id);
    assert_eq!(child.span_id.len(), 16);

    let zero_trace = "00-00000000000000000000000000000000-00f067aa0ba902b7-01";
    let zero_span = "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01";
    let plus_flags = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-+1";
    let non_hex_flags = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-zz";
    assert!(TraceContext::parse_traceparent(zero_trace).is_none());
    assert!(TraceContext::parse_traceparent(zero_span).is_none());
    assert!(TraceContext::parse_traceparent(plus_flags).is_none());
    assert!(TraceContext::parse_traceparent(non_hex_flags).is_none());
    let fallback = TraceContext::from_traceparent(Some(zero_trace));
    assert_ne!(fallback.trace_id, "00000000000000000000000000000000");
    assert_eq!(fallback.trace_id.len(), 32);
    assert_eq!(fallback.span_id.len(), 16);
    let plus_fallback = TraceContext::from_traceparent(Some(plus_flags));
    assert_ne!(plus_fallback.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
}

#[tokio::test]
async fn otel_tracer_scrubs_secrets_maintains_ring_and_exports_otlp_http_json() {
    let parsed = TraceContext::from_traceparent(Some(
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
    ));
    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/traces"))
        .and(header("content-type", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .expect(1..)
        .mount(&mock_server)
        .await;

    let leaked_secret = "dummy-otlp-span-secret-token-7777";
    let redactor = SecretRedactor::new();
    redactor
        .register_secret(leaked_secret)
        .expect("register secret");

    let tracer = OtelTracer::new(
        OtelTracerConfig {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some(format!("{}/v1/traces", mock_server.uri())),
            ring_capacity: 2,
            channel_capacity: 16,
            max_batch_size: 8,
        },
        redactor,
    );

    for idx in 0..3_u64 {
        let mut attrs = BTreeMap::new();
        attrs.insert(OTEL_ATTR_SCENE.to_string(), "refactor".to_string());
        attrs.insert(
            OTEL_ATTR_CLASSIFICATION.to_string(),
            "internal_L2".to_string(),
        );
        attrs.insert(OTEL_ATTR_ROLE.to_string(), "developer".to_string());
        attrs.insert(OTEL_ATTR_TRACK_ID.to_string(), "track_flagship".to_string());
        attrs.insert(OTEL_ATTR_TIER.to_string(), "flagship".to_string());
        attrs.insert(OTEL_ATTR_CASBIN_VERDICT.to_string(), "allow".to_string());
        attrs.insert(
            "gw.upstream_error".to_string(),
            format!("auth failed with {leaked_secret}"),
        );

        let span = GatewaySpan {
            trace_id: parsed.trace_id.clone(),
            span_id: format!("00f067aa0ba9020{idx}"),
            parent_span_id: Some(parsed.span_id.clone()),
            name: format!("POST /v1/chat/completions #{idx}"),
            start_time_unix_nano: 1_700_000_000_000_000_000 + idx * 1_000_000,
            end_time_unix_nano: 1_700_000_000_050_000_000 + idx * 1_000_000,
            status_code: 200,
            attributes: attrs,
        }
        .with_governance_metadata(EgressMode::Pseudonymized, idx);
        assert_eq!(
            span.attributes
                .get(OTEL_ATTR_EGRESS_MODE)
                .map(String::as_str),
            Some("pseudonymized")
        );
        assert_eq!(
            span.attributes
                .get(OTEL_ATTR_PSEUDONYM_REPLACEMENTS)
                .map(String::as_str),
            Some(idx.to_string().as_str())
        );

        tracer.record_span_non_blocking(span);
    }

    tracer.flush().await.expect("flush otel spans");

    let snap = tracer.snapshot();
    assert_eq!(snap.exported_spans, 3);
    assert_eq!(snap.dropped_spans, 0);
    assert_eq!(snap.spans.len(), 2);
    assert_eq!(snap.spans[0].name, "POST /v1/chat/completions #1");
    assert_eq!(snap.spans[1].name, "POST /v1/chat/completions #2");
    for sp in &snap.spans {
        let err_attr = sp
            .attributes
            .get("gw.upstream_error")
            .expect("upstream_error attr");
        assert!(!err_attr.contains(leaked_secret));
        assert!(err_attr.contains(REDACTION_MARKER));
    }

    let received = mock_server
        .received_requests()
        .await
        .expect("received requests");
    assert!(!received.is_empty());
    let mut total_wire_spans = 0_usize;
    for req in &received {
        let body_str = std::str::from_utf8(&req.body).expect("utf8 otlp json");
        assert!(!body_str.contains(leaked_secret));
        assert!(body_str.contains(REDACTION_MARKER));
        let payload: Value = serde_json::from_str(body_str).expect("valid otlp json");
        let spans = payload["resourceSpans"][0]["scopeSpans"][0]["spans"]
            .as_array()
            .expect("spans array");
        total_wire_spans += spans.len();
    }
    assert_eq!(total_wire_spans, 3);
}

#[tokio::test]
async fn otel_tracer_strips_raw_prompt_attributes_and_counts_dropped_exports() {
    let failing_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/traces"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&failing_server)
        .await;

    let fail_tracer = OtelTracer::new(
        OtelTracerConfig {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some(format!("{}/v1/traces", failing_server.uri())),
            ring_capacity: 4,
            channel_capacity: 8,
            max_batch_size: 4,
        },
        SecretRedactor::new(),
    );
    let mut prompt_attrs = BTreeMap::new();
    prompt_attrs.insert("prompt".to_string(), "top secret user prompt".to_string());
    prompt_attrs.insert("gw.prompt".to_string(), "another raw prompt".to_string());
    prompt_attrs.insert("gw.scene".to_string(), "ask".to_string());
    fail_tracer.record_span_non_blocking(GatewaySpan {
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_string(),
        span_id: "00f067aa0ba90299".to_string(),
        parent_span_id: None,
        name: "POST /v1/chat/completions".to_string(),
        start_time_unix_nano: 1,
        end_time_unix_nano: 2,
        status_code: 500,
        attributes: prompt_attrs,
    });
    fail_tracer.flush().await.expect("flush failing export");
    let fail_snap = fail_tracer.snapshot();
    assert_eq!(fail_snap.exported_spans, 0);
    assert_eq!(fail_snap.dropped_spans, 1);
    assert!(!fail_snap.spans[0].attributes.contains_key("prompt"));
    assert!(!fail_snap.spans[0].attributes.contains_key("gw.prompt"));
    assert_eq!(
        fail_snap.spans[0]
            .attributes
            .get("gw.scene")
            .map(String::as_str),
        Some("ask")
    );
}

#[tokio::test]
async fn otel_ring_buffer_updates_unconditionally_even_when_export_channel_is_full() {
    let slow_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/traces"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(250)))
        .mount(&slow_server)
        .await;

    let tracer = OtelTracer::new(
        OtelTracerConfig {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some(format!("{}/v1/traces", slow_server.uri())),
            ring_capacity: 3,
            channel_capacity: 1,
            max_batch_size: 1,
        },
        SecretRedactor::new(),
    );

    for idx in 0..10_u64 {
        tracer.record_span_non_blocking(
            GatewaySpan {
                trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_string(),
                span_id: format!("00f067aa0ba903{idx:02}"),
                parent_span_id: None,
                name: format!("span-{idx}"),
                start_time_unix_nano: idx,
                end_time_unix_nano: idx + 1,
                status_code: 200,
                attributes: BTreeMap::new(),
            }
            .with_governance_metadata(EgressMode::Direct, 0),
        );
    }

    let snap = tracer.snapshot();
    assert!(
        snap.dropped_spans > 0,
        "expected channel overflow to drop external exports"
    );
    assert_eq!(snap.spans.len(), 3);
    assert_eq!(snap.spans[0].name, "span-7");
    assert_eq!(snap.spans[1].name, "span-8");
    assert_eq!(snap.spans[2].name, "span-9");
}

#[tokio::test(flavor = "current_thread")]
async fn otel_tracer_async_shutdown_drains_spans_and_drop_never_blocks_tokio_thread() {
    let slow_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/traces"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(450)))
        .mount(&slow_server)
        .await;

    let endpoint = format!("{}/v1/traces", slow_server.uri());

    // 1. Explicit async `shutdown().await` flushes remaining spans cleanly and is idempotent
    let tracer = OtelTracer::new(
        OtelTracerConfig {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some(endpoint.clone()),
            ring_capacity: 8,
            channel_capacity: 16,
            max_batch_size: 8,
        },
        SecretRedactor::new(),
    );
    tracer.record_span_non_blocking(GatewaySpan {
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_string(),
        span_id: "00f067aa0ba90901".to_string(),
        parent_span_id: None,
        name: "shutdown-flush-span".to_string(),
        start_time_unix_nano: 1,
        end_time_unix_nano: 2,
        status_code: 200,
        attributes: BTreeMap::new(),
    });
    tracer.shutdown().await.expect("async shutdown");
    tracer
        .shutdown()
        .await
        .expect("idempotent second async shutdown");
    assert_eq!(tracer.snapshot().exported_spans, 1);

    // 2. Dropping `OtelTracer` on a Tokio runtime thread while an export is in flight MUST NOT block synchronously
    let drop_tracer = OtelTracer::new(
        OtelTracerConfig {
            service_name: "agentic-ai-gateway".to_string(),
            otlp_http_endpoint: Some(endpoint),
            ring_capacity: 8,
            channel_capacity: 16,
            max_batch_size: 1,
        },
        SecretRedactor::new(),
    );
    drop_tracer.record_span_non_blocking(GatewaySpan {
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_string(),
        span_id: "00f067aa0ba90902".to_string(),
        parent_span_id: None,
        name: "async-drop-span".to_string(),
        start_time_unix_nano: 3,
        end_time_unix_nano: 4,
        status_code: 200,
        attributes: BTreeMap::new(),
    });
    // Yield briefly so the background exporter starts the 450ms HTTP POST
    tokio::time::sleep(Duration::from_millis(40)).await;

    let drop_started = std::time::Instant::now();
    drop(drop_tracer);
    let drop_elapsed = drop_started.elapsed();
    assert!(
        drop_elapsed < Duration::from_millis(150),
        "Drop blocked Tokio runtime thread for {drop_elapsed:?}"
    );
}
