import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import type { KanbanCardData, KanbanColumnId } from '@gateway/ui';
import App from '../src/App.svelte';
import { en } from '../src/lib/i18n/en.js';
import { zhCN } from '../src/lib/i18n/zh-CN.js';
import {
  LOCALE_STORAGE_KEY,
  formatActiveTier,
  formatMessage
} from '../src/lib/i18n/index.js';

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

  it('switches KanbanTab, KanbanBoard, and KanbanCard live between en and zh-CN without reload', async () => {
    cardsState = [
      ...structuredClone(baseCards),
      {
        id: 'card-backlog-plain',
        title: 'Triage tool schema',
        description: 'Plain backlog item without ask blocker',
        column_state: 'backlog_ask',
        scene: 'tutor',
        classification: 'public_L1',
        depends_on: [],
        review_rejections: 0,
        max_review_rejections: 3,
        created_at_ms: 1000,
        updated_at_ms: 2000
      },
      {
        id: 'card-review-04',
        title: 'Cross-review migration',
        description: 'Heterogeneous review card',
        column_state: 'ai_review',
        scene: 'migration',
        classification: 'secret_L3',
        depends_on: [],
        review_rejections: 1,
        max_review_rejections: 3,
        created_at_ms: 1000,
        updated_at_ms: 2000
      }
    ];

    const { container } = render(App);
    await waitFor(() => expect(screen.getByText('Clarify migration scope')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('switch', { name: en.kanban.showDoneAriaLabel }));

    const columns: KanbanColumnId[] = [
      'backlog_ask',
      'ready',
      'in_progress',
      'ai_review',
      'human_gate',
      'done'
    ];

    const assertKanbanLocale = (catalog: typeof en | typeof zhCN) => {
      expect(
        screen.getByRole('region', { name: catalog.kanban.sectionAriaLabel })
      ).toBeInTheDocument();
      expect(screen.getByText(catalog.kanban.workspaceTitle)).toBeInTheDocument();
      expect(screen.getByText(catalog.kanban.workspaceSubtitle)).toBeInTheDocument();
      expect(screen.getByText(catalog.kanban.showDone)).toBeInTheDocument();
      expect(
        screen.getByRole('switch', { name: catalog.kanban.showDoneAriaLabel })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: catalog.kanban.newCardButton })
      ).toBeInTheDocument();
      expect(
        screen.getByText(formatMessage(catalog.kanban.summaryTemplate, { cols: 6, total: 6 }))
      ).toBeInTheDocument();

      for (const colId of columns) {
        const colSection = container.querySelector(`[data-kanban-column="${colId}"]`) as HTMLElement;
        expect(colSection).not.toBeNull();
        expect(colSection).toHaveAttribute('aria-label', catalog.kanban.columns[colId].label);
        expect(within(colSection).getByText(catalog.kanban.columns[colId].label)).toBeInTheDocument();
        expect(
          within(colSection).getByText(catalog.kanban.columns[colId].subtitle)
        ).toBeInTheDocument();
      }

      const doneCol = container.querySelector('[data-kanban-column="done"]') as HTMLElement;
      expect(within(doneCol).getByText(catalog.kanban.emptyColumn)).toBeInTheDocument();

      const askCard = container.querySelector('[data-card-id="card-ask-01"]') as HTMLElement;
      expect(within(askCard).getByText('Clarify migration scope')).toBeInTheDocument();
      expect(within(askCard).getByText(catalog.enums.workflowScene.ask)).toBeInTheDocument();
      expect(
        within(askCard).getByText(catalog.enums.projectClassification.internal_L2)
      ).toBeInTheDocument();
      expect(within(askCard).getByText(catalog.kanban.card.askBlockerTitle)).toBeInTheDocument();
      expect(
        within(askCard).getByRole('button', { name: catalog.kanban.card.resolveAsk })
      ).toBeInTheDocument();

      const plainBacklogCard = container.querySelector(
        '[data-card-id="card-backlog-plain"]'
      ) as HTMLElement;
      expect(
        within(plainBacklogCard).getByText(catalog.enums.workflowScene.tutor)
      ).toBeInTheDocument();
      expect(
        within(plainBacklogCard).getByRole('button', { name: catalog.kanban.card.moveToReady })
      ).toBeInTheDocument();

      const blockedReadyCard = container.querySelector(
        '[data-card-id="card-ready-blocked"]'
      ) as HTMLElement;
      expect(
        within(blockedReadyCard).getByText(catalog.kanban.card.blockedByDeps)
      ).toBeInTheDocument();
      expect(
        within(blockedReadyCard).getByText(catalog.kanban.card.depsPrefix)
      ).toBeInTheDocument();
      expect(
        within(blockedReadyCard).getByRole('button', { name: catalog.kanban.card.startCard })
      ).toBeInTheDocument();

      const progCard = container.querySelector('[data-card-id="card-prog-02"]') as HTMLElement;
      expect(within(progCard).getByTestId('card-lease-badge')).toHaveTextContent(
        `${catalog.kanban.card.leasePrefix}: wt-m2-t3`
      );
      expect(
        within(progCard).getByRole('button', {
          name: formatMessage(catalog.kanban.card.logButtonTemplate, { id: 'blob_9988776' })
        })
      ).toBeInTheDocument();
      expect(
        within(progCard).getByRole('button', { name: catalog.kanban.card.sendToAiReview })
      ).toBeInTheDocument();

      const reviewCard = container.querySelector('[data-card-id="card-review-04"]') as HTMLElement;
      expect(
        within(reviewCard).getByText(catalog.enums.workflowScene.migration)
      ).toBeInTheDocument();
      expect(
        within(reviewCard).getByText(catalog.enums.projectClassification.secret_L3)
      ).toBeInTheDocument();
      expect(
        within(reviewCard).getByText(
          formatMessage(catalog.kanban.card.rejectsTemplate, { count: 1, max: 3 })
        )
      ).toBeInTheDocument();
      expect(
        within(reviewCard).getByRole('button', { name: catalog.kanban.card.sendToHumanGate })
      ).toBeInTheDocument();

      const gateCard = container.querySelector('[data-card-id="card-gate-03"]') as HTMLElement;
      expect(within(gateCard).getByText(catalog.enums.workflowScene.review)).toBeInTheDocument();
      expect(
        within(gateCard).getByText(catalog.enums.projectClassification.public_L1)
      ).toBeInTheDocument();
      expect(
        within(gateCard).getByText(`${catalog.kanban.card.originPrefix}:deepseek`)
      ).toBeInTheDocument();
      expect(
        within(gateCard).getByRole('button', { name: catalog.kanban.card.approveDone })
      ).toBeInTheDocument();
      expect(
        within(gateCard).getByRole('button', { name: catalog.kanban.card.returnCard })
      ).toBeInTheDocument();
    };

    assertKanbanLocale(en);

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });
    assertKanbanLocale(zhCN);
    expect(screen.getByText('+ 新建卡片')).toBeInTheDocument();
    expect(screen.getByText('显示已完成')).toBeInTheDocument();
    expect(screen.getByText('Ask 阻塞提问')).toBeInTheDocument();

    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    assertKanbanLocale(en);
  });

  it('localizes CardDialogs (Create, Resolve Ask, Archived Log) live while preserving raw canonical enum wire values', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('Clarify migration scope')).toBeInTheDocument());

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;

    // 1. Create Card Modal: en -> zh-CN live switch + canonical enum POST payload
    await fireEvent.click(screen.getByRole('button', { name: en.kanban.newCardButton }));
    const createDialog = screen.getByRole('dialog');
    expect(within(createDialog).getByText(en.dialogs.createModalTitle)).toBeInTheDocument();
    expect(
      within(createDialog).getByRole('button', { name: en.dialogs.closeModalAriaLabel })
    ).toBeInTheDocument();

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });

    expect(within(createDialog).getByText(zhCN.dialogs.createModalTitle)).toBeInTheDocument();
    expect(
      within(createDialog).getByRole('button', { name: zhCN.dialogs.closeModalAriaLabel })
    ).toBeInTheDocument();
    expect(within(createDialog).getByLabelText(zhCN.dialogs.titleLabel)).toHaveAttribute(
      'placeholder',
      zhCN.dialogs.titlePlaceholder
    );
    expect(within(createDialog).getByLabelText(zhCN.dialogs.descriptionLabel)).toHaveAttribute(
      'placeholder',
      zhCN.dialogs.descriptionPlaceholder
    );
    expect(within(createDialog).getByLabelText(zhCN.dialogs.dependsOnLabel)).toHaveAttribute(
      'placeholder',
      zhCN.dialogs.dependsOnPlaceholder
    );
    expect(within(createDialog).getByLabelText(zhCN.dialogs.originFamilyLabel)).toHaveAttribute(
      'placeholder',
      zhCN.dialogs.originFamilyPlaceholder
    );

    const sceneSelect = within(createDialog).getByLabelText(
      zhCN.dialogs.sceneLabel
    ) as HTMLSelectElement;
    expect(
      Array.from(sceneSelect.options).map((o) => [o.value, o.textContent])
    ).toEqual([
      ['ask', zhCN.enums.workflowSceneOption.ask],
      ['tutor', zhCN.enums.workflowSceneOption.tutor],
      ['refactor', zhCN.enums.workflowSceneOption.refactor],
      ['review', zhCN.enums.workflowSceneOption.review],
      ['migration', zhCN.enums.workflowSceneOption.migration]
    ]);

    const classSelect = within(createDialog).getByLabelText(
      zhCN.dialogs.classificationLabel
    ) as HTMLSelectElement;
    expect(
      Array.from(classSelect.options).map((o) => [o.value, o.textContent])
    ).toEqual([
      ['public_L1', zhCN.enums.projectClassification.public_L1],
      ['internal_L2', zhCN.enums.projectClassification.internal_L2],
      ['secret_L3', zhCN.enums.projectClassification.secret_L3]
    ]);

    expect(
      within(createDialog).getByRole('button', { name: zhCN.dialogs.cancel })
    ).toBeInTheDocument();
    await fireEvent.input(within(createDialog).getByLabelText(zhCN.dialogs.titleLabel), {
      target: { value: 'Wire Payload Invariance Card' }
    });
    await fireEvent.click(
      within(createDialog).getByRole('button', { name: zhCN.dialogs.createSubmit })
    );

    await waitFor(() => {
      const createCall = fetchMock.mock.calls.find(
        ([u, init]) => u === '/api/kanban/cards' && init?.method === 'POST'
      );
      expect(createCall).toBeDefined();
      const body = JSON.parse(String(createCall?.[1]?.body ?? '{}'));
      expect(body.title).toBe('Wire Payload Invariance Card');
      expect(body.scene).toBe('refactor');
      expect(body.classification).toBe('internal_L2');
    });
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    // 2. Resolve Ask Modal: zh-CN -> en -> zh-CN live switch + raw target_column wire value
    await fireEvent.click(screen.getByRole('button', { name: zhCN.kanban.card.resolveAsk }));
    const askDialog = screen.getByRole('dialog');
    expect(
      within(askDialog).getByText(
        formatMessage(zhCN.dialogs.resolveAskTitleTemplate, { title: 'Clarify migration scope' })
      )
    ).toBeInTheDocument();
    expect(within(askDialog).getByText(zhCN.dialogs.selectDecision)).toBeInTheDocument();
    expect(within(askDialog).getByLabelText(zhCN.dialogs.freeformLabel)).toHaveAttribute(
      'placeholder',
      zhCN.dialogs.freeformPlaceholder
    );
    expect(
      within(askDialog).getByRole('button', { name: zhCN.dialogs.closeModalAriaLabel })
    ).toBeInTheDocument();

    const zhTargetColSelect = within(askDialog).getByLabelText(
      zhCN.dialogs.targetColumnLabel
    ) as HTMLSelectElement;
    expect(
      Array.from(zhTargetColSelect.options).map((o) => [o.value, o.textContent])
    ).toEqual([
      ['ready', zhCN.enums.kanbanColumn.ready],
      ['human_gate', zhCN.enums.kanbanColumn.human_gate],
      ['done', zhCN.enums.kanbanColumn.done]
    ]);

    // Switch live to en while Resolve Ask Modal is open
    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    expect(
      within(askDialog).getByText(
        formatMessage(en.dialogs.resolveAskTitleTemplate, { title: 'Clarify migration scope' })
      )
    ).toBeInTheDocument();
    expect(within(askDialog).getByText(en.dialogs.selectDecision)).toBeInTheDocument();
    expect(
      within(askDialog).getByRole('button', { name: en.dialogs.closeModalAriaLabel })
    ).toBeInTheDocument();
    expect(
      within(askDialog).getByRole('button', { name: en.dialogs.submitResolution })
    ).toBeInTheDocument();

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });
    await fireEvent.change(
      within(askDialog).getByLabelText(zhCN.dialogs.targetColumnLabel),
      { target: { value: 'human_gate' } }
    );
    await fireEvent.click(
      within(askDialog).getByRole('button', { name: zhCN.dialogs.submitResolution })
    );

    await waitFor(() => {
      const resolveCall = fetchMock.mock.calls.find(
        ([u, init]) =>
          u === '/api/kanban/cards/card-ask-01/resolve-block' && init?.method === 'POST'
      );
      expect(resolveCall).toBeDefined();
      const body = JSON.parse(String(resolveCall?.[1]?.body ?? '{}'));
      expect(body.target_column).toBe('human_gate');
    });
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    // 3. Archived Log Drawer + ArchivedLogViewer: empty hint + loaded slice live en <-> zh-CN
    await fireEvent.click(screen.getByRole('button', { name: zhCN.shell.archivedLogs }));
    const logDrawer = screen.getByRole('dialog');
    expect(within(logDrawer).getByText(zhCN.dialogs.logDrawerTitle)).toBeInTheDocument();
    expect(within(logDrawer).getByText(zhCN.dialogs.logDrawerDefaultSubtitle)).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', { name: zhCN.dialogs.closeDrawerAriaLabel })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', { name: zhCN.dialogs.fetchBlob })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByText((_, node) =>
        Boolean(
          node?.tagName === 'DIV' &&
            node.children.length === 1 &&
            node.firstElementChild?.tagName === 'CODE' &&
            node.textContent?.includes(zhCN.dialogs.logViewer.emptyHintBeforeBlobId.trim()) &&
            node.textContent?.includes('blob_id') &&
            node.textContent?.includes(zhCN.dialogs.logViewer.emptyHintAfterBlobId.trim())
        )
      )
    ).toBeInTheDocument();

    // Live switch to en on empty drawer
    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    expect(within(logDrawer).getByText(en.dialogs.logDrawerTitle)).toBeInTheDocument();
    expect(within(logDrawer).getByText(en.dialogs.logDrawerDefaultSubtitle)).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', { name: en.dialogs.closeDrawerAriaLabel })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByText((_, node) =>
        Boolean(
          node?.tagName === 'DIV' &&
            node.children.length === 1 &&
            node.firstElementChild?.tagName === 'CODE' &&
            node.textContent?.includes(en.dialogs.logViewer.emptyHintBeforeBlobId.trim()) &&
            node.textContent?.includes('blob_id') &&
            node.textContent?.includes(en.dialogs.logViewer.emptyHintAfterBlobId.trim())
        )
      )
    ).toBeInTheDocument();

    // Fetch slice and verify live switch en -> zh-CN on loaded ArchivedLogViewer
    await fireEvent.input(within(logDrawer).getByLabelText(en.dialogs.blobIdLabel), {
      target: { value: 'blob_99887766' }
    });
    await fireEvent.click(within(logDrawer).getByRole('button', { name: en.dialogs.fetchBlob }));
    await waitFor(() => {
      expect(within(logDrawer).getByText('[2] error: assertion failed')).toBeInTheDocument();
    });

    expect(
      within(logDrawer).getByText(
        formatMessage(en.dialogs.logViewer.rangeTemplate, { start: 1, end: 200, total: 250 })
      )
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByText(
        formatMessage(en.dialogs.logViewer.bytesTemplate, {
          bytes: (18432).toLocaleString('en')
        })
      )
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', {
        name: formatMessage(en.dialogs.logViewer.prevTemplate, { count: 200 })
      })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', {
        name: formatMessage(en.dialogs.logViewer.nextTemplate, { count: 200 })
      })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', { name: en.dialogs.logViewer.loadRangeButton })
    ).toBeInTheDocument();

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });

    expect(
      within(logDrawer).getByText(
        formatMessage(zhCN.dialogs.logViewer.rangeTemplate, { start: 1, end: 200, total: 250 })
      )
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByText(
        formatMessage(zhCN.dialogs.logViewer.bytesTemplate, {
          bytes: (18432).toLocaleString('zh-CN')
        })
      )
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', {
        name: formatMessage(zhCN.dialogs.logViewer.prevTemplate, { count: 200 })
      })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', {
        name: formatMessage(zhCN.dialogs.logViewer.nextTemplate, { count: 200 })
      })
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByLabelText(zhCN.dialogs.logViewer.startLineLabel)
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByLabelText(zhCN.dialogs.logViewer.endLineLabel)
    ).toBeInTheDocument();
    expect(
      within(logDrawer).getByRole('button', { name: zhCN.dialogs.logViewer.loadRangeButton })
    ).toBeInTheDocument();
    expect(within(logDrawer).getByText('[2] error: assertion failed')).toBeInTheDocument();
  });

  it('switches TracksTab headers, yes/no, TrackStatusBadge states, and /healthz heading live between en and zh-CN', async () => {
    const baseFetch = fetchMock.getMockImplementation()!;
    fetchMock.mockImplementation(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input.toString();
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
              last_error_code: null
            },
            {
              track_id: 'anthropic_direct',
              state: 'degraded',
              configured: true,
              consecutive_failures: 2,
              total_requests: 10,
              failed_requests: 2,
              last_error_code: 429
            },
            {
              track_id: 'openai_relay',
              state: 'open',
              configured: false,
              consecutive_failures: 5,
              total_requests: 8,
              failed_requests: 5,
              last_error_code: 503
            },
            {
              track_id: 'local_ollama',
              state: 'unconfigured',
              configured: false,
              consecutive_failures: 0,
              total_requests: 0,
              failed_requests: 0,
              last_error_code: null
            }
          ],
          telemetry: {
            total_requests: 32,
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
      return baseFetch(input, init);
    });

    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: en.nav.tracks }));

    const assertTracksLocale = (catalog: typeof en | typeof zhCN) => {
      expect(screen.getByText(catalog.tracks.heading)).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.tracks.colTrackId })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.tracks.colCircuit })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.tracks.colConfigured })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.tracks.colRequests })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.tracks.colLastError })
      ).toBeInTheDocument();

      expect(screen.getAllByText(catalog.tracks.yes)).toHaveLength(2);
      expect(screen.getAllByText(catalog.tracks.no)).toHaveLength(2);

      expect(screen.getByText(catalog.enums.trackCircuitState.healthy)).toBeInTheDocument();
      expect(screen.getByText(catalog.enums.trackCircuitState.degraded)).toBeInTheDocument();
      expect(screen.getByText(catalog.enums.trackCircuitState.open)).toBeInTheDocument();
      expect(screen.getByText(catalog.enums.trackCircuitState.unconfigured)).toBeInTheDocument();

      expect(
        screen.getByText(formatMessage(catalog.tracks.failsTemplate, { count: 2 }))
      ).toBeInTheDocument();
      expect(
        screen.getByText(formatMessage(catalog.tracks.failsTemplate, { count: 5 }))
      ).toBeInTheDocument();

      expect(screen.getByText(catalog.tracks.healthzHeading)).toBeInTheDocument();
      expect(screen.getByText('nvidia_nim')).toBeInTheDocument();
      expect(screen.getByText('anthropic_direct')).toBeInTheDocument();
      expect(screen.getByText('openai_relay')).toBeInTheDocument();
      expect(screen.getByText('local_ollama')).toBeInTheDocument();
    };

    assertTracksLocale(en);

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });
    assertTracksLocale(zhCN);
    expect(screen.getByText('健康')).toBeInTheDocument();
    expect(screen.getByText('降级')).toBeInTheDocument();
    expect(screen.getByText('熔断')).toBeInTheDocument();
    expect(screen.getByText('未配置')).toBeInTheDocument();
    expect(screen.getAllByText('是')).toHaveLength(2);
    expect(screen.getAllByText('否')).toHaveLength(2);

    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    assertTracksLocale(en);
  });

  it('switches ModelsMcpTab catalog headers, capability badges, MCP buttons, and initial idle output live between en and zh-CN', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: en.nav.models }));
    expect(screen.getByText('flash-default')).toBeInTheDocument();

    const assertModelsLocale = (catalog: typeof en | typeof zhCN, expectIdleOutput: boolean) => {
      expect(screen.getByText(catalog.models.catalogHeading)).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: catalog.models.reloadModels })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.models.colModelId })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.models.colTrackOwner })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.models.colContextMaxOut })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.models.colPricing })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('columnheader', { name: catalog.models.colCapabilities })
      ).toBeInTheDocument();

      const expectedCaps = `${catalog.models.capReasoning}, ${catalog.models.capTools}, ${catalog.models.capCache}`;
      expect(screen.getByText(expectedCaps)).toBeInTheDocument();

      expect(screen.getByText(catalog.models.mcpHeading)).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: catalog.models.probeInitialize })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: catalog.models.probeToolsList })
      ).toBeInTheDocument();

      if (expectIdleOutput) {
        expect(screen.getByText(catalog.models.mcpInitialOutput)).toBeInTheDocument();
      }
    };

    assertModelsLocale(en, true);

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });
    assertModelsLocale(zhCN, true);

    await fireEvent.click(screen.getByRole('button', { name: zhCN.models.probeToolsList }));
    await waitFor(() => {
      expect(screen.getByText(/POST \/mcp \(tools\/list\) -> HTTP 200/)).toBeInTheDocument();
      expect(screen.getByText(/board_claim/)).toBeInTheDocument();
    });

    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    assertModelsLocale(en, false);
  });
});
