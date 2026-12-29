use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

include!(concat!(env!("OUT_DIR"), "/embedded_console_assets.rs"));

/// Returns whether the `@gateway/ui` Svelte SPA was embedded at build time.
#[must_use]
pub const fn has_embedded_spa() -> bool {
    HAS_EMBEDDED_SPA
}

pub(crate) const CONSOLE_HTML: &str = r#"<!doctype html>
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
      --color-base-300: oklch(0.85 0 0);
      --color-base-400: oklch(0.77 0 0);
      --color-base-500: oklch(0.69 0 0);
      --color-base-600: oklch(0.51 0 0);
      --color-base-700: oklch(0.42 0 0);
      --color-base-800: oklch(0.32 0 0);
      --color-base-850: oklch(0.27 0 0);
      --color-base-900: oklch(0.18 0 0);
      --color-base-950: oklch(0.14 0 0);
      --color-base-1000: #000000;
      --bg: var(--color-base-0);
      --surface: var(--color-base-50);
      --surface-alt: var(--color-base-100);
      --border: var(--color-base-200);
      --fg: var(--color-base-900);
      --fg-body: var(--color-base-700);
      --muted: var(--color-base-500);
      --cta-bg: var(--color-base-900);
      --cta-fg: var(--color-base-0);
      --status-success-bg: rgba(34, 197, 94, 0.18);
      --status-success-fg: rgb(21, 128, 61);
      --status-warning-bg: rgba(245, 158, 11, 0.2);
      --status-warning-fg: rgb(180, 83, 9);
      --status-error-bg: rgba(239, 68, 68, 0.2);
      --status-error-fg: rgb(185, 28, 28);
      --status-info-bg: rgba(59, 130, 246, 0.18);
      --status-info-fg: rgb(29, 78, 216);
      --font-sans: 'Inter', -apple-system, BlinkMacSystemFont, system-ui, sans-serif;
      --font-mono: 'JetBrains Mono', ui-monospace, SFMono-Regular, monospace;
    }
    html.dark {
      --bg: var(--color-base-900);
      --surface: var(--color-base-950);
      --surface-alt: var(--color-base-850);
      --border: var(--color-base-850);
      --fg: var(--color-base-0);
      --fg-body: var(--color-base-300);
      --muted: var(--color-base-500);
      --cta-bg: var(--color-base-0);
      --cta-fg: var(--color-base-1000);
      --status-success-fg: rgb(134, 239, 172);
      --status-warning-fg: rgb(252, 211, 77);
      --status-error-fg: rgb(252, 165, 165);
      --status-info-fg: rgb(147, 197, 253);
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      background: var(--bg);
      color: var(--fg);
      font-family: var(--font-sans);
      padding: 1.5rem;
      line-height: 1.45;
    }
    .shell {
      max-width: 72rem;
      margin: 0 auto;
      display: grid;
      gap: 1rem;
    }
    .card {
      background: var(--surface);
      border: 1px solid var(--border);
      border-radius: 16px;
      padding: 1.25rem;
    }
    .header {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 0.75rem;
    }
    .title-group { display: flex; flex-direction: column; gap: 0.25rem; }
    h1 { font-size: 1.125rem; font-weight: 500; margin: 0; }
    h2 { font-size: 0.9375rem; font-weight: 500; margin: 0 0 0.75rem 0; }
    .subtitle { font-size: 0.8125rem; color: var(--muted); margin: 0; }
    .badge {
      display: inline-flex;
      align-items: center;
      font-size: 0.75rem;
      font-weight: 500;
      padding: 0.2rem 0.6rem;
      border-radius: 9999px;
      border: 1px solid var(--border);
      background: var(--bg);
      color: var(--fg);
    }
    .badge-success { background: var(--status-success-bg); color: var(--status-success-fg); border-color: transparent; }
    .badge-warning { background: var(--status-warning-bg); color: var(--status-warning-fg); border-color: transparent; }
    .badge-error { background: var(--status-error-bg); color: var(--status-error-fg); border-color: transparent; }
    .badge-info { background: var(--status-info-bg); color: var(--status-info-fg); border-color: transparent; }
    .actions { display: flex; flex-wrap: wrap; gap: 0.5rem; margin-top: 0.875rem; }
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
    .kpi-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(11rem, 1fr));
      gap: 0.75rem;
    }
    .kpi {
      background: var(--bg);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 0.875rem;
    }
    .kpi-label { font-size: 0.75rem; color: var(--muted); }
    .kpi-value { font-size: 1.25rem; font-weight: 500; margin-top: 0.25rem; font-family: var(--font-mono); }
    .kpi-sub { font-size: 0.75rem; color: var(--fg-body); margin-top: 0.2rem; }
    table {
      width: 100%;
      border-collapse: collapse;
      font-size: 0.8125rem;
    }
    th, td {
      text-align: left;
      padding: 0.55rem 0.65rem;
      border-bottom: 1px solid var(--border);
    }
    th {
      font-size: 0.75rem;
      font-weight: 500;
      color: var(--muted);
    }
    td.mono { font-family: var(--font-mono); font-size: 0.75rem; }
    .table-wrap { overflow-x: auto; }
    .split {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(20rem, 1fr));
      gap: 1rem;
    }
    pre {
      margin: 0;
      padding: 0.875rem;
      border-radius: 12px;
      border: 1px solid var(--border);
      background: var(--bg);
      font-family: var(--font-mono);
      font-size: 0.75rem;
      overflow-x: auto;
      max-height: 18rem;
      overflow-y: auto;
    }
    .empty { color: var(--muted); font-size: 0.8125rem; padding: 0.5rem 0; }
  </style>
</head>
<body>
  <main class="shell">
    <section class="card">
      <div class="header">
        <div class="title-group">
          <h1>Agentic AI Gateway — Observability Console</h1>
          <p class="subtitle">Dual-plane microkernel: Compute Plane (/v1/*) + Control Plane (/mcp)</p>
        </div>
        <span id="status-badge" class="badge">probing…</span>
      </div>
      <div class="actions">
        <button id="probe-healthz" type="button">Probe /healthz</button>
        <button id="probe-models" type="button" class="secondary">Probe /v1/models</button>
        <button id="probe-mcp" type="button" class="secondary">Probe /mcp</button>
        <button id="toggle-theme" type="button" class="secondary">Toggle Dark</button>
      </div>
    </section>

    <section class="kpi-grid" aria-label="Telemetry Metrics">
      <div class="kpi">
        <div class="kpi-label">Total Requests</div>
        <div id="kpi-requests" class="kpi-value">0</div>
        <div id="kpi-dropped" class="kpi-sub">dropped: 0</div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Tokens (Prompt / Completion)</div>
        <div id="kpi-tokens" class="kpi-value">0 / 0</div>
        <div id="kpi-cached" class="kpi-sub">cached: 0</div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Estimated Cost / Savings</div>
        <div id="kpi-cost" class="kpi-value">$0.000000</div>
        <div id="kpi-savings" class="kpi-sub">saved: $0.000000</div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Secret Redactions</div>
        <div id="kpi-redactions" class="kpi-value">0</div>
        <div id="kpi-tier" class="kpi-sub">tier: —</div>
      </div>
    </section>

    <section class="card">
      <h2>Compute Tracks &amp; Circuit Breakers</h2>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Track ID</th>
              <th>Circuit</th>
              <th>Configured</th>
              <th>Consecutive Failures</th>
              <th>Requests (Total / Failed)</th>
              <th>Last Error</th>
            </tr>
          </thead>
          <tbody id="tracks-body">
            <tr><td colspan="6" class="empty">Loading tracks…</td></tr>
          </tbody>
        </table>
      </div>
    </section>

    <section class="card">
      <h2>Model Catalog &amp; 4-Tier Pricing (/v1/models)</h2>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Model ID</th>
              <th>Provider / Track</th>
              <th>Context / Max Out</th>
              <th>Input / Output ($/tok)</th>
              <th>Capabilities</th>
            </tr>
          </thead>
          <tbody id="models-body">
            <tr><td colspan="5" class="empty">Loading catalog…</td></tr>
          </tbody>
        </table>
      </div>
    </section>

    <section class="split">
      <div class="card">
        <h2>Live /healthz Payload</h2>
        <pre id="healthz-output">Waiting for /healthz probe…</pre>
      </div>
      <div class="card">
        <h2>Interactive Probe Output (/v1/models &amp; /mcp)</h2>
        <pre id="probe-output">Click "Probe /v1/models" or "Probe /mcp" to inspect response…</pre>
      </div>
    </section>
  </main>

  <script>
    const out = document.getElementById('healthz-output');
    const probeOut = document.getElementById('probe-output');
    const badge = document.getElementById('status-badge');
    const tracksBody = document.getElementById('tracks-body');
    const modelsBody = document.getElementById('models-body');

    function escapeHtml(value) {
      return String(value)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;');
    }

    function stateBadgeClass(state) {
      if (state === 'healthy') return 'badge badge-success';
      if (state === 'degraded') return 'badge badge-warning';
      if (state === 'open') return 'badge badge-error';
      return 'badge';
    }

    function renderTelemetryAndTracks(data) {
      const tel = data.telemetry || {};
      const tracks = (Array.isArray(data.tracks) && data.tracks.length > 0)
        ? data.tracks
        : (Array.isArray(tel.tracks) ? tel.tracks : []);

      document.getElementById('kpi-requests').textContent = String(tel.total_requests ?? 0);
      document.getElementById('kpi-dropped').textContent = `dropped: ${tel.dropped_telemetry_events ?? 0}`;
      document.getElementById('kpi-tokens').textContent = `${tel.prompt_tokens ?? 0} / ${tel.completion_tokens ?? 0}`;
      document.getElementById('kpi-cached').textContent = `cached: ${tel.cached_tokens ?? 0}`;
      document.getElementById('kpi-cost').textContent = `$${Number(tel.estimated_cost_usd ?? 0).toFixed(6)}`;
      document.getElementById('kpi-savings').textContent = `saved: $${Number(tel.estimated_savings_usd ?? 0).toFixed(6)}`;
      document.getElementById('kpi-redactions').textContent = String(tel.redactions_count ?? 0);
      document.getElementById('kpi-tier').textContent = `tier: ${data.active_tier ?? '—'}`;

      if (tracks.length === 0) {
        tracksBody.innerHTML = '<tr><td colspan="6" class="empty">No compute tracks registered.</td></tr>';
        return;
      }

      tracksBody.innerHTML = tracks.map((t) => `
        <tr>
          <td class="mono">${escapeHtml(t.track_id)}</td>
          <td><span class="${stateBadgeClass(t.state)}">${escapeHtml(t.state)}</span></td>
          <td>${t.configured ? 'yes' : 'no'}</td>
          <td class="mono">${escapeHtml(t.consecutive_failures ?? 0)}</td>
          <td class="mono">${escapeHtml(t.total_requests ?? 0)} / ${escapeHtml(t.failed_requests ?? 0)}</td>
          <td class="mono">${t.last_error_code == null ? '—' : escapeHtml(t.last_error_code)}</td>
        </tr>
      `).join('');
    }

    function renderModelsTable(data) {
      const rows = Array.isArray(data.data) ? data.data : [];
      if (rows.length === 0) {
        modelsBody.innerHTML = '<tr><td colspan="5" class="empty">No models returned by /v1/models.</td></tr>';
        return;
      }
      modelsBody.innerHTML = rows.slice(0, 25).map((m) => {
        const pricing = m.pricing || {};
        const caps = [];
        if (m.supports_reasoning) caps.push('reasoning');
        if (m.supports_function_calling) caps.push('tools');
        if (m.supports_prompt_caching) caps.push('cache');
        const inCost = pricing.input_cost_per_token == null ? 'null' : Number(pricing.input_cost_per_token).toExponential(2);
        const outCost = pricing.output_cost_per_token == null ? 'null' : Number(pricing.output_cost_per_token).toExponential(2);
        return `
          <tr>
            <td class="mono">${escapeHtml(m.id)}</td>
            <td class="mono">${escapeHtml(m.track_id || m.owned_by || 'gateway')}</td>
            <td class="mono">${m.context_window ?? 'null'} / ${m.max_output_tokens ?? 'null'}</td>
            <td class="mono">${escapeHtml(inCost)} / ${escapeHtml(outCost)}</td>
            <td>${caps.length ? escapeHtml(caps.join(', ')) : '—'}</td>
          </tr>
        `;
      }).join('');
    }

    async function probeHealthz() {
      try {
        const res = await fetch('/healthz');
        const data = await res.json();
        out.textContent = JSON.stringify(data, null, 2);
        badge.textContent = res.ok ? `status: ${data.status}` : `http ${res.status}`;
        badge.className = res.ok ? 'badge badge-success' : 'badge badge-error';
        renderTelemetryAndTracks(data);
      } catch (err) {
        badge.textContent = 'unreachable';
        badge.className = 'badge badge-error';
        out.textContent = String(err);
      }
    }

    async function probeModels() {
      try {
        const res = await fetch('/v1/models');
        const data = await res.json();
        probeOut.textContent = JSON.stringify(data, null, 2);
        renderModelsTable(data);
      } catch (err) {
        probeOut.textContent = `GET /v1/models error: ${String(err)}`;
      }
    }

    async function probeMcp() {
      try {
        const res = await fetch('/mcp', {
          method: 'POST',
          headers: {
            'Content-Type': 'application/json',
            'Accept': 'application/json, text/event-stream'
          },
          body: JSON.stringify({
            jsonrpc: '2.0',
            id: 1,
            method: 'initialize',
            params: {
              protocolVersion: '2025-03-26',
              capabilities: {},
              clientInfo: { name: 'gateway-console', version: '0.1.0' }
            }
          })
        });
        const text = await res.text();
        probeOut.textContent = `POST /mcp -> HTTP ${res.status}\n${text}`;
      } catch (err) {
        probeOut.textContent = `POST /mcp error: ${String(err)}`;
      }
    }

    document.getElementById('probe-healthz').addEventListener('click', probeHealthz);
    document.getElementById('probe-models').addEventListener('click', probeModels);
    document.getElementById('probe-mcp').addEventListener('click', probeMcp);
    document.getElementById('toggle-theme').addEventListener('click', () => {
      const isDark = document.documentElement.classList.toggle('dark');
      document.documentElement.classList.toggle('light', !isDark);
    });

    probeHealthz();
    probeModels();
  </script>
</body>
</html>
"#;

pub(crate) async fn console_handler() -> Response {
    let bytes: &'static [u8] = if HAS_EMBEDDED_SPA {
        EMBEDDED_INDEX_HTML
    } else {
        CONSOLE_HTML.as_bytes()
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(crate) async fn console_asset_handler(Path(rel_path): Path<String>) -> Response {
    if rel_path.contains("..") || rel_path.contains('\\') || rel_path.contains('\0') {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let clean = rel_path.trim_start_matches('/');
    let lookup_key = format!("assets/{clean}");
    let Some((bytes, mime)) = lookup_asset(&lookup_key) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(mime))
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        )
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_fallback_console_html_preserves_base_tokens_and_probes() {
        assert!(CONSOLE_HTML.contains("--color-base-900"));
        assert!(CONSOLE_HTML.contains("--cta-bg: var(--color-base-0)"));
        assert!(CONSOLE_HTML.contains("--cta-fg: var(--color-base-1000)"));
        assert!(CONSOLE_HTML.contains("/healthz"));
        assert!(CONSOLE_HTML.contains("classList.toggle('light', !isDark)"));
        assert!(CONSOLE_HTML.contains("Probe /v1/models"));
        assert!(CONSOLE_HTML.contains("Probe /mcp"));
    }
}
