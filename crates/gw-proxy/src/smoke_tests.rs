use std::sync::Arc;

use axum::body::Body;
use gw_vault::SecretRedactor;
use http::{Request, StatusCode};
use tower::ServiceExt;

use crate::{has_embedded_spa, router, ProxyState};

#[tokio::test]
async fn healthz_returns_ok_json() {
    let app = router(ProxyState::new(
        "127.0.0.1:8787",
        Arc::new(SecretRedactor::new()),
    ));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body bytes");
    let parsed: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(parsed["status"], "ok");
    assert_eq!(parsed["bind"], "127.0.0.1:8787");
}

#[tokio::test]
async fn healthz_scrubs_registered_secrets() {
    let redactor = Arc::new(SecretRedactor::new());
    let dummy = "dummy-proxy-health-secret-9999";
    redactor.register_secret(dummy).expect("register secret");
    let app = router(ProxyState::new(format!("127.0.0.1:8787#{dummy}"), redactor));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body bytes");
    let raw = String::from_utf8(body.to_vec()).expect("utf8");
    assert!(!raw.contains(dummy));
    assert!(raw.contains(gw_vault::REDACTION_MARKER));
}

#[tokio::test]
async fn console_renders_open_webui_base_tokens_and_probe() {
    let app = router(ProxyState::new(
        "127.0.0.1:8787",
        Arc::new(SecretRedactor::new()),
    ));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/console")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body bytes");
    let html = String::from_utf8(body.to_vec()).expect("utf8");
    if html_has_embedded_or_fallback(&html) {
        assert!(html.contains("/healthz") || html.contains("<div id=\"app\">"));
    } else {
        panic!("unexpected console html: {html}");
    }
}

fn html_has_embedded_or_fallback(html: &str) -> bool {
    if has_embedded_spa() {
        html.contains("<div id=\"app\">")
            && html.contains("classList.toggle('light', !isDark)")
            && html.contains("Agentic AI Gateway")
    } else {
        html.contains("--color-base-900")
            && html.contains("--cta-bg: var(--color-base-0)")
            && html.contains("--cta-fg: var(--color-base-1000)")
            && html.contains("/healthz")
            && html.contains("classList.toggle('light', !isDark)")
    }
}
