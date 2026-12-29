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
  import KanbanTab from './components/KanbanTab.svelte';
  import ModelsMcpTab from './components/ModelsMcpTab.svelte';
  import TelemetryGrid from './components/TelemetryGrid.svelte';
  import TracksTab from './components/TracksTab.svelte';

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

  // Dialog & Drawer coordination state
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
    healthz?.tracks && healthz.tracks.length > 0
      ? healthz.tracks
      : (telemetry.tracks ?? [])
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
    await Promise.all([loadHealthz(), loadKanban(), loadModels()]);
    refreshing = false;
  }

  async function handleCreateCard(payload: CreateKanbanCardPayload): Promise<boolean> {
    try {
      await createKanbanCard(payload);
      toastController.push({ title: 'Card created', variant: 'success' });
      await loadKanban();
      return true;
    } catch (err) {
      toastController.push({
        title: 'Failed to create card',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
      return false;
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
    askModalOpen = true;
  }

  async function handleResolveAskSubmit(
    cardId: string,
    payload: ResolveBlockPayload
  ): Promise<boolean> {
    try {
      await resolveKanbanBlock(cardId, payload);
      toastController.push({ title: 'Ask blocker resolved', variant: 'success' });
      await loadKanban();
      return true;
    } catch (err) {
      toastController.push({
        title: 'Failed to resolve Ask blocker',
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
      return false;
    }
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
      <ModelsMcpTab
        {models}
        {mcpOutput}
        onreloadmodels={loadModels}
        onprobemcp={runMcpProbe}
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
  oncreatecard={handleCreateCard}
  onresolveask={handleResolveAskSubmit}
  onopenblob={openBlobDrawer}
  onfetchblobslice={loadBlobSlice}
/>

<Toaster {toasts} ondismiss={(id) => toastController.dismiss(id)} />
