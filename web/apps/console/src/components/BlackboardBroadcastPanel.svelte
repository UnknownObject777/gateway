<script lang="ts">
  import type { ProjectClassification } from '@gateway/ui';
  import { Badge, Button, Input, Select, Textarea } from '@gateway/ui/primitives';
  import { Collapsible } from '@gateway/ui/layout';
  import type { BlackboardEntry, CreateBlackboardPayload } from '../lib/api.js';
  import {
    formatMessage,
    formatProjectClassification,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';
  import { buildClassificationOptions, classificationVariant } from '../lib/m3-ui-helpers.js';

  interface Props {
    entries: BlackboardEntry[];
    locale?: ConsoleLocale;
    onpost: (payload: CreateBlackboardPayload) => Promise<boolean>;
  }

  let { entries, locale = 'en', onpost }: Props = $props();
  const t = $derived(getCatalog(locale).m3.blackboard);
  const classificationOptions = $derived(buildClassificationOptions(locale));

  let broadcastOpen = $state(true);
  let bbWorktreeId = $state('');
  let bbSummary = $state('');
  let bbClassification = $state<ProjectClassification>('internal_L2');
  let bbAffectedPaths = $state('');
  let bbSubmitting = $state(false);

  async function handlePostBlackboard(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!bbWorktreeId.trim() || !bbSummary.trim()) return;
    bbSubmitting = true;
    try {
      const affected = bbAffectedPaths
        .split(',')
        .map((p) => p.trim())
        .filter(Boolean);
      const ok = await onpost({
        worktree_id: bbWorktreeId.trim(),
        summary: bbSummary.trim(),
        classification: bbClassification,
        affected_paths: affected
      });
      if (ok) {
        bbWorktreeId = '';
        bbSummary = '';
        bbAffectedPaths = '';
      }
    } finally {
      bbSubmitting = false;
    }
  }
</script>

<div class="space-y-4">
  <Collapsible bind:open={broadcastOpen} title={t.postCollapsibleTitle}>
    <form class="space-y-2.5" onsubmit={handlePostBlackboard}>
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
        <Input
          compact
          aria-label={t.worktreeAriaLabel}
          bind:value={bbWorktreeId}
          placeholder={t.worktreePlaceholder}
          required
        />
        <Select
          compact
          ariaLabel={t.classificationAriaLabel}
          bind:value={bbClassification}
          options={classificationOptions}
        />
      </div>
      <Textarea
        rows={2}
        aria-label={t.summaryAriaLabel}
        bind:value={bbSummary}
        placeholder={t.summaryPlaceholder}
        required
      />
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="flex-1 min-w-[12rem]">
          <Input
            compact
            aria-label={t.pathsAriaLabel}
            bind:value={bbAffectedPaths}
            placeholder={t.pathsPlaceholder}
          />
        </div>
        <Button size="sm" type="submit" variant="primary" loading={bbSubmitting}>
          {t.postButton}
        </Button>
      </div>
    </form>
  </Collapsible>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
      {t.activeHeading}
    </h2>
    {#if entries.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0 py-1">{t.emptyEntries}</p>
    {:else}
      <div class="space-y-2">
        {#each entries as entry (entry.id)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 text-[0.8125rem] dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="font-mono font-medium text-base-900 dark:text-base-0">
                {entry.worktree_id}
                {#if entry.branch_name}
                  <span class="text-base-500">({entry.branch_name})</span>
                {/if}
              </span>
              <div class="flex items-center gap-1.5">
                <Badge variant={classificationVariant(entry.classification)} pill={false}>
                  {formatProjectClassification(locale, entry.classification)}
                </Badge>
                <Badge variant="neutral" pill={false}>
                  {formatMessage(t.batchTemplate, { id: entry.batch_id })}
                </Badge>
              </div>
            </div>
            <p class="mt-1 text-base-700 dark:text-base-200 m-0">{entry.summary}</p>
            {#if entry.affected_paths.length > 0}
              <div class="mt-1.5 font-mono text-[0.75rem] text-base-500">
                {formatMessage(t.pathsTemplate, { paths: entry.affected_paths.join(', ') })}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>
