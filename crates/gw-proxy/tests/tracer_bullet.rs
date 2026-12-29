use std::net::SocketAddr;
use std::sync::Arc;

use gw_proxy::{router, ProxyState};
use gw_vault::SecretRedactor;
use tokio::net::TcpListener;

async fn spawn_ephemeral_proxy() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let app = router(ProxyState::new(
        addr.to_string(),
        Arc::new(SecretRedactor::new()),
    ));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("serve ephemeral proxy");
    });
    addr
}

#[tokio::test]
async fn tracer_bullet_ephemeral_healthz_and_console() {
    let addr = spawn_ephemeral_proxy().await;
    let client = reqwest::Client::new();

    let health_resp = client
        .get(format!("http://{addr}/healthz"))
        .send()
        .await
        .expect("GET /healthz");
    assert_eq!(health_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        health_resp
            .headers()
            .get("X-Active-Tier")
            .and_then(|v| v.to_str().ok()),
        Some("flagship_minimal")
    );
    assert_eq!(
        health_resp
            .headers()
            .get("X-Route-Trust-Level")
            .and_then(|v| v.to_str().ok()),
        Some("verified_3rd")
    );

    let health_json: serde_json::Value = health_resp.json().await.expect("healthz json");
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["service"], "agentic-ai-gateway");
    assert!(health_json["version"].is_string());
    assert_eq!(health_json["active_tier"], "flagship_minimal");
    assert_eq!(health_json["route_trust_level"], "verified_3rd");
    assert_eq!(health_json["harness_policy"], "allow_scoped_write");

    let console_resp = client
        .get(format!("http://{addr}/console"))
        .send()
        .await
        .expect("GET /console");
    assert_eq!(console_resp.status(), reqwest::StatusCode::OK);
    let html = console_resp.text().await.expect("console html");
    assert!(html.contains("<html lang=\"en\" class=\"light\">"));
    assert!(html.contains("classList.toggle('light', !isDark)"));
    if gw_proxy::has_embedded_spa() {
        assert!(html.contains("<div id=\"app\"></div>"));
        for marker in ["src=\"/assets/", "href=\"/assets/"] {
            if let Some(start) = html.find(marker) {
                let path_start = start + marker.find('/').expect("slash");
                let rest = &html[path_start..];
                let end = rest.find('"').expect("closing quote");
                let asset_path = &rest[..end];
                let asset_resp = client
                    .get(format!("http://{addr}{asset_path}"))
                    .send()
                    .await
                    .expect("GET embedded asset");
                assert_eq!(
                    asset_resp.status(),
                    reqwest::StatusCode::OK,
                    "asset {asset_path}"
                );
            }
        }
    } else {
        assert!(html.contains("--color-base-0"));
        assert!(html.contains("--color-base-1000"));
        assert!(html.contains("Probe /healthz"));
        assert!(html.contains("id=\"healthz-output\""));
        assert!(html.contains("const isDark = document.documentElement.classList.toggle('dark');"));
    }
}
