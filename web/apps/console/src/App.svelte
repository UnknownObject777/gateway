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
  import CardDialogs from './components/CardDialogs.svelte';
  import GovernanceBenchTab from './components/GovernanceBenchTab.svelte';
  import KanbanTab from './components/KanbanTab.svelte';
  import MemoryBlackboardTab from './components/MemoryBlackboardTab.svelte';
  import ModelsMcpTab from './components/ModelsMcpTab.svelte';
  import ScavengerBotsTab from './components/ScavengerBotsTab.svelte';
  import TelemetryGrid from './components/TelemetryGrid.svelte';
  import TracksTab from './components/TracksTab.svelte';

  type ConsoleTab = 'kanban' | 'tracks' | 'models' | 'memory' | 'bots' | 'governance';

  const navItems: ReadonlyArray<{ id: ConsoleTab; label: string; icon: string }> = [
    { id: 'kanban', label: 'Thin Kanban', icon: '▤' },
    { id: 'tracks', label: 'Compute Tracks', icon: '◎' },
    { id: 'models', label: 'Models & MCP', icon: '⌘' },
    { id: 'memory', label: 'Memory & Blackboard', icon: '◈' },
    { id: 'bots', label: 'Scavenger Bots', icon: '⚙' },
    { id: 'governance', label: 'Governance & Bench', icon: '⛨' }
  ];

  const toastController = createToastController();
  let toasts = $state<ToastMessage[]>([]);
  $effect(() => toastController.subscribe((items) => (toasts = items)));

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
    return runKanbanMutation(() => createKanbanCard(payload), 'Card created', 'Failed to create card');
  }

  async function handleMoveCard(cardId: string, target: KanbanColumnId): Promise<void> {
    await runKanbanMutation(
      () => transitionKanbanCard(cardId, { target_column: target }),
      `Moved card to ${target}`,
      'Transition failed',
      'info'
    );
  }

  async function handleApproveGate(cardId: string): Promise<void> {
    await runKanbanMutation(
      () => transitionKanbanCard(cardId, { target_column: 'done', reason: 'Approved at Human Gate' }),
      'Card approved -> Done (lease revoked)',
      'Approval failed'
    );
  }

  async function handleRejectGate(cardId: string): Promise<void> {
    await runKanbanMutation(
      () => transitionKanbanCard(cardId, { target_column: 'in_progress', reason: 'Returned from Human Gate' }),
      'Card returned to In Progress',
      'Return failed',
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
      'Ask blocker resolved',
      'Failed to resolve Ask blocker'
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
      mcpOutput = `POST /mcp (${method}) -> HTTP ${res.status}\n${res.body}`;
    } catch (err) {
      mcpOutput = `POST /mcp error: ${err instanceof Error ? err.message : String(err)}`;
    }
  }

  onMount(() => {
    const initial = loadSavedThemeState();
    themePreference = initial.preference;
    highContrast = initial.highContrast;
    void refreshAll();
  });
</script>

<AppSidebarShell title="Agentic AI Gateway">
  {#snippet sidebar({ collapsed })}
    <nav class="space-y-1" aria-label="Console sections">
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
      <Button size="sm" variant="secondary" onclick={() => (logDrawerOpen = true)}>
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
        <Switch label="High Contrast Mode" checked={highContrast} onchange={handleHighContrastChange} />
      </div>

      <Button size="sm" variant="secondary" loading={refreshing} onclick={refreshAll}>Refresh</Button>
    </div>
  {/snippet}

  <div class="space-y-4">
    <TelemetryGrid {telemetry} activeTier={healthz?.active_tier} />

    {#if activeTab === 'kanban'}
      <KanbanTab
        {cards}
        {counts}
        bind:showDone
        {kanbanError}
        oncreatecard={() => (createModalOpen = true)}
        onmove={handleMoveCard}
        onresolveask={openResolveAsk}
        onapprove={handleApproveGate}
        onreject={handleRejectGate}
        oninspectblob={(blobId) => void openBlobDrawer(blobId)}
      />
    {:else if activeTab === 'tracks'}
      <TracksTab {tracks} {healthz} {healthError} />
    {:else if activeTab === 'models'}
      <ModelsMcpTab {models} {mcpOutput} onreloadmodels={loadModels} onprobemcp={runMcpProbe} />
    {:else if activeTab === 'memory'}
      <MemoryBlackboardTab {refreshTick} ontoast={(msg) => toastController.push(msg)} />
    {:else if activeTab === 'bots'}
      <ScavengerBotsTab {refreshTick} ontoast={(msg) => toastController.push(msg)} />
    {:else if activeTab === 'governance'}
      <GovernanceBenchTab {refreshTick} ontoast={(msg) => toastController.push(msg)} />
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
  oncreatecard={handleCreateCard}
  onresolveask={handleResolveAskSubmit}
  onopenblob={openBlobDrawer}
  onfetchblobslice={loadBlobSlice}
/>

<Toaster {toasts} ondismiss={(id) => toastController.dismiss(id)} />
