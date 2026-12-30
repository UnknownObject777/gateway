<script lang="ts">
  import type { ProjectClassification, ToastMessage } from '@gateway/ui';
  import { Badge, Button, Input, Select, Textarea } from '@gateway/ui/primitives';
  import { Collapsible } from '@gateway/ui/layout';
  import {
    createMemoryEntry,
    fetchBlackboardEntries,
    fetchMemoryEntries,
    postBlackboardEntry,
    type BlackboardEntry,
    type CreateBlackboardPayload,
    type MemoryKind,
    type MemoryStats,
    type ScoredMemoryEntry
  } from '../lib/api.js';
  import {
    formatMessage,
    formatProjectClassification,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';
  import {
    buildClassificationFilterOptions,
    buildClassificationOptions,
    classificationVariant
  } from '../lib/m3-ui-helpers.js';
  import BlackboardBroadcastPanel from './BlackboardBroadcastPanel.svelte';

  interface Props {
    refreshTick?: number;
    locale?: ConsoleLocale;
    ontoast?: (toast: Omit<ToastMessage, 'id'>) => void;
  }

  let { refreshTick = 0, locale = 'en', ontoast }: Props = $props();
  const t = $derived(getCatalog(locale).m3.memory);
  const classificationOptions = $derived(buildClassificationOptions(locale));
  const classificationFilterOptions = $derived(buildClassificationFilterOptions(locale));
  const kindOptions = $derived([
    { value: '', label: t.allKinds },
    { value: 'pitfall', label: 'pitfall' },
    { value: 'dicl_exemplar', label: 'dicl_exemplar' },
    { value: 'tutor_profile', label: 'tutor_profile' }
  ]);

  let entries = $state<ScoredMemoryEntry[]>([]);
  let stats = $state<MemoryStats>({
    total_memories: 0,
    active_memories: 0,
    stale_memories: 0,
    active_blackboard_entries: 0,
    archived_blackboard_entries: 0
  });
  let blackboard = $state<BlackboardEntry[]>([]);
  let loading = $state(false);
  let loadError = $state<string | null>(null);

  let searchQuery = $state('');
  let filterClassification = $state<ProjectClassification | ''>('');
  let filterKind = $state<MemoryKind | ''>('');

  let recordOpen = $state(true);
  let memTitle = $state('');
  let memTrigger = $state('');
  let memFix = $state('');
  let memKind = $state<MemoryKind>('pitfall');
  let memClassification = $state<ProjectClassification>('internal_L2');
  let memSubmitting = $state(false);

  async function loadMemoryAndBlackboard(): Promise<void> {
    loading = true;
    loadError = null;
    try {
      const [memRes, bbRes] = await Promise.all([
        fetchMemoryEntries({
          q: searchQuery,
          classification: filterClassification,
          kind: filterKind
        }),
        fetchBlackboardEntries({ classification: filterClassification })
      ]);
      entries = Array.isArray(memRes.entries) ? memRes.entries : [];
      if (memRes.stats) stats = memRes.stats;
      blackboard = Array.isArray(bbRes.entries) ? bbRes.entries : [];
    } catch (err) {
      loadError = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  let lastTick = -1;
  $effect(() => {
    const tick = refreshTick;
    if (tick !== lastTick) {
      lastTick = tick;
      void loadMemoryAndBlackboard();
    }
  });

  async function handleSearchSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    await loadMemoryAndBlackboard();
  }

  async function handleResetFilters(): Promise<void> {
    searchQuery = '';
    filterClassification = '';
    filterKind = '';
    await loadMemoryAndBlackboard();
  }

  async function handleRecordMemory(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!memTitle.trim() || !memFix.trim()) return;
    memSubmitting = true;
    try {
      await createMemoryEntry({
        title: memTitle.trim(),
        trigger_condition: memTrigger.trim(),
        recommended_fix: memFix.trim(),
        kind: memKind,
        classification: memClassification
      });
      memTitle = '';
      memTrigger = '';
      memFix = '';
      ontoast?.({ title: t.recordedToast, variant: 'success' });
      await loadMemoryAndBlackboard();
    } catch (err) {
      ontoast?.({
        title: t.recordFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    } finally {
      memSubmitting = false;
    }
  }

  async function handlePostBlackboard(payload: CreateBlackboardPayload): Promise<boolean> {
    try {
      await postBlackboardEntry(payload);
      ontoast?.({ title: t.broadcastPostedToast, variant: 'success' });
      await loadMemoryAndBlackboard();
      return true;
    } catch (err) {
      ontoast?.({
        title: t.broadcastFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
      return false;
    }
  }
</script>

<section class="space-y-4" aria-label={t.sectionAriaLabel}>
  <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
    <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
      <div class="text-[0.75rem] text-base-500">{t.activeMemories}</div>
      <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">{stats.active_memories}</div>
      <div class="mt-0.5 text-[0.75rem] text-base-500">
        {formatMessage(t.totalTemplate, { count: stats.total_memories })}
      </div>
    </div>

    <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
      <div class="text-[0.75rem] text-base-500">{t.staleMemories}</div>
      <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">{stats.stale_memories}</div>
      <div class="mt-0.5 text-[0.75rem] text-base-500">{t.staleSubtitle}</div>
    </div>

    <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
      <div class="text-[0.75rem] text-base-500">{t.activeBlackboard}</div>
      <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">{stats.active_blackboard_entries}</div>
      <div class="mt-0.5 text-[0.75rem] text-base-500">{t.activeBlackboardSubtitle}</div>
    </div>

    <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
      <div class="text-[0.75rem] text-base-500">{t.archivedBlackboard}</div>
      <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">{stats.archived_blackboard_entries}</div>
      <div class="mt-0.5 text-[0.75rem] text-base-500">{t.archivedBlackboardSubtitle}</div>
    </div>
  </div>

  {#if loadError}
    <div
      role="alert"
      class="rounded-2xl border border-red-500/30 bg-red-500/10 p-3 text-[0.8125rem] text-red-700 dark:text-red-200"
    >
      {loadError}
    </div>
  {/if}

  <div class="grid grid-cols-1 lg:grid-cols-2 gap-4 items-start">
    <div class="space-y-4">
      <Collapsible bind:open={recordOpen} title={t.recordCollapsibleTitle}>
        <form class="space-y-2.5" onsubmit={handleRecordMemory}>
          <Input
            compact
            aria-label={t.titleAriaLabel}
            bind:value={memTitle}
            placeholder={t.titlePlaceholder}
            required
          />
          <Input
            compact
            aria-label={t.triggerAriaLabel}
            bind:value={memTrigger}
            placeholder={t.triggerPlaceholder}
          />
          <Textarea
            rows={2}
            aria-label={t.fixAriaLabel}
            bind:value={memFix}
            placeholder={t.fixPlaceholder}
            required
          />
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex flex-wrap items-center gap-2">
              <Select
                compact
                ariaLabel={t.kindAriaLabel}
                bind:value={memKind}
                options={[
                  { value: 'pitfall', label: 'pitfall' },
                  { value: 'dicl_exemplar', label: 'dicl_exemplar' },
                  { value: 'tutor_profile', label: 'tutor_profile' }
                ]}
              />
              <Select
                compact
                ariaLabel={t.classificationAriaLabel}
                bind:value={memClassification}
                options={classificationOptions}
              />
            </div>
            <Button size="sm" type="submit" variant="primary" loading={memSubmitting}>
              {t.recordButton}
            </Button>
          </div>
        </form>
      </Collapsible>

      <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
            {t.entriesHeading}
          </h2>
          <form class="flex flex-wrap items-center gap-2" onsubmit={handleSearchSubmit}>
            <div class="w-40">
              <Input
                compact
                aria-label={t.searchAriaLabel}
                bind:value={searchQuery}
                placeholder={t.searchPlaceholder}
              />
            </div>
            <Select
              compact
              ariaLabel={t.filterClassificationAriaLabel}
              bind:value={filterClassification}
              options={classificationFilterOptions}
            />
            <Select
              compact
              ariaLabel={t.filterKindAriaLabel}
              bind:value={filterKind}
              options={kindOptions}
            />
            <Button size="sm" type="submit" variant="secondary" loading={loading}>
              {t.searchButton}
            </Button>
            <Button size="sm" type="button" variant="ghost" onclick={handleResetFilters}>
              {t.resetButton}
            </Button>
          </form>
        </div>

        {#if entries.length === 0}
          <p class="text-[0.8125rem] text-base-500 m-0 py-2">{t.emptyEntries}</p>
        {:else}
          <div class="space-y-2.5">
            {#each entries as item (item.record.id)}
              <article class="rounded-2xl border border-base-100 bg-base-50/50 p-3.5 space-y-1.5 dark:border-base-850 dark:bg-base-950/60">
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <h3 class="text-[0.875rem] font-medium text-base-950 dark:text-base-0 m-0">
                    {item.record.title}
                  </h3>
                  <div class="flex flex-wrap items-center gap-1.5">
                    <Badge variant={classificationVariant(item.record.classification)} pill={false}>
                      {formatProjectClassification(locale, item.record.classification)}
                    </Badge>
                    <Badge variant="neutral" pill={false}>{item.record.kind}</Badge>
                    <Badge variant="info">
                      {formatMessage(t.scoreTemplate, { score: item.score.toFixed(2) })}
                    </Badge>
                    {#if item.record.stale}
                      <Badge variant="warning">{t.staleBadge}</Badge>
                    {/if}
                  </div>
                </div>
                {#if item.record.trigger_condition}
                  <p class="text-[0.8125rem] text-base-600 dark:text-base-300 m-0">
                    <span class="font-medium text-base-800 dark:text-base-200">{t.triggerPrefix}</span>
                    {item.record.trigger_condition}
                  </p>
                {/if}
                <p class="text-[0.8125rem] text-base-700 dark:text-base-200 m-0">
                  <span class="font-medium text-base-900 dark:text-base-0">{t.fixPrefix}</span>
                  {item.record.recommended_fix}
                </p>
              </article>
            {/each}
          </div>
        {/if}
      </div>
    </div>

    <BlackboardBroadcastPanel entries={blackboard} {locale} onpost={handlePostBlackboard} />
  </div>
</section>
