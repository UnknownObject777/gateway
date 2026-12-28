//! `Compute Plane` HTTP router (`GET /healthz`, `GET /`, `GET /console`).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, Json};
use axum::routing::get;
use axum::Router;
use gw_core::HealthStatus;
use gw_vault::SecretRedactor;
use thiserror::Error;
use tokio::net::TcpListener;

const CONSOLE_HTML: &str = r#"<!doctype html>
<html lang="en" class="light">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Agentic AI Gateway — Console</title>
  <style>
    :root {
      --color-base-0: #ffffff;
      --color-base-50: oklch(0.98 0 0);
      --color-base-100: oklch(0.94 0 0);
      --color-base-200: oklch(0.92 0 0);
      --color-base-500: oklch(0.69 0 0);
      --color-base-700: oklch(0.42 0 0);
      --color-base-850: oklch(0.27 0 0);
      --color-base-900: oklch(0.18 0 0);
      --color-base-950: oklch(0.14 0 0);
      --color-base-1000: #000000;
      --bg: var(--color-base-0);
      --surface: var(--color-base-50);
      --border: var(--color-base-200);
      --fg: var(--color-base-900);
      --muted: var(--color-base-500);
      --cta-bg: var(--color-base-900);
      --cta-fg: var(--color-base-0);
      --font-sans: 'Inter', -apple-system, BlinkMacSystemFont, system-ui, sans-serif;
      --font-mono: 'JetBrains Mono', ui-monospace, SFMono-Regular, monospace;
    }
    html.dark {
      --bg: var(--color-base-900);
      --surface: var(--color-base-950);
      --border: var(--color-base-850);
      --fg: var(--color-base-0);
      --muted: var(--color-base-500);
      --cta-bg: var(--color-base-0);
      --cta-fg: var(--color-base-1000);
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      background: var(--bg);
      color: var(--fg);
      font-family: var(--font-sans);
      padding: 2rem;
    }
    .shell {
      max-width: 56rem;
      margin: 0 auto;
      background: var(--surface);
      border: 1px solid var(--border);
      border-radius: 16px;
      padding: 1.5rem;
    }
    .header {
      display: flex;
      justify-content: space-between;
      align-items: center;
      margin-bottom: 1rem;
    }
    h1 { font-size: 1.125rem; font-weight: 500; margin: 0; }
    .badge {
      font-size: 0.75rem;
      padding: 0.25rem 0.625rem;
      border-radius: 9999px;
      border: 1px solid var(--border);
      background: var(--bg);
    }
    .actions { display: flex; gap: 0.5rem; margin-bottom: 1rem; }
    button {
      font-family: var(--font-sans);
      font-size: 0.8125rem;
      font-weight: 500;
      padding: 0.45rem 0.9rem;
      border-radius: 8px;
      border: 1px solid var(--border);
      background: var(--cta-bg);
      color: var(--cta-fg);
      cursor: pointer;
    }
    button.secondary {
      background: var(--bg);
      color: var(--fg);
    }
    pre {
      margin: 0;
      padding: 1rem;
      border-radius: 12px;
      border: 1px solid var(--border);
      background: var(--bg);
      font-family: var(--font-mono);
      font-size: 0.8125rem;
      overflow-x: auto;
    }
    .muted { color: var(--muted); font-size: 0.8125rem; margin-top: 0.5rem; }
  </style>
</head>
<body>
  <main class="shell">
    <div class="header">
      <h1>Agentic AI Gateway — Observability Console</h1>
      <span id="status-badge" class="badge">probing…</span>
    </div>
    <div class="actions">
      <button id="probe-healthz" type="button">Probe /healthz</button>
      <button id="toggle-theme" type="button" class="secondary">Toggle Dark</button>
    </div>
    <pre id="healthz-output">Waiting for /healthz probe…</pre>
    <p class="muted">Dual-plane microkernel: Compute Plane (/v1/*) + Control Plane (/mcp)</p>
  </main>
  <script>
    const out = document.getElementById('healthz-output');
    const badge = document.getElementById('status-badge');
    async function probeHealthz() {
      try {
        const res = await fetch('/healthz');
        const data = await res.json();
        out.textContent = JSON.stringify(data, null, 2);
        badge.textContent = res.ok ? `status: ${data.status}` : `http ${res.status}`;
      } catch (err) {
        badge.textContent = 'unreachable';
        out.textContent = String(err);
      }
    }
    document.getElementById('probe-healthz').addEventListener('click', probeHealthz);
    document.getElementById('toggle-theme').addEventListener('click', () => {
      const isDark = document.documentElement.classList.toggle('dark');
      document.documentElement.classList.toggle('light', !isDark);
    });
    probeHealthz();
  </script>
</body>
</html>
"#;

/// Shared runtime state for the `Compute Plane` router.
#[derive(Debug, Clone)]
pub struct ProxyState {
    pub bind_addr: String,
    pub redactor: Arc<SecretRedactor>,
}

impl ProxyState {
    #[must_use]
    pub fn new(bind_addr: impl Into<String>, redactor: Arc<SecretRedactor>) -> Self {
        Self {
            bind_addr: bind_addr.into(),
            redactor,
        }
    }
}

/// Builds the Axum `Router` for `gw-proxy`.
pub fn router(state: ProxyState) -> Router {
    Router::new()
        .route("/healthz", get(healthz_handler))
        .route("/", get(console_handler))
        .route("/console", get(console_handler))
        .with_state(state)
}

async fn healthz_handler(
    State(state): State<ProxyState>,
) -> Result<(StatusCode, HeaderMap, Json<serde_json::Value>), StatusCode> {
    let status = HealthStatus::ok(state.bind_addr);
    let mut headers = HeaderMap::new();
    headers.insert(
        "X-Active-Tier",
        HeaderValue::from_static(status.active_tier.as_header_value()),
    );
    headers.insert(
        "X-Route-Trust-Level",
        HeaderValue::from_static(status.route_trust_level.as_header_value()),
    );
    headers.insert(
        "X-Harness-Policy",
        HeaderValue::from_static(status.harness_policy.as_header_value()),
    );
    let serialized =
        serde_json::to_string(&status).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let scrubbed = state.redactor.redact(&serialized);
    let value: serde_json::Value =
        serde_json::from_str(&scrubbed).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((StatusCode::OK, headers, Json(value)))
}

async fn console_handler() -> Html<&'static str> {
    Html(CONSOLE_HTML)
}

/// Binds `bind_addr` and serves the gateway using the shared `redactor` until Ctrl+C.
pub async fn serve(bind_addr: &str, redactor: Arc<SecretRedactor>) -> Result<(), ProxyError> {
    serve_with_state(bind_addr, ProxyState::new(bind_addr, redactor)).await
}

/// Binds `bind_addr` and serves the gateway with an explicit [`ProxyState`] until Ctrl+C.
pub async fn serve_with_state(bind_addr: &str, mut state: ProxyState) -> Result<(), ProxyError> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| ProxyError::Bind {
            addr: bind_addr.to_string(),
            source: err,
        })?;
    let actual_addr = listener
        .local_addr()
        .map_or_else(|_| bind_addr.to_string(), |addr| addr.to_string());
    state.bind_addr = actual_addr.clone();
    tracing::info!(bind = %actual_addr, "gateway listening");

    let app = router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(ProxyError::Serve)
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("failed to bind {addr}: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("axum server error: {0}")]
    Serve(std::io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http::{Request, StatusCode};
    use tower::ServiceExt;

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
        assert!(html.contains("--color-base-900"));
        assert!(html.contains("--cta-bg: var(--color-base-0)"));
        assert!(html.contains("--cta-fg: var(--color-base-1000)"));
        assert!(html.contains("/healthz"));
        assert!(html.contains("classList.toggle('light', !isDark)"));
    }
}
