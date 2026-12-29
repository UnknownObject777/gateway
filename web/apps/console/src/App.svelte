<script lang="ts">
  import { onMount } from 'svelte';
  import {
    applyTheme,
    HIGH_CONTRAST_STORAGE_KEY,
    THEME_STORAGE_KEY,
    type ArchivedLogSlice,
    type KanbanCardData,
    type KanbanColumnId,
    type ProjectClassification,
    type ThemePreference,
    type ToastMessage,
    type WorkflowScene
  } from '@gateway/ui';
  import {
    Badge,
    Button,
    Input,
    Select,
    Switch,
    Textarea
  } from '@gateway/ui/primitives';
  import {
    AppSidebarShell,
    Drawer,
    Modal,
    Toaster,
    createToastController
  } from '@gateway/ui/layout';
  import {
    ArchivedLogViewer,
    KanbanBoard,
    TrackStatusBadge
  } from '@gateway/ui/agentic';
  import {
    createKanbanCard,
    fetchArchivedBlob,
    fetchHealthz,
    fetchKanbanCards,
    fetchModels,
    probeMcp,
    resolveKanbanBlock,
    transitionKanbanCard,
    type HealthzResponse,
    type ModelCatalogEntry
  } from './lib/api.js';

  type ConsoleTab = 'kanban' | 'tracks' | 'models';

  const toastController = createToastController();
  let toasts = $state<ToastMessage[]>([]);
  $effect(() => {
    const unsub = toastController.subscribe((items) => {
      toasts = items;
    });
    return unsub;
  });

  let activeTab = $state<ConsoleTab>('kanban');
  let themePreference = $state<ThemePreference>('light');
  let highContrast = $state(false);
  let showDone = $state(false);

  let healthz = $state<HealthzResponse | null>(null);
  let healthError = $state<string | null>(null);
  let models = $state<ModelCatalogEntry[]>([]);
  let mcpOutput = $state('Click "Probe initialize" or "Probe tools/list" to inspect /mcp JSON-RPC.');
  let cards = $state<KanbanCardData[]>([]);
  let counts = $state<Partial<Record<KanbanColumnId, number>>>({});
  let kanbanError = $state<string | null>(null);
  let refreshing = $state(false);

  // Create Card Modal state
  let createModalOpen = $state(false);
  let createTitle = $state('');
  let createDescription = $state('');
  let createScene = $state<WorkflowScene>('refactor');
  let createClassification = $state<ProjectClassification>('internal_L2');
  let createDependsOn = $state('');
  let createOriginFamily = $state('');
  let createSubmitting = $state(false);

  // Resolve Ask Blocker Modal state
  let askModalOpen = $state(false);
  let askTargetCard = $state<KanbanCardData | null>(null);
  let askSelectedChoice = $state('');
  let askFreeform = $state('');
  let askTargetColumn = $state<KanbanColumnId>('ready');
  let askSubmitting = $state(false);

  // ArchivedLogViewer Drawer state
  let logDrawerOpen = $state(false);
  let activeBlobId = $state('');
  let blobInput = $state('');
  let logSlice = $state<ArchivedLogSlice | null>(null);
  let logLoading = $state(false);
  let logError = $state<string | null>(null);

  const telemetry = $derived(healthz?.telemetry ?? {});
  const tracks = $derived(
    healthz?.tracks && healthz.tracks.length > 0
      ? healthz.tracks
      : (telemetry.tracks ?? [])
  );

  function syncThemeToDom(pref: ThemePreference, hc: boolean): void {
    const prefersDark =
      typeof window !== 'undefined' &&
      Boolean(window.matchMedia?.('(prefers-color-scheme: dark)').matches);
    applyTheme(
      typeof document !== 'undefined' ? document.documentElement : null,
      { preference: pref, highContrast: hc },
      prefersDark
    );
    try {
      localStorage.setItem(THEME_STORAGE_KEY, pref);
      localStorage.setItem(HIGH_CONTRAST_STORAGE_KEY, String(hc));
    } catch {
      // ignore storage errors in restricted contexts
    }
  }

  function handleThemeChange(next: string): void {
    const pref = next as ThemePreference;
    themePreference = pref;
    highContrast = pref === 'high-contrast';
    syncThemeToDom(pref, highContrast);
  }

  function handleHighContrastChange(next: boolean): void {
    highContrast = next;
    if (!next && themePreference === 'high-contrast') {
      themePreference = 'light';
    }
    syncThemeToDom(themePreference, next);
  }

  async function loadHealthz(): Promise<void> {
    try {
      healthz = await fetchHealthz();
      healthError = null;
    } catch (err) {
      healthError = err instanceof Error ? err.message : String(err);
    }
  }

  async function loadModels(): Promise<void> {
    try {
      const res = await fetchModels();
      models = Array.isArray(res.data) ? res.data : [];
    } catch {
      models = [];
    }
  }

  async function loadKanban(): Promise<void> {
    try {
      const res = await fetchKanbanCards();
      cards = Array.isArray(res.cards) ? res.cards : [];
      counts = res.counts ?? {};
      kanbanError = null;
    } catch (err) {
      kanbanError = err instanceof Error ? err.message : String(err);
    }
  }

  async function refreshAll(): Promise<void> {
    refreshing = true;
    await Promise.all([loadHealthz(), loadKanban(), loadModels()]);
    refreshing = false;
  }

  async function handleCreateCard(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!createTitle.trim()) return;
    createSubmitting = true;
    try {
      const deps = createDependsOn
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      await createKanbanCard({
        title: createTitle.trim(),
        description: createDescription.trim(),
        scene: createScene,
        classification: createClassification,
        depends_on: deps,
        origin_model_family: createOriginFamily.trim() || undefined
      });
      createModalOpen = false;
      createTitle = '';
      createDescription = '';
      createDependsOn = '';
      createOriginFamily = '';
      toastController.push({ title: 'Card created', variant: 'success' });
      await loadKanban();
    } catch (err) {
      toastController.push({
        title: 'Failed to create card',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    } finally {
      createSubmitting = false;
    }
  }

  async function handleMoveCard(cardId: string, target: KanbanColumnId): Promise<void> {
    try {
      await transitionKanbanCard(cardId, { target_column: target });
      toastController.push({ title: `Moved card to ${target}`, variant: 'info' });
      await loadKanban();
    } catch (err) {
      toastController.push({
        title: 'Transition failed',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }

  async function handleApproveGate(cardId: string): Promise<void> {
    try {
      await transitionKanbanCard(cardId, {
        target_column: 'done',
        reason: 'Approved at Human Gate'
      });
      toastController.push({
        title: 'Card approved -> Done (lease revoked)',
        variant: 'success'
      });
      await loadKanban();
    } catch (err) {
      toastController.push({
        title: 'Approval failed',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }

  async function handleRejectGate(cardId: string): Promise<void> {
    try {
      await transitionKanbanCard(cardId, {
        target_column: 'in_progress',
        reason: 'Returned from Human Gate'
      });
      toastController.push({ title: 'Card returned to In Progress', variant: 'warning' });
      await loadKanban();
    } catch (err) {
      toastController.push({
        title: 'Return failed',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }

  function openResolveAsk(card: KanbanCardData): void {
    askTargetCard = card;
    askSelectedChoice = card.ask_blocker?.choices[0]?.id ?? '';
    askFreeform = '';
    askTargetColumn = 'ready';
    askModalOpen = true;
  }

  async function handleResolveAskSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!askTargetCard) return;
    askSubmitting = true;
    try {
      await resolveKanbanBlock(askTargetCard.id, {
        selected_choice_id: askSelectedChoice || undefined,
        freeform_answer: askFreeform.trim() || undefined,
        target_column: askTargetColumn
      });
      askModalOpen = false;
      askTargetCard = null;
      toastController.push({ title: 'Ask blocker resolved', variant: 'success' });
      await loadKanban();
    } catch (err) {
      toastController.push({
        title: 'Failed to resolve Ask blocker',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    } finally {
      askSubmitting = false;
    }
  }

  async function openBlobDrawer(blobId: string, startLine = 1, endLine = 200): Promise<void> {
    activeBlobId = blobId;
    blobInput = blobId;
    logDrawerOpen = true;
    await loadBlobSlice(blobId, startLine, endLine);
  }

  async function loadBlobSlice(blobId: string, startLine = 1, endLine = 200): Promise<void> {
    if (!blobId.trim()) return;
    logLoading = true;
    logError = null;
    try {
      logSlice = await fetchArchivedBlob(blobId.trim(), startLine, endLine);
    } catch (err) {
      logSlice = null;
      logError = err instanceof Error ? err.message : String(err);
    } finally {
      logLoading = false;
    }
  }

  async function runMcpProbe(method: 'initialize' | 'tools/list'): Promise<void> {
    try {
      const res = await probeMcp(method);
      mcpOutput = `POST /mcp (${method}) -> HTTP ${res.status}\n${res.body}`;
    } catch (err) {
      mcpOutput = `POST /mcp error: ${err instanceof Error ? err.message : String(err)}`;
    }
  }

  onMount(() => {
    try {
      const savedPref = localStorage.getItem(THEME_STORAGE_KEY) as ThemePreference | null;
      const savedHc = localStorage.getItem(HIGH_CONTRAST_STORAGE_KEY) === 'true';
      if (savedPref) themePreference = savedPref;
      highContrast = savedHc || savedPref === 'high-contrast';
      syncThemeToDom(themePreference, highContrast);
    } catch {
      // ignore
    }
    void refreshAll();
  });
</script>

<AppSidebarShell title="Agentic AI Gateway">
  {#snippet sidebar({ collapsed })}
    <nav class="space-y-1" aria-label="Console sections">
      <button
        type="button"
        aria-label="Thin Kanban"
        title={collapsed ? 'Thin Kanban' : undefined}
        aria-current={activeTab === 'kanban' ? 'page' : undefined}
        onclick={() => (activeTab = 'kanban')}
        class={`flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-[0.8125rem] font-medium transition-colors cursor-pointer ${
          activeTab === 'kanban'
            ? 'bg-base-900 text-base-0 dark:bg-base-0 dark:text-base-1000'
            : 'text-base-700 hover:bg-base-100 dark:text-base-300 dark:hover:bg-base-850'
        }`}
      >
        <span aria-hidden="true">▤</span>
        {#if !collapsed}<span>Thin Kanban</span>{/if}
      </button>

      <button
        type="button"
        aria-label="Compute Tracks"
        title={collapsed ? 'Compute Tracks' : undefined}
        aria-current={activeTab === 'tracks' ? 'page' : undefined}
        onclick={() => (activeTab = 'tracks')}
        class={`flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-[0.8125rem] font-medium transition-colors cursor-pointer ${
          activeTab === 'tracks'
            ? 'bg-base-900 text-base-0 dark:bg-base-0 dark:text-base-1000'
            : 'text-base-700 hover:bg-base-100 dark:text-base-300 dark:hover:bg-base-850'
        }`}
      >
        <span aria-hidden="true">◎</span>
        {#if !collapsed}<span>Compute Tracks</span>{/if}
      </button>

      <button
        type="button"
        aria-label="Models & MCP"
        title={collapsed ? 'Models & MCP' : undefined}
        aria-current={activeTab === 'models' ? 'page' : undefined}
        onclick={() => (activeTab = 'models')}
        class={`flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-[0.8125rem] font-medium transition-colors cursor-pointer ${
          activeTab === 'models'
            ? 'bg-base-900 text-base-0 dark:bg-base-0 dark:text-base-1000'
            : 'text-base-700 hover:bg-base-100 dark:text-base-300 dark:hover:bg-base-850'
        }`}
      >
        <span aria-hidden="true">⌘</span>
        {#if !collapsed}<span>Models &amp; MCP</span>{/if}
      </button>
    </nav>
  {/snippet}

  {#snippet topbar()}
    <div class="flex items-center gap-2 min-w-0">
      <h1 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 truncate">
        Gateway Console
      </h1>
      {#if healthz}
        <Badge variant="success">status: {healthz.status}</Badge>
      {:else if healthError}
        <Badge variant="error">offline</Badge>
      {:else}
        <Badge variant="neutral">probing…</Badge>
      {/if}
      {#if healthz?.active_tier}
        <Badge variant="info" pill={false}>{healthz.active_tier}</Badge>
      {/if}
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <Button
        size="sm"
        variant="secondary"
        onclick={() => {
          logDrawerOpen = true;
        }}
      >
        Archived Logs
      </Button>

      <Select
        compact
        ariaLabel="Theme"
        value={themePreference}
        onchange={handleThemeChange}
        options={[
          { value: 'light', label: 'Light' },
          { value: 'dark', label: 'Dark' },
          { value: 'oled-dark', label: 'OLED Dark' },
          { value: 'high-contrast', label: 'High Contrast' }
        ]}
      />

      <div class="flex items-center gap-1.5 text-[0.75rem] text-base-600 dark:text-base-300">
        <span>HC</span>
        <Switch
          label="High Contrast Mode"
          checked={highContrast}
          onchange={handleHighContrastChange}
        />
      </div>

      <Button size="sm" variant="secondary" loading={refreshing} onclick={refreshAll}>
        Refresh
      </Button>
    </div>
  {/snippet}

  <div class="space-y-4">
    <section
      aria-label="Telemetry Metrics"
      class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3"
    >
      <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
        <div class="text-[0.75rem] text-base-500">Total Requests</div>
        <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
          {telemetry.total_requests ?? 0}
        </div>
        <div class="mt-0.5 text-[0.75rem] text-base-500">
          dropped: {telemetry.dropped_telemetry_events ?? 0}
        </div>
      </div>

      <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
        <div class="text-[0.75rem] text-base-500">Tokens (Prompt / Completion)</div>
        <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
          {telemetry.prompt_tokens ?? 0} / {telemetry.completion_tokens ?? 0}
        </div>
        <div class="mt-0.5 text-[0.75rem] text-base-500">
          cached: {telemetry.cached_tokens ?? 0}
        </div>
      </div>

      <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
        <div class="text-[0.75rem] text-base-500">Estimated Cost / Savings</div>
        <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
          ${Number(telemetry.estimated_cost_usd ?? 0).toFixed(6)}
        </div>
        <div class="mt-0.5 text-[0.75rem] text-green-700 dark:text-green-200">
          saved: ${Number(telemetry.estimated_savings_usd ?? 0).toFixed(6)}
        </div>
      </div>

      <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
        <div class="text-[0.75rem] text-base-500">Secret Redactions</div>
        <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
          {telemetry.redactions_count ?? 0}
        </div>
        <div class="mt-0.5 text-[0.75rem] text-base-500">
          tier: {healthz?.active_tier ?? '—'}
        </div>
      </div>
    </section>

    {#if activeTab === 'kanban'}
      <section class="space-y-3" aria-label="Thin Kanban Board">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
              Thin Kanban Workspace
            </h2>
            <p class="text-[0.75rem] text-base-500 m-0">
              5-column active execution state machine with Card Lease &amp; Ask blockers
            </p>
          </div>
          <div class="flex items-center gap-3">
            <label class="flex items-center gap-2 text-[0.8125rem] text-base-700 dark:text-base-300">
              <span>Show Done</span>
              <Switch bind:checked={showDone} label="Show Done Column" />
            </label>
          </div>
        </div>

        {#if kanbanError}
          <div
            role="alert"
            class="rounded-2xl border border-red-500/30 bg-red-500/10 px-4 py-2.5 text-[0.8125rem] text-red-700 dark:text-red-200"
          >
            Kanban endpoint unavailable: {kanbanError}
          </div>
        {/if}

        <KanbanBoard
          {cards}
          {counts}
          {showDone}
          oncreatecard={() => (createModalOpen = true)}
          onmove={handleMoveCard}
          onresolveask={openResolveAsk}
          onapprove={handleApproveGate}
          onreject={handleRejectGate}
          oninspectblob={(blobId) => void openBlobDrawer(blobId)}
        />
      </section>
    {:else if activeTab === 'tracks'}
      <section class="space-y-4">
        <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
          <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-3">
            Compute Tracks &amp; Circuit Breakers
          </h2>
          <div class="overflow-x-auto">
            <table class="w-full border-collapse text-[0.8125rem]">
              <thead>
                <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
                  <th class="py-2 pr-3 font-medium">Track ID</th>
                  <th class="py-2 pr-3 font-medium">Circuit</th>
                  <th class="py-2 pr-3 font-medium">Configured</th>
                  <th class="py-2 pr-3 font-medium">Requests (Total / Failed)</th>
                  <th class="py-2 font-medium">Last Error</th>
                </tr>
              </thead>
              <tbody>
                {#if tracks.length === 0}
                  <tr>
                    <td colspan="5" class="py-4 text-base-500">No compute tracks registered.</td>
                  </tr>
                {:else}
                  {#each tracks as track (track.track_id)}
                    <tr class="border-b border-base-100/70 dark:border-base-850/70">
                      <td class="py-2 pr-3 font-mono">{track.track_id}</td>
                      <td class="py-2 pr-3"><TrackStatusBadge {track} /></td>
                      <td class="py-2 pr-3">{track.configured ? 'yes' : 'no'}</td>
                      <td class="py-2 pr-3 font-mono">
                        {track.total_requests} / {track.failed_requests}
                      </td>
                      <td class="py-2 font-mono text-base-500">
                        {track.last_error_code ?? '—'}
                      </td>
                    </tr>
                  {/each}
                {/if}
              </tbody>
            </table>
          </div>
        </div>

        <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
          <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-2">
            Live /healthz Payload
          </h2>
          <pre class="m-0 max-h-72 overflow-auto rounded-xl border border-base-100 bg-base-50 p-3 font-mono text-[0.75rem] dark:border-base-850 dark:bg-base-950">{healthz ? JSON.stringify(healthz, null, 2) : (healthError ?? 'Loading…')}</pre>
        </div>
      </section>
    {:else if activeTab === 'models'}
      <section class="space-y-4">
        <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
          <div class="flex items-center justify-between gap-2 mb-3">
            <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
              Model Catalog &amp; Pricing (/v1/models)
            </h2>
            <Button size="sm" variant="secondary" onclick={loadModels}>Reload Models</Button>
          </div>
          <div class="overflow-x-auto">
            <table class="w-full border-collapse text-[0.8125rem]">
              <thead>
                <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
                  <th class="py-2 pr-3 font-medium">Model ID</th>
                  <th class="py-2 pr-3 font-medium">Track / Owner</th>
                  <th class="py-2 pr-3 font-medium">Context / Max Out</th>
                  <th class="py-2 pr-3 font-medium">Input / Output ($/tok)</th>
                  <th class="py-2 font-medium">Capabilities</th>
                </tr>
              </thead>
              <tbody>
                {#if models.length === 0}
                  <tr>
                    <td colspan="5" class="py-4 text-base-500">No models loaded.</td>
                  </tr>
                {:else}
                  {#each models.slice(0, 30) as model (model.id)}
                    <tr class="border-b border-base-100/70 dark:border-base-850/70">
                      <td class="py-2 pr-3 font-mono text-[0.75rem]">{model.id}</td>
                      <td class="py-2 pr-3 font-mono text-[0.75rem]">
                        {model.track_id ?? model.owned_by ?? 'gateway'}
                      </td>
                      <td class="py-2 pr-3 font-mono text-[0.75rem]">
                        {model.context_window ?? '—'} / {model.max_output_tokens ?? '—'}
                      </td>
                      <td class="py-2 pr-3 font-mono text-[0.75rem]">
                        {model.pricing?.input_cost_per_token != null
                          ? model.pricing.input_cost_per_token.toExponential(2)
                          : '—'}
                        /
                        {model.pricing?.output_cost_per_token != null
                          ? model.pricing.output_cost_per_token.toExponential(2)
                          : '—'}
                      </td>
                      <td class="py-2 text-[0.75rem]">
                        {[
                          model.supports_reasoning ? 'reasoning' : null,
                          model.supports_function_calling ? 'tools' : null,
                          model.supports_prompt_caching ? 'cache' : null
                        ]
                          .filter(Boolean)
                          .join(', ') || '—'}
                      </td>
                    </tr>
                  {/each}
                {/if}
              </tbody>
            </table>
          </div>
        </div>

        <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
          <div class="flex flex-wrap items-center justify-between gap-2 mb-3">
            <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
              Control Plane MCP Probe (/mcp)
            </h2>
            <div class="flex items-center gap-2">
              <Button size="sm" variant="primary" onclick={() => runMcpProbe('initialize')}>
                Probe MCP initialize
              </Button>
              <Button size="sm" variant="secondary" onclick={() => runMcpProbe('tools/list')}>
                Probe tools/list
              </Button>
            </div>
          </div>
          <pre class="m-0 max-h-72 overflow-auto rounded-xl border border-base-100 bg-base-50 p-3 font-mono text-[0.75rem] dark:border-base-850 dark:bg-base-950">{mcpOutput}</pre>
        </div>
      </section>
    {/if}
  </div>
</AppSidebarShell>

<Modal bind:open={createModalOpen} title="Create Thin Kanban Card" size="md">
  <form id="create-card-form" class="space-y-3" onsubmit={handleCreateCard}>
    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">Title</span>
      <Input bind:value={createTitle} placeholder="Implement cross-platform tool lowering" required />
    </label>

    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">Description</span>
      <Textarea bind:value={createDescription} placeholder="Scope, invariants, and acceptance notes" />
    </label>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Workflow Scene</span>
        <Select
          bind:value={createScene}
          class="w-full"
          options={[
            { value: 'ask', label: 'ask (read-only)' },
            { value: 'tutor', label: 'tutor (Socratic)' },
            { value: 'refactor', label: 'refactor (scoped write)' },
            { value: 'review', label: 'review (heterogeneous)' },
            { value: 'migration', label: 'migration (scoped write)' }
          ]}
        />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Classification</span>
        <Select
          bind:value={createClassification}
          class="w-full"
          options={[
            { value: 'public_L1', label: 'public_L1' },
            { value: 'internal_L2', label: 'internal_L2' },
            { value: 'secret_L3', label: 'secret_L3' }
          ]}
        />
      </label>
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Depends On (comma IDs)</span>
        <Input bind:value={createDependsOn} placeholder="card-1, card-2" />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Origin Model Family</span>
        <Input bind:value={createOriginFamily} placeholder="deepseek / qwen" />
      </label>
    </div>
  </form>

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (createModalOpen = false)}>Cancel</Button>
    <Button
      type="submit"
      form="create-card-form"
      variant="primary"
      size="sm"
      loading={createSubmitting}
    >
      Create Card
    </Button>
  {/snippet}
</Modal>

<Modal
  bind:open={askModalOpen}
  title={askTargetCard ? `Resolve Ask: ${askTargetCard.title}` : 'Resolve Ask Blocker'}
  size="md"
>
  {#if askTargetCard?.ask_blocker}
    <form id="resolve-ask-form" class="space-y-3" onsubmit={handleResolveAskSubmit}>
      <div class="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-[0.8125rem]">
        <div class="font-medium text-amber-800 dark:text-amber-200">
          {askTargetCard.ask_blocker.question}
        </div>
        {#if askTargetCard.ask_blocker.reason}
          <p class="mt-1 text-[0.75rem] text-base-600 dark:text-base-300 m-0">
            {askTargetCard.ask_blocker.reason}
          </p>
        {/if}
      </div>

      {#if askTargetCard.ask_blocker.choices.length > 0}
        <fieldset class="space-y-2 border-0 p-0 m-0">
          <legend class="text-[0.8125rem] font-medium text-base-800 dark:text-base-200 mb-1">
            Select Decision
          </legend>
          {#each askTargetCard.ask_blocker.choices as choice (choice.id)}
            <label
              class={`flex items-start gap-2 rounded-xl border p-2.5 text-[0.8125rem] cursor-pointer transition-colors ${
                askSelectedChoice === choice.id
                  ? 'border-blue-500 bg-blue-500/10'
                  : 'border-base-200 dark:border-base-850'
              }`}
            >
              <input
                type="radio"
                name="ask-choice"
                value={choice.id}
                checked={askSelectedChoice === choice.id}
                onchange={() => (askSelectedChoice = choice.id)}
                class="mt-0.5"
              />
              <div>
                <div class="font-medium text-base-950 dark:text-base-0">{choice.label}</div>
                {#if choice.description}
                  <div class="text-[0.75rem] text-base-500">{choice.description}</div>
                {/if}
              </div>
            </label>
          {/each}
        </fieldset>
      {/if}

      {#if askTargetCard.ask_blocker.allow_freeform !== false}
        <label class="block space-y-1 text-[0.8125rem]">
          <span class="font-medium text-base-800 dark:text-base-200">Freeform Guidance</span>
          <Textarea
            bind:value={askFreeform}
            placeholder="Optional operator guidance or override notes"
          />
        </label>
      {/if}

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Target Column</span>
        <Select
          bind:value={askTargetColumn}
          class="w-full"
          options={[
            { value: 'ready', label: 'ready' },
            { value: 'human_gate', label: 'human_gate' },
            { value: 'done', label: 'done' }
          ]}
        />
      </label>
    </form>
  {/if}

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (askModalOpen = false)}>Cancel</Button>
    <Button
      type="submit"
      form="resolve-ask-form"
      variant="primary"
      size="sm"
      loading={askSubmitting}
    >
      Submit Resolution
    </Button>
  {/snippet}
</Modal>

<Drawer
  bind:open={logDrawerOpen}
  title="Archived Log Viewer"
  subtitle={activeBlobId || 'Tool Output Folding inspection'}
  widthClass="max-w-3xl"
>
  <div class="space-y-4">
    <form
      class="flex flex-wrap items-end gap-2"
      onsubmit={(e) => {
        e.preventDefault();
        void openBlobDrawer(blobInput, 1, 200);
      }}
    >
      <label class="flex-1 min-w-[14rem] space-y-1 text-[0.75rem] text-base-500">
        <span>Blob ID</span>
        <Input
          compact
          bind:value={blobInput}
          placeholder="blob_12345678"
          class="font-mono"
          aria-label="Blob ID"
        />
      </label>
      <Button size="sm" type="submit" variant="primary">Fetch Blob</Button>
    </form>

    <ArchivedLogViewer
      slice={logSlice}
      loading={logLoading}
      error={logError}
      onpage={(start, end) => void loadBlobSlice(activeBlobId, start, end)}
    />
  </div>
</Drawer>

<Toaster {toasts} ondismiss={(id) => toastController.dismiss(id)} />
