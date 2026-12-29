import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import type { KanbanCardData } from '@gateway/ui';
import App from '../src/App.svelte';
import { en } from '../src/lib/i18n/en.js';
import { zhCN } from '../src/lib/i18n/zh-CN.js';
import { LOCALE_STORAGE_KEY, formatActiveTier } from '../src/lib/i18n/index.js';

const baseCards: KanbanCardData[] = [
  {
    id: 'card-ask-01',
    title: 'Clarify migration scope',
    description: 'Needs operator choice on shell target',
    column_state: 'backlog_ask',
    scene: 'ask',
    classification: 'internal_L2',
    depends_on: [],
    review_rejections: 0,
    max_review_rejections: 3,
    ask_blocker: {
      question: 'Which shell should run verification?',
      choices: [
        { id: 'pwsh', label: 'PowerShell', description: 'Windows pwsh' },
        { id: 'bash', label: 'Bash', description: 'POSIX shell' }
      ],
      allow_freeform: true
    },
    created_at_ms: 1000,
    updated_at_ms: 2000
  },
  {
    id: 'card-prog-02',
    title: 'Implement folding',
    description: 'Fold logs over 200 lines',
    column_state: 'in_progress',
    scene: 'refactor',
    classification: 'internal_L2',
    depends_on: [],
    review_rejections: 0,
    max_review_rejections: 3,
    has_active_lease: true,
    is_unblocked: true,
    lease_worktree_id: 'wt-m2-t3',
    lease_expires_at_ms: Date.now() + 600_000,
    archived_blob_ids: ['blob_99887766'],
    created_at_ms: 1000,
    updated_at_ms: 2000
  },
  {
    id: 'card-ready-blocked',
    title: 'Wire fallback router',
    description: 'Depends on card-prog-02',
    column_state: 'ready',
    scene: 'refactor',
    classification: 'internal_L2',
    depends_on: ['card-prog-02'],
    review_rejections: 0,
    max_review_rejections: 3,
    has_active_lease: false,
    is_unblocked: false,
    created_at_ms: 1000,
    updated_at_ms: 2000
  },
  {
    id: 'card-gate-03',
    title: 'Approve UI shell',
    description: 'Ready for Human Gate sign-off',
    column_state: 'human_gate',
    scene: 'review',
    classification: 'public_L1',
    depends_on: [],
    review_rejections: 0,
    max_review_rejections: 3,
    origin_model_family: 'deepseek',
    created_at_ms: 1000,
    updated_at_ms: 2000
  }
];

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' }
  });
}

describe('@gateway/console SPA', () => {
  let cardsState: KanbanCardData[] = [];
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    cardsState = structuredClone(baseCards);
    localStorage.clear();
    document.documentElement.className = 'light';
    document.documentElement.lang = 'en';
    document.title = '';
    vi.spyOn(window.navigator, 'language', 'get').mockReturnValue('en-US');
    vi.spyOn(window.navigator, 'languages', 'get').mockReturnValue(['en-US']);

    fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input.toString();
      const method = init?.method ?? 'GET';

      if (url === '/healthz') {
        return jsonResponse({
          status: 'ok',
          bind: '127.0.0.1:8787',
          active_tier: 'flash_guided',
          tracks: [
            {
              track_id: 'nvidia_nim',
              state: 'healthy',
              configured: true,
              consecutive_failures: 0,
              total_requests: 14,
              failed_requests: 0,
              last_error_code: 429
            }
          ],
          telemetry: {
            total_requests: 14,
            dropped_telemetry_events: 0,
            prompt_tokens: 4200,
            completion_tokens: 850,
            cached_tokens: 3100,
            estimated_cost_usd: 0.00125,
            estimated_savings_usd: 0.0045,
            redactions_count: 2
          }
        });
      }

      if (url === '/v1/models') {
        return jsonResponse({
          object: 'list',
          data: [
            {
              id: 'flash-default',
              track_id: 'nvidia_nim',
              context_window: 131072,
              max_output_tokens: 8192,
              supports_reasoning: true,
              supports_function_calling: true,
              supports_prompt_caching: true,
              pricing: {
                input_cost_per_token: 0.0000002,
                output_cost_per_token: 0.0000006
              }
            }
          ]
        });
      }

      if (url === '/api/kanban/cards' && method === 'GET') {
        return jsonResponse({ cards: cardsState });
      }

      if (url === '/api/kanban/cards' && method === 'POST') {
        const body = JSON.parse(String(init?.body ?? '{}'));
        const created: KanbanCardData = {
          id: 'card-new-04',
          title: body.title,
          description: body.description ?? '',
          column_state: 'ready',
          scene: body.scene ?? 'refactor',
          classification: body.classification ?? 'internal_L2',
          depends_on: body.depends_on ?? [],
          review_rejections: 0,
          max_review_rejections: 3,
          created_at_ms: 3000,
          updated_at_ms: 3000
        };
        cardsState = [...cardsState, created];
        return jsonResponse(created, 201);
      }

      if (url === '/api/kanban/cards/card-ask-01/resolve-block' && method === 'POST') {
        cardsState = cardsState.map((c) =>
          c.id === 'card-ask-01'
            ? { ...c, column_state: 'ready', ask_blocker: null }
            : c
        );
        return jsonResponse(cardsState[0]);
      }

      if (url === '/api/kanban/cards/card-gate-03/transition' && method === 'POST') {
        const body = JSON.parse(String(init?.body ?? '{}'));
        cardsState = cardsState.map((c) =>
          c.id === 'card-gate-03'
            ? { ...c, column_state: body.target_column, has_active_lease: false }
            : c
        );
        return jsonResponse(cardsState.find((c) => c.id === 'card-gate-03'));
      }

      if (url.startsWith('/api/blobs/blob_99887766')) {
        return jsonResponse({
          blob_id: 'blob_99887766',
          total_lines: 250,
          total_bytes: 18432,
          start_line: 1,
          end_line: 200,
          lines: ['[1] cargo test started', '[2] error: assertion failed']
        });
      }

      if (url === '/mcp' && method === 'POST') {
        return jsonResponse({ jsonrpc: '2.0', id: 1, result: { tools: ['board_claim'] } });
      }

      return new Response('Not Found', { status: 404 });
    });

    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('loads Kanban board, telemetry KPIs, Card Lease badge, and Done column toggle', async () => {
    const { container } = render(App);

    await waitFor(() => {
      expect(screen.getByText('Clarify migration scope')).toBeInTheDocument();
    });

    expect(screen.getByText('status: ok')).toBeInTheDocument();
    expect(screen.getByText('4200 / 850')).toBeInTheDocument();
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('Lease: wt-m2-t3');
    expect(screen.getByText('blocked by deps')).toBeInTheDocument();
    expect(container.querySelectorAll('[data-kanban-column]')).toHaveLength(5);

    const showDoneSwitch = screen.getByRole('switch', { name: 'Show Done Column' });
    await fireEvent.click(showDoneSwitch);
    expect(container.querySelectorAll('[data-kanban-column]')).toHaveLength(6);
  });

  it('creates a new Kanban card via modal', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('Clarify migration scope')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: '+ New Card' }));
    const titleInput = screen.getByPlaceholderText('Implement cross-platform tool lowering');
    await fireEvent.input(titleInput, { target: { value: 'Add Playwright E2E' } });
    await fireEvent.click(screen.getByRole('button', { name: 'Create Card' }));

    await waitFor(() => {
      expect(screen.getByText('Add Playwright E2E')).toBeInTheDocument();
    });
  });

  it('resolves Ask blocker modal and approves Human Gate -> Done', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('Clarify migration scope')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Resolve Ask' }));
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    await fireEvent.input(
      screen.getByPlaceholderText('Optional operator guidance or override notes'),
      { target: { value: 'Run pwsh on Windows' } }
    );
    await fireEvent.click(screen.getByRole('button', { name: 'Submit Resolution' }));

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        '/api/kanban/cards/card-ask-01/resolve-block',
        expect.objectContaining({ method: 'POST' })
      );
    });

    await fireEvent.click(screen.getByRole('button', { name: /Approve -> Done/ }));
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        '/api/kanban/cards/card-gate-03/transition',
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ target_column: 'done', reason: 'Approved at Human Gate' })
        })
      );
    });
  });

  it('switches themes and opens ArchivedLogViewer drawer', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('Implement folding')).toBeInTheDocument());

    const themeSelect = screen.getByLabelText('Theme');
    await fireEvent.change(themeSelect, { target: { value: 'oled-dark' } });
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.classList.contains('oled-dark')).toBe(true);

    await fireEvent.change(themeSelect, { target: { value: 'high-contrast' } });
    expect(document.documentElement.classList.contains('high-contrast')).toBe(true);
    expect(localStorage.getItem('gw-console-theme')).toBe('high-contrast');
    expect(localStorage.getItem('gw-console-high-contrast')).toBe('true');

    await fireEvent.change(themeSelect, { target: { value: 'light' } });
    expect(document.documentElement.classList.contains('high-contrast')).toBe(false);
    expect(document.documentElement.classList.contains('light')).toBe(true);
    expect(localStorage.getItem('gw-console-theme')).toBe('light');
    expect(localStorage.getItem('gw-console-high-contrast')).toBe('false');

    await fireEvent.change(themeSelect, { target: { value: 'high-contrast' } });
    expect(document.documentElement.classList.contains('high-contrast')).toBe(true);
    const hcSwitch = screen.getByRole('switch', { name: 'High Contrast Mode' });
    await fireEvent.click(hcSwitch);
    expect(document.documentElement.classList.contains('high-contrast')).toBe(false);
    expect(localStorage.getItem('gw-console-theme')).toBe('light');
    expect(localStorage.getItem('gw-console-high-contrast')).toBe('false');

    await fireEvent.click(screen.getByRole('button', { name: /Log blob_9988776/ }));
    await waitFor(() => {
      expect(screen.getByText('[2] error: assertion failed')).toBeInTheDocument();
    });
  });

  it('switches to Compute Tracks and Models & MCP Probe tabs', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: /Compute Tracks/ }));
    expect(screen.getByText('nvidia_nim')).toBeInTheDocument();
    expect(screen.getByText('healthy')).toBeInTheDocument();

    await fireEvent.click(screen.getByRole('button', { name: /Models & MCP/ }));
    expect(screen.getByText('flash-default')).toBeInTheDocument();

    await fireEvent.click(screen.getByRole('button', { name: 'Probe tools/list' }));
    await waitFor(() => {
      expect(screen.getByText(/board_claim/)).toBeInTheDocument();
    });
  });

  it('retains accessible names and aria-current on collapsed sidebar navigation buttons', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Collapse sidebar' }));
    expect(screen.getByRole('button', { name: 'Expand sidebar' })).toBeInTheDocument();

    const kanbanBtn = screen.getByRole('button', { name: 'Thin Kanban' });
    const tracksBtn = screen.getByRole('button', { name: 'Compute Tracks' });
    const modelsBtn = screen.getByRole('button', { name: 'Models & MCP' });

    expect(kanbanBtn).toHaveAttribute('aria-current', 'page');
    expect(kanbanBtn).toHaveAttribute('title', 'Thin Kanban');
    expect(tracksBtn).not.toHaveAttribute('aria-current');
    expect(tracksBtn).toHaveAttribute('title', 'Compute Tracks');
    expect(modelsBtn).toHaveAttribute('title', 'Models & MCP');

    await fireEvent.click(tracksBtn);
    expect(tracksBtn).toHaveAttribute('aria-current', 'page');
    expect(kanbanBtn).not.toHaveAttribute('aria-current');
    expect(screen.getByText('nvidia_nim')).toBeInTheDocument();
  });

  it('switches App shell, nav, status, toasts, and TelemetryGrid live between en and zh-CN via topbar locale switcher', async () => {
    render(App);

    await waitFor(() => {
      expect(screen.getByText('status: ok')).toBeInTheDocument();
    });

    expect(document.documentElement.lang).toBe('en');
    expect(document.title).toBe(en.meta.pageTitle);
    expect(screen.getByRole('region', { name: en.telemetry.sectionAriaLabel })).toBeInTheDocument();
    expect(screen.getByText(en.telemetry.totalRequests)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: en.nav.kanban })).toBeInTheDocument();

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;
    expect(localeSelect).toHaveAttribute('id', 'locale-select');
    expect(localeSelect.value).toBe('en');

    // Live switch to zh-CN without reload
    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });

    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('zh-CN');
    expect(screen.getByRole('combobox', { name: zhCN.shell.languageAriaLabel })).toBe(localeSelect);

    // App.svelte shell, nav, status & active_tier badge update live
    expect(screen.getByText(zhCN.shell.consoleTitle)).toBeInTheDocument();
    expect(
      screen.getByText(
        (content) =>
          content === `${zhCN.shell.statusPrefix}: ok` ||
          content === `${zhCN.shell.statusPrefix}：ok`
      )
    ).toBeInTheDocument();
    expect(screen.getByText(formatActiveTier('zh-CN', 'flash_guided'))).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.nav.kanban })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.nav.tracks })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.nav.models })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.shell.archivedLogs })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.shell.refresh })).toBeInTheDocument();

    // TelemetryGrid updates live
    expect(screen.getByRole('region', { name: zhCN.telemetry.sectionAriaLabel })).toBeInTheDocument();
    expect(screen.getByText(zhCN.telemetry.totalRequests)).toBeInTheDocument();
    expect(screen.getByText(zhCN.telemetry.tokensHeading)).toBeInTheDocument();
    expect(screen.getByText(zhCN.telemetry.costHeading)).toBeInTheDocument();
    expect(screen.getByText(zhCN.telemetry.secretRedactions)).toBeInTheDocument();
    expect(screen.queryByText('Total Requests')).not.toBeInTheDocument();

    // Toasts produced by App.svelte handlers use the active zh-CN catalog
    const approveBtn =
      screen.queryByRole('button', { name: en.kanban.card.approveDone }) ??
      screen.getByRole('button', { name: zhCN.kanban.card.approveDone });
    await fireEvent.click(approveBtn);
    await waitFor(() => {
      expect(screen.getByText(zhCN.toasts.approvedDone)).toBeInTheDocument();
    });

    // Live switch back to en without reload
    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    expect(document.documentElement.lang).toBe('en');
    expect(document.title).toBe(en.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('en');
    expect(screen.getByText('status: ok')).toBeInTheDocument();
    expect(screen.getByText(en.telemetry.totalRequests)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: en.nav.kanban })).toBeInTheDocument();
  });

  it('respects persisted localStorage gw-console-locale on initial load', async () => {
    localStorage.setItem(LOCALE_STORAGE_KEY, 'zh-CN');

    render(App);

    await waitFor(() => {
      expect(
        screen.getByText(
          (content) =>
            content === `${zhCN.shell.statusPrefix}: ok` ||
            content === `${zhCN.shell.statusPrefix}：ok`
        )
      ).toBeInTheDocument();
    });

    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    const localeSelect = screen.getByRole('combobox', {
      name: zhCN.shell.languageAriaLabel
    }) as HTMLSelectElement;
    expect(localeSelect.value).toBe('zh-CN');
    expect(screen.getByText(zhCN.telemetry.totalRequests)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.nav.kanban })).toBeInTheDocument();
  });

  it('falls back to navigator.language when localStorage has no persisted locale', async () => {
    vi.spyOn(window.navigator, 'language', 'get').mockReturnValue('zh-CN');
    vi.spyOn(window.navigator, 'languages', 'get').mockReturnValue(['zh-CN']);

    render(App);

    await waitFor(() => {
      expect(
        screen.getByText(
          (content) =>
            content === `${zhCN.shell.statusPrefix}: ok` ||
            content === `${zhCN.shell.statusPrefix}：ok`
        )
      ).toBeInTheDocument();
    });

    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    const localeSelect = screen.getByRole('combobox', {
      name: zhCN.shell.languageAriaLabel
    }) as HTMLSelectElement;
    expect(localeSelect.value).toBe('zh-CN');
    expect(screen.getByText(zhCN.shell.consoleTitle)).toBeInTheDocument();
    expect(screen.getByText(zhCN.telemetry.totalRequests)).toBeInTheDocument();
  });
});
