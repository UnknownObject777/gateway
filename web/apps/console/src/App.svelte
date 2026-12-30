<script lang="ts">
  import { onMount } from 'svelte';
  import type {
    ArchivedLogSlice,
    KanbanCardData,
    KanbanColumnId,
    ThemePreference,
    ToastMessage
  } from '@gateway/ui';
  import { Badge, Button, Select, Switch } from '@gateway/ui/primitives';
  import { AppSidebarShell, Toaster, createToastController } from '@gateway/ui/layout';
  import {
    createKanbanCard,
    fetchArchivedBlob,
    fetchHealthz,
    fetchKanbanCards,
    fetchModels,
    probeMcp,
    resolveKanbanBlock,
    transitionKanbanCard,
    type CreateKanbanCardPayload,
    type HealthzResponse,
    type ModelCatalogEntry,
    type ResolveBlockPayload
  } from './lib/api.js';
  import {
    loadSavedThemeState,
    selectThemePreference,
    toggleHighContrast
  } from './lib/theme-state.js';
  import {
    buildSidebarShellLabels,
    buildToasterLabels,
    detectInitialLocale,
    formatActiveTier,
    formatKanbanColumn,
    formatMessage,
    getCatalog,
    selectLocale,
    syncLocaleToDom,
    type ConsoleLocale
  } from './lib/i18n/index.js';
  import CardDialogs from './components/CardDialogs.svelte';
  import GovernanceBenchTab from './components/GovernanceBenchTab.svelte';
  import KanbanTab from './components/KanbanTab.svelte';
  import MemoryBlackboardTab from './components/MemoryBlackboardTab.svelte';
  import ModelsMcpTab from './components/ModelsMcpTab.svelte';
  import ScavengerBotsTab from './components/ScavengerBotsTab.svelte';
  import TelemetryGrid from './components/TelemetryGrid.svelte';
  import TracksTab from './components/TracksTab.svelte';

  type ConsoleTab = 'kanban' | 'tracks' | 'models' | 'memory' | 'bots' | 'governance';
  type McpProbeResult =
    | { kind: 'ok'; method: 'initialize' | 'tools/list'; status: number; body: string }
    | { kind: 'error'; error: string };

  const toastController = createToastController();
  let toasts = $state<ToastMessage[]>([]);
  $effect(() => toastController.subscribe((items) => (toasts = items)));

  let activeTab = $state<ConsoleTab>('kanban');
  let locale = $state<ConsoleLocale>(detectInitialLocale());
  const catalog = $derived(getCatalog(locale));
  const navItems = $derived<ReadonlyArray<{ id: ConsoleTab; label: string; icon: string }>>([
    { id: 'kanban', label: catalog.nav.kanban, icon: '▤' },
    { id: 'tracks', label: catalog.nav.tracks, icon: '◎' },
    { id: 'models', label: catalog.nav.models, icon: '⌘' },
    { id: 'memory', label: catalog.nav.memory, icon: '◈' },
    { id: 'bots', label: catalog.nav.bots, icon: '⚙' },
    { id: 'governance', label: catalog.nav.governance, icon: '⛨' }
  ]);

  let themePreference = $state<ThemePreference>('light');
  let highContrast = $state(false);
  let showDone = $state(false);

  let healthz = $state<HealthzResponse | null>(null);
  let healthError = $state<string | null>(null);
  let models = $state<ModelCatalogEntry[]>([]);
  let mcpProbeResult = $state<McpProbeResult | null>(null);
  const mcpOutput = $derived.by(() => {
    if (!mcpProbeResult) return catalog.models.mcpInitialOutput;
    if (mcpProbeResult.kind === 'error') {
      return formatMessage(catalog.models.mcpErrorTemplate, { error: mcpProbeResult.error });
    }
    const header = formatMessage(catalog.models.mcpResponseHeaderTemplate, {
      method: mcpProbeResult.method,
      status: mcpProbeResult.status
    });
    return `${header}\n${mcpProbeResult.body}`;
  });

  let cards = $state<KanbanCardData[]>([]);
  let counts = $state<Partial<Record<KanbanColumnId, number>>>({});
  let kanbanError = $state<string | null>(null);
  let refreshing = $state(false);
  let refreshTick = $state(0);

  let createModalOpen = $state(false);
  let askModalOpen = $state(false);
  let askTargetCard = $state<KanbanCardData | null>(null);
  let logDrawerOpen = $state(false);
  let activeBlobId = $state('');
  let logSlice = $state<ArchivedLogSlice | null>(null);
  let logLoading = $state(false);
  let logError = $state<string | null>(null);

  const telemetry = $derived(healthz?.telemetry ?? {});
  const tracks = $derived(
    healthz?.tracks && healthz.tracks.length > 0 ? healthz.tracks : (telemetry.tracks ?? [])
  );

  function handleLocaleChange(next: string): void {
    locale = selectLocale(next);
  }

  function handleThemeChange(next: string): void {
    const state = selectThemePreference(next);
    themePreference = state.preference;
    highContrast = state.highContrast;
  }

  function handleHighContrastChange(next: boolean): void {
    const state = toggleHighContrast(themePreference, next);
    themePreference = state.preference;
    highContrast = state.highContrast;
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
    refreshTick += 1;
    await Promise.all([loadHealthz(), loadKanban(), loadModels()]);
    refreshing = false;
  }

  async function runKanbanMutation(
    action: () => Promise<unknown>,
    successTitle: string,
    errorTitle: string,
    variant: ToastMessage['variant'] = 'success'
  ): Promise<boolean> {
    try {
      await action();
      toastController.push({ title: successTitle, variant });
      await loadKanban();
      return true;
    } catch (err) {
      toastController.push({
        title: errorTitle,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
      return false;
    }
  }

  function handleCreateCard(payload: CreateKanbanCardPayload): Promise<boolean> {
    return runKanbanMutation(
      () => createKanbanCard(payload),
      catalog.toasts.cardCreated,
      catalog.toasts.createCardFailed
    );
  }

  async function handleMoveCard(cardId: string, target: KanbanColumnId): Promise<void> {
    await runKanbanMutation(
      () => transitionKanbanCard(cardId, { target_column: target }),
      formatMessage(catalog.toasts.movedCardTemplate, {
        target: formatKanbanColumn(locale, target)
      }),
      catalog.toasts.transitionFailed,
      'info'
    );
  }

  async function handleApproveGate(cardId: string): Promise<void> {
    await runKanbanMutation(
      () => transitionKanbanCard(cardId, { target_column: 'done', reason: 'Approved at Human Gate' }),
      catalog.toasts.approvedDone,
      catalog.toasts.approvalFailed
    );
  }

  async function handleRejectGate(cardId: string): Promise<void> {
    await runKanbanMutation(
      () =>
        transitionKanbanCard(cardId, {
          target_column: 'in_progress',
          reason: 'Returned from Human Gate'
        }),
      catalog.toasts.returnedInProgress,
      catalog.toasts.returnFailed,
      'warning'
    );
  }

  function openResolveAsk(card: KanbanCardData): void {
    askTargetCard = card;
    askModalOpen = true;
  }

  function handleResolveAskSubmit(cardId: string, payload: ResolveBlockPayload): Promise<boolean> {
    return runKanbanMutation(
      () => resolveKanbanBlock(cardId, payload),
      catalog.toasts.askResolved,
      catalog.toasts.askResolveFailed
    );
  }

  async function openBlobDrawer(blobId: string, startLine = 1, endLine = 200): Promise<void> {
    activeBlobId = blobId;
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
      mcpProbeResult = { kind: 'ok', method, status: res.status, body: res.body };
    } catch (err) {
      mcpProbeResult = {
        kind: 'error',
        error: err instanceof Error ? err.message : String(err)
      };
    }
  }

  onMount(() => {
    syncLocaleToDom(locale, false);
    const initial = loadSavedThemeState();
    themePreference = initial.preference;
    highContrast = initial.highContrast;
    void refreshAll();
  });
</script>

<AppSidebarShell title={catalog.shell.appTitle} labels={buildSidebarShellLabels(locale)}>
  {#snippet sidebar({ collapsed })}
    <nav class="space-y-1" aria-label={catalog.nav.sectionAriaLabel}>
      {#each navItems as item (item.id)}
        <button
          type="button"
          aria-label={item.label}
          title={collapsed ? item.label : undefined}
          aria-current={activeTab === item.id ? 'page' : undefined}
          onclick={() => (activeTab = item.id)}
          class={`flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-[0.8125rem] font-medium transition-colors cursor-pointer ${
            activeTab === item.id
              ? 'bg-base-900 text-base-0 dark:bg-base-0 dark:text-base-1000'
              : 'text-base-700 hover:bg-base-100 dark:text-base-300 dark:hover:bg-base-850'
          }`}
        >
          <span aria-hidden="true">{item.icon}</span>
          {#if !collapsed}<span>{item.label}</span>{/if}
        </button>
      {/each}
    </nav>
  {/snippet}

  {#snippet topbar()}
    <div class="flex items-center gap-2 min-w-0">
      <h1 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 truncate">
        {catalog.shell.consoleTitle}
      </h1>
      {#if healthz}
        <Badge variant="success">{catalog.shell.statusPrefix}: {healthz.status}</Badge>
      {:else if healthError}
        <Badge variant="error">{catalog.shell.offline}</Badge>
      {:else}
        <Badge variant="neutral">{catalog.shell.probing}</Badge>
      {/if}
      {#if healthz?.active_tier}
        <Badge variant="info" pill={false}>{formatActiveTier(locale, healthz.active_tier)}</Badge>
      {/if}
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <Button size="sm" variant="secondary" onclick={() => (logDrawerOpen = true)}>
        {catalog.shell.archivedLogs}
      </Button>

      <Select
        id="locale-select"
        compact
        ariaLabel={catalog.shell.languageAriaLabel}
        value={locale}
        onchange={handleLocaleChange}
        options={[
          { value: 'en', label: 'EN' },
          { value: 'zh-CN', label: '中文' }
        ]}
      />

      <Select
        compact
        ariaLabel={catalog.shell.themeAriaLabel}
        value={themePreference}
        onchange={handleThemeChange}
        options={[
          { value: 'light', label: catalog.themes.light },
          { value: 'dark', label: catalog.themes.dark },
          { value: 'oled-dark', label: catalog.themes.oledDark },
          { value: 'high-contrast', label: catalog.themes.highContrast }
        ]}
      />

      <div class="flex items-center gap-1.5 text-[0.75rem] text-base-600 dark:text-base-300">
        <span>{catalog.shell.highContrastShort}</span>
        <Switch
          label={catalog.shell.highContrastAriaLabel}
          checked={highContrast}
          onchange={handleHighContrastChange}
        />
      </div>

      <Button size="sm" variant="secondary" loading={refreshing} onclick={refreshAll}>
        {catalog.shell.refresh}
      </Button>
    </div>
  {/snippet}

  <div class="space-y-4">
    <TelemetryGrid {telemetry} activeTier={healthz?.active_tier} {locale} />

    {#if activeTab === 'kanban'}
      <KanbanTab
        {cards}
        {counts}
        bind:showDone
        {kanbanError}
        {locale}
        oncreatecard={() => (createModalOpen = true)}
        onmove={handleMoveCard}
        onresolveask={openResolveAsk}
        onapprove={handleApproveGate}
        onreject={handleRejectGate}
        oninspectblob={(blobId) => void openBlobDrawer(blobId)}
      />
    {:else if activeTab === 'tracks'}
      <TracksTab {tracks} {healthz} {healthError} {locale} />
    {:else if activeTab === 'models'}
      <ModelsMcpTab
        {models}
        {mcpOutput}
        {locale}
        onreloadmodels={loadModels}
        onprobemcp={runMcpProbe}
      />
    {:else if activeTab === 'memory'}
      <MemoryBlackboardTab
        {refreshTick}
        {locale}
        ontoast={(msg) => toastController.push(msg)}
      />
    {:else if activeTab === 'bots'}
      <ScavengerBotsTab
        {refreshTick}
        {locale}
        ontoast={(msg) => toastController.push(msg)}
      />
    {:else if activeTab === 'governance'}
      <GovernanceBenchTab
        {refreshTick}
        {locale}
        ontoast={(msg) => toastController.push(msg)}
      />
    {/if}
  </div>
</AppSidebarShell>

<CardDialogs
  bind:createModalOpen
  bind:askModalOpen
  bind:askTargetCard
  bind:logDrawerOpen
  bind:activeBlobId
  {logSlice}
  {logLoading}
  {logError}
  {locale}
  oncreatecard={handleCreateCard}
  onresolveask={handleResolveAskSubmit}
  onopenblob={openBlobDrawer}
  onfetchblobslice={loadBlobSlice}
/>

<Toaster
  {toasts}
  labels={buildToasterLabels(locale)}
  ondismiss={(id) => toastController.dismiss(id)}
/>
