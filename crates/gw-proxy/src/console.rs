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
  <title>Agentic AI Gateway — Observability Console</title>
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
          <h1 data-i18n="title">Agentic AI Gateway — Observability Console</h1>
          <p class="subtitle" data-i18n="subtitle">Dual-plane microkernel: Compute Plane (/v1/*) + Control Plane (/mcp)</p>
        </div>
        <span id="status-badge" class="badge">probing…</span>
      </div>
      <div class="actions">
        <button id="probe-healthz" type="button" data-i18n="probeHealthz">Probe /healthz</button>
        <button id="probe-models" type="button" class="secondary" data-i18n="probeModels">Probe /v1/models</button>
        <button id="probe-mcp" type="button" class="secondary" data-i18n="probeMcp">Probe /mcp</button>
        <button id="toggle-theme" type="button" class="secondary" data-i18n="toggleTheme">Toggle Dark</button>
        <button id="toggle-lang" type="button" class="secondary" aria-label="Language">中文 / EN</button>
      </div>
    </section>

    <section class="kpi-grid" aria-label="Telemetry Metrics" data-i18n-aria="telemetryAria">
      <div class="kpi">
        <div class="kpi-label" data-i18n="kpiRequestsLabel">Total Requests</div>
        <div id="kpi-requests" class="kpi-value">0</div>
        <div id="kpi-dropped" class="kpi-sub">dropped: 0</div>
      </div>
      <div class="kpi">
        <div class="kpi-label" data-i18n="kpiTokensLabel">Tokens (Prompt / Completion)</div>
        <div id="kpi-tokens" class="kpi-value">0 / 0</div>
        <div id="kpi-cached" class="kpi-sub">cached: 0</div>
      </div>
      <div class="kpi">
        <div class="kpi-label" data-i18n="kpiCostLabel">Estimated Cost / Savings</div>
        <div id="kpi-cost" class="kpi-value">$0.000000</div>
        <div id="kpi-savings" class="kpi-sub">saved: $0.000000</div>
      </div>
      <div class="kpi">
        <div class="kpi-label" data-i18n="kpiRedactionsLabel">Secret Redactions</div>
        <div id="kpi-redactions" class="kpi-value">0</div>
        <div id="kpi-tier" class="kpi-sub">tier: —</div>
      </div>
    </section>

    <section class="card">
      <h2 data-i18n="tracksHeading">Compute Tracks &amp; Circuit Breakers</h2>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th data-i18n="colTrackId">Track ID</th>
              <th data-i18n="colCircuit">Circuit</th>
              <th data-i18n="colConfigured">Configured</th>
              <th data-i18n="colConsecutiveFailures">Consecutive Failures</th>
              <th data-i18n="colRequests">Requests (Total / Failed)</th>
              <th data-i18n="colLastError">Last Error</th>
            </tr>
          </thead>
          <tbody id="tracks-body">
            <tr><td colspan="6" class="empty" data-i18n="loadingTracks">Loading tracks…</td></tr>
          </tbody>
        </table>
      </div>
    </section>

    <section class="card">
      <h2 data-i18n="modelsHeading">Model Catalog &amp; 4-Tier Pricing (/v1/models)</h2>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th data-i18n="colModelId">Model ID</th>
              <th data-i18n="colProviderTrack">Provider / Track</th>
              <th data-i18n="colContextMaxOut">Context / Max Out</th>
              <th data-i18n="colPricing">Input / Output ($/tok)</th>
              <th data-i18n="colCapabilities">Capabilities</th>
            </tr>
          </thead>
          <tbody id="models-body">
            <tr><td colspan="5" class="empty" data-i18n="loadingCatalog">Loading catalog…</td></tr>
          </tbody>
        </table>
      </div>
    </section>

    <section class="split">
      <div class="card">
        <h2 data-i18n="healthzHeading">Live /healthz Payload</h2>
        <pre id="healthz-output">Waiting for /healthz probe…</pre>
      </div>
      <div class="card">
        <h2 data-i18n="probeOutputHeading">Interactive Probe Output (/v1/models &amp; /mcp)</h2>
        <pre id="probe-output">Click "Probe /v1/models" or "Probe /mcp" to inspect response…</pre>
      </div>
    </section>
  </main>

  <script>
    const LOCALE_STORAGE_KEY = 'gw-console-locale';
    const I18N = {
      en: {
        pageTitle: 'Agentic AI Gateway — Observability Console',
        title: 'Agentic AI Gateway — Observability Console',
        subtitle: 'Dual-plane microkernel: Compute Plane (/v1/*) + Control Plane (/mcp)',
        probing: 'probing…',
        statusPrefix: 'status',
        unreachable: 'unreachable',
        probeHealthz: 'Probe /healthz',
        probeModels: 'Probe /v1/models',
        probeMcp: 'Probe /mcp',
        toggleTheme: 'Toggle Dark',
        langAria: 'Language',
        telemetryAria: 'Telemetry Metrics',
        kpiRequestsLabel: 'Total Requests',
        kpiTokensLabel: 'Tokens (Prompt / Completion)',
        kpiCostLabel: 'Estimated Cost / Savings',
        kpiRedactionsLabel: 'Secret Redactions',
        droppedPrefix: 'dropped: ',
        cachedPrefix: 'cached: ',
        savedPrefix: 'saved: $',
        tierPrefix: 'tier: ',
        tracksHeading: 'Compute Tracks & Circuit Breakers',
        colTrackId: 'Track ID',
        colCircuit: 'Circuit',
        colConfigured: 'Configured',
        colConsecutiveFailures: 'Consecutive Failures',
        colRequests: 'Requests (Total / Failed)',
        colLastError: 'Last Error',
        loadingTracks: 'Loading tracks…',
        noTracks: 'No compute tracks registered.',
        yes: 'yes',
        no: 'no',
        modelsHeading: 'Model Catalog & 4-Tier Pricing (/v1/models)',
        colModelId: 'Model ID',
        colProviderTrack: 'Provider / Track',
        colContextMaxOut: 'Context / Max Out',
        colPricing: 'Input / Output ($/tok)',
        colCapabilities: 'Capabilities',
        loadingCatalog: 'Loading catalog…',
        noModels: 'No models returned by /v1/models.',
        capReasoning: 'reasoning',
        capTools: 'tools',
        capCache: 'cache',
        healthzHeading: 'Live /healthz Payload',
        probeOutputHeading: 'Interactive Probe Output (/v1/models & /mcp)',
        waitingHealthz: 'Waiting for /healthz probe…',
        initialProbe: 'Click "Probe /v1/models" or "Probe /mcp" to inspect response…',
        modelsErrorPrefix: 'GET /v1/models error: ',
        mcpResponsePrefix: 'POST /mcp -> HTTP ',
        mcpErrorPrefix: 'POST /mcp error: ',
        trackStates: {
          healthy: 'healthy',
          degraded: 'degraded',
          open: 'open',
          unconfigured: 'unconfigured'
        },
        tiers: {
          flagship_minimal: 'flagship_minimal',
          flash_guided: 'flash_guided'
        }
      },
      'zh-CN': {
        pageTitle: 'Agentic AI Gateway — 观测控制台',
        title: 'Agentic AI Gateway — 观测控制台',
        subtitle: '双平面微内核：算力平面 (/v1/*) + 控制平面 (/mcp)',
        probing: '探测中…',
        statusPrefix: '状态',
        unreachable: '不可达',
        probeHealthz: '探测 /healthz',
        probeModels: '探测 /v1/models',
        probeMcp: '探测 /mcp',
        toggleTheme: '切换深浅色',
        langAria: '语言',
        telemetryAria: '遥测指标',
        kpiRequestsLabel: '总请求数',
        kpiTokensLabel: 'Tokens（输入 / 输出）',
        kpiCostLabel: '预估成本 / 节省',
        kpiRedactionsLabel: '密钥脱敏次数',
        droppedPrefix: '丢弃: ',
        cachedPrefix: '缓存命中: ',
        savedPrefix: '已节省: $',
        tierPrefix: '算力档位: ',
        tracksHeading: 'Compute Track 算力轨道与熔断器',
        colTrackId: '轨道 ID',
        colCircuit: '熔断状态',
        colConfigured: '已配置',
        colConsecutiveFailures: '连续失败',
        colRequests: '请求数（总计 / 失败）',
        colLastError: '最近错误码',
        loadingTracks: '正在加载算力轨道…',
        noTracks: '暂无已注册的 Compute Track。',
        yes: '是',
        no: '否',
        modelsHeading: '模型目录与四层计价 (/v1/models)',
        colModelId: '模型 ID',
        colProviderTrack: '提供方 / 轨道',
        colContextMaxOut: '上下文 / 最大输出',
        colPricing: '输入 / 输出 ($/tok)',
        colCapabilities: '能力特性',
        loadingCatalog: '正在加载模型目录…',
        noModels: '/v1/models 未返回任何模型。',
        capReasoning: '推理',
        capTools: '工具调用',
        capCache: '提示词缓存',
        healthzHeading: '实时 /healthz 载荷',
        probeOutputHeading: '交互式探测输出 (/v1/models & /mcp)',
        waitingHealthz: '等待 /healthz 探测…',
        initialProbe: '点击“探测 /v1/models”或“探测 /mcp”以检视响应…',
        modelsErrorPrefix: 'GET /v1/models 请求失败: ',
        mcpResponsePrefix: 'POST /mcp -> HTTP ',
        mcpErrorPrefix: 'POST /mcp 请求失败: ',
        trackStates: {
          healthy: '健康',
          degraded: '降级',
          open: '熔断',
          unconfigured: '未配置'
        },
        tiers: {
          flagship_minimal: '旗舰精简 (flagship_minimal)',
          flash_guided: '轻量引导 (flash_guided)'
        }
      }
    };

    function normalizeLocale(raw) {
      if (!raw) return null;
      const trimmed = String(raw).trim();
      if (!trimmed) return null;
      if (/^zh(?:[-_]|$)/i.test(trimmed)) return 'zh-CN';
      if (/^en(?:[-_]|$)/i.test(trimmed)) return 'en';
      return null;
    }

    function detectInitialLocale() {
      try {
        const saved = normalizeLocale(localStorage.getItem(LOCALE_STORAGE_KEY));
        if (saved) return saved;
      } catch (_err) {
        // ignore storage errors in restricted contexts
      }
      if (typeof navigator !== 'undefined') {
        const nav = normalizeLocale(navigator.language || (navigator.languages && navigator.languages[0]));
        if (nav === 'zh-CN') return 'zh-CN';
      }
      return 'en';
    }

    let currentLocale = detectInitialLocale();
    let lastHealthzData = null;
    let lastHealthzStatus = null;
    let lastModelsData = null;
    let lastModelsError = null;
    let lastProbeState = { kind: 'idle' };

    const out = document.getElementById('healthz-output');
    const probeOut = document.getElementById('probe-output');
    const badge = document.getElementById('status-badge');
    const tracksBody = document.getElementById('tracks-body');
    const modelsBody = document.getElementById('models-body');
    const langButton = document.getElementById('toggle-lang');

    function t() {
      return I18N[currentLocale] || I18N.en;
    }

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

    function renderStatusBadge() {
      const dict = t();
      if (!lastHealthzStatus) {
        badge.textContent = dict.probing;
        badge.className = 'badge';
        return;
      }
      if (lastHealthzStatus.error) {
        badge.textContent = dict.unreachable;
        badge.className = 'badge badge-error';
        return;
      }
      badge.textContent = lastHealthzStatus.ok
        ? `${dict.statusPrefix}: ${lastHealthzStatus.statusText}`
        : `http ${lastHealthzStatus.statusCode}`;
      badge.className = lastHealthzStatus.ok ? 'badge badge-success' : 'badge badge-error';
    }

    function renderTelemetryAndTracks(data) {
      const dict = t();
      const tel = data.telemetry || {};
      const tracks = (Array.isArray(data.tracks) && data.tracks.length > 0)
        ? data.tracks
        : (Array.isArray(tel.tracks) ? tel.tracks : []);
      const tierRaw = data.active_tier;
      const tierDisplay = tierRaw ? (dict.tiers[tierRaw] || tierRaw) : '—';

      document.getElementById('kpi-requests').textContent = String(tel.total_requests ?? 0);
      document.getElementById('kpi-dropped').textContent = `${dict.droppedPrefix}${tel.dropped_telemetry_events ?? 0}`;
      document.getElementById('kpi-tokens').textContent = `${tel.prompt_tokens ?? 0} / ${tel.completion_tokens ?? 0}`;
      document.getElementById('kpi-cached').textContent = `${dict.cachedPrefix}${tel.cached_tokens ?? 0}`;
      document.getElementById('kpi-cost').textContent = `$${Number(tel.estimated_cost_usd ?? 0).toFixed(6)}`;
      document.getElementById('kpi-savings').textContent = `${dict.savedPrefix}${Number(tel.estimated_savings_usd ?? 0).toFixed(6)}`;
      document.getElementById('kpi-redactions').textContent = String(tel.redactions_count ?? 0);
      document.getElementById('kpi-tier').textContent = `${dict.tierPrefix}${tierDisplay}`;

      if (tracks.length === 0) {
        tracksBody.innerHTML = `<tr><td colspan="6" class="empty">${escapeHtml(dict.noTracks)}</td></tr>`;
        return;
      }

      tracksBody.innerHTML = tracks.map((track) => {
        const stateLabel = dict.trackStates[track.state] || track.state;
        return `
        <tr>
          <td class="mono">${escapeHtml(track.track_id)}</td>
          <td><span class="${stateBadgeClass(track.state)}">${escapeHtml(stateLabel)}</span></td>
          <td>${escapeHtml(track.configured ? dict.yes : dict.no)}</td>
          <td class="mono">${escapeHtml(track.consecutive_failures ?? 0)}</td>
          <td class="mono">${escapeHtml(track.total_requests ?? 0)} / ${escapeHtml(track.failed_requests ?? 0)}</td>
          <td class="mono">${track.last_error_code == null ? '—' : escapeHtml(track.last_error_code)}</td>
        </tr>
      `;
      }).join('');
    }

    function renderModelsTable(data) {
      const dict = t();
      if (!data) {
        if (lastModelsError) {
          modelsBody.innerHTML = `<tr><td colspan="5" class="empty">${escapeHtml(dict.modelsErrorPrefix + lastModelsError)}</td></tr>`;
        }
        return;
      }
      const rows = Array.isArray(data.data) ? data.data : [];
      if (rows.length === 0) {
        modelsBody.innerHTML = `<tr><td colspan="5" class="empty">${escapeHtml(dict.noModels)}</td></tr>`;
        return;
      }
      modelsBody.innerHTML = rows.slice(0, 25).map((m) => {
        const pricing = m.pricing || {};
        const caps = [];
        if (m.supports_reasoning) caps.push(dict.capReasoning);
        if (m.supports_function_calling) caps.push(dict.capTools);
        if (m.supports_prompt_caching) caps.push(dict.capCache);
        const inCost = pricing.input_cost_per_token == null ? 'null' : Number(pricing.input_cost_per_token).toExponential(2);
        const outCost = pricing.output_cost_per_token == null ? 'null' : Number(pricing.output_cost_per_token).toExponential(2);
        return `
          <tr>
            <td class="mono">${escapeHtml(m.id)}</td>
            <td class="mono">${escapeHtml(m.track_id || m.owned_by || 'gateway')}</td>
            <td class="mono">${escapeHtml(m.context_window ?? 'null')} / ${escapeHtml(m.max_output_tokens ?? 'null')}</td>
            <td class="mono">${escapeHtml(inCost)} / ${escapeHtml(outCost)}</td>
            <td>${caps.length ? escapeHtml(caps.join(', ')) : '—'}</td>
          </tr>
        `;
      }).join('');
    }

    function renderProbeOutput() {
      const dict = t();
      if (lastProbeState.kind === 'idle') {
        probeOut.textContent = dict.initialProbe;
      } else if (lastProbeState.kind === 'modelsOk') {
        probeOut.textContent = lastProbeState.text;
      } else if (lastProbeState.kind === 'modelsError') {
        probeOut.textContent = `${dict.modelsErrorPrefix}${lastProbeState.error}`;
      } else if (lastProbeState.kind === 'mcpOk') {
        probeOut.textContent = `${dict.mcpResponsePrefix}${lastProbeState.status}\n${lastProbeState.text}`;
      } else if (lastProbeState.kind === 'mcpError') {
        probeOut.textContent = `${dict.mcpErrorPrefix}${lastProbeState.error}`;
      }
    }

    function applyLocale(locale, persist) {
      currentLocale = locale === 'zh-CN' ? 'zh-CN' : 'en';
      const dict = t();
      document.documentElement.lang = currentLocale;
      document.title = dict.pageTitle;
      if (persist) {
        try {
          localStorage.setItem(LOCALE_STORAGE_KEY, currentLocale);
        } catch (_err) {
          // ignore storage errors in restricted contexts
        }
      }

      document.querySelectorAll('[data-i18n]').forEach((el) => {
        const key = el.getAttribute('data-i18n');
        if (key && Object.prototype.hasOwnProperty.call(dict, key)) {
          el.textContent = dict[key];
        }
      });
      document.querySelectorAll('[data-i18n-aria]').forEach((el) => {
        const key = el.getAttribute('data-i18n-aria');
        if (key && Object.prototype.hasOwnProperty.call(dict, key)) {
          el.setAttribute('aria-label', dict[key]);
        }
      });
      if (langButton) {
        langButton.setAttribute('aria-label', dict.langAria);
      }

      renderStatusBadge();
      if (lastHealthzData) {
        renderTelemetryAndTracks(lastHealthzData);
      } else {
        document.getElementById('kpi-dropped').textContent = `${dict.droppedPrefix}0`;
        document.getElementById('kpi-cached').textContent = `${dict.cachedPrefix}0`;
        document.getElementById('kpi-savings').textContent = `${dict.savedPrefix}0.000000`;
        document.getElementById('kpi-tier').textContent = `${dict.tierPrefix}—`;
        if (!lastHealthzStatus) {
          out.textContent = dict.waitingHealthz;
        }
      }

      if (lastModelsData || lastModelsError) {
        renderModelsTable(lastModelsData);
      }

      renderProbeOutput();
    }

    async function probeHealthz() {
      try {
        const res = await fetch('/healthz');
        const data = await res.json();
        lastHealthzData = data;
        lastHealthzStatus = {
          ok: res.ok,
          statusCode: res.status,
          statusText: data.status
        };
        out.textContent = JSON.stringify(data, null, 2);
        renderStatusBadge();
        renderTelemetryAndTracks(data);
      } catch (err) {
        lastHealthzStatus = { error: true };
        renderStatusBadge();
        out.textContent = String(err);
      }
    }

    async function probeModels() {
      try {
        const res = await fetch('/v1/models');
        const data = await res.json();
        const text = JSON.stringify(data, null, 2);
        lastModelsData = data;
        lastModelsError = null;
        lastProbeState = { kind: 'modelsOk', text };
        renderProbeOutput();
        renderModelsTable(data);
      } catch (err) {
        const errorText = String(err);
        lastModelsData = null;
        lastModelsError = errorText;
        lastProbeState = { kind: 'modelsError', error: errorText };
        renderProbeOutput();
        renderModelsTable();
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
        lastProbeState = { kind: 'mcpOk', status: res.status, text };
        renderProbeOutput();
      } catch (err) {
        lastProbeState = { kind: 'mcpError', error: String(err) };
        renderProbeOutput();
      }
    }

    document.getElementById('probe-healthz').addEventListener('click', probeHealthz);
    document.getElementById('probe-models').addEventListener('click', probeModels);
    document.getElementById('probe-mcp').addEventListener('click', probeMcp);
    document.getElementById('toggle-theme').addEventListener('click', () => {
      const isDark = document.documentElement.classList.toggle('dark');
      document.documentElement.classList.toggle('light', !isDark);
    });
    if (langButton) {
      langButton.addEventListener('click', () => {
        applyLocale(currentLocale === 'zh-CN' ? 'en' : 'zh-CN', true);
      });
    }

    applyLocale(currentLocale, false);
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

    #[test]
    fn ci_fallback_console_html_supports_bilingual_toggle_and_payload_rerender() {
        assert!(CONSOLE_HTML.contains("Agentic AI Gateway — Observability Console"));
        assert!(CONSOLE_HTML.contains("id=\"probe-healthz\""));
        assert!(CONSOLE_HTML.contains("id=\"probe-models\""));
        assert!(CONSOLE_HTML.contains("id=\"probe-mcp\""));
        assert!(CONSOLE_HTML.contains("id=\"toggle-lang\""));
        assert!(CONSOLE_HTML.contains("中文 / EN"));
        assert!(CONSOLE_HTML.contains("gw-console-locale"));
        assert!(CONSOLE_HTML.contains("navigator.language"));
        assert!(CONSOLE_HTML.contains("data-i18n="));
        assert!(CONSOLE_HTML.contains("lastHealthzData"));
        assert!(CONSOLE_HTML.contains("lastHealthzStatus"));
        assert!(CONSOLE_HTML.contains("lastModelsData"));
        assert!(CONSOLE_HTML.contains("escapeHtml(m.context_window"));
        assert!(CONSOLE_HTML.contains("escapeHtml(m.max_output_tokens"));
        assert!(CONSOLE_HTML.contains("zh-CN"));
    }
}
