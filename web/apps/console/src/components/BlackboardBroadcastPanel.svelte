<script lang="ts">
  import type { ProjectClassification } from '@gateway/ui';
  import { Badge, Button, Input, Select, Textarea } from '@gateway/ui/primitives';
  import { Collapsible } from '@gateway/ui/layout';
  import type { BlackboardEntry, CreateBlackboardPayload } from '../lib/api.js';

  interface Props {
    entries: BlackboardEntry[];
    onpost: (payload: CreateBlackboardPayload) => Promise<boolean>;
  }

  let { entries, onpost }: Props = $props();

  let broadcastOpen = $state(true);
  let bbWorktreeId = $state('');
  let bbSummary = $state('');
  let bbClassification = $state<ProjectClassification>('internal_L2');
  let bbAffectedPaths = $state('');
  let bbSubmitting = $state(false);

  function classificationVariant(cls: ProjectClassification): 'info' | 'warning' | 'error' {
    if (cls === 'secret_L3') return 'error';
    if (cls === 'internal_L2') return 'warning';
    return 'info';
  }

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

<Collapsible bind:open={broadcastOpen} title="Post Blackboard Broadcast">
  <form class="space-y-2.5" onsubmit={handlePostBlackboard}>
    <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
      <Input
        compact
        aria-label="Worktree ID"
        bind:value={bbWorktreeId}
        placeholder="Worktree ID (e.g., wt-m3-t4)"
        required
      />
      <Select
        compact
        ariaLabel="Broadcast Classification"
        bind:value={bbClassification}
        options={[
          { value: 'public_L1', label: 'public_L1' },
          { value: 'internal_L2', label: 'internal_L2' },
          { value: 'secret_L3', label: 'secret_L3' }
        ]}
      />
    </div>
    <Textarea
      rows={2}
      aria-label="Broadcast Summary"
      bind:value={bbSummary}
      placeholder="Interface change summary for sibling worktrees"
      required
    />
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex-1 min-w-[12rem]">
        <Input
          compact
          aria-label="Affected Paths"
          bind:value={bbAffectedPaths}
          placeholder="Affected paths (comma-separated)"
        />
      </div>
      <Button size="sm" type="submit" variant="primary" loading={bbSubmitting}>
        Post Broadcast
      </Button>
    </div>
  </form>
</Collapsible>

<div class="lg:col-span-2 rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
  <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
    Active Blackboard Broadcasts
  </h2>
  {#if entries.length === 0}
    <p class="text-[0.8125rem] text-base-500 m-0 py-1">No active Blackboard broadcasts.</p>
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
                {entry.classification}
              </Badge>
              <Badge variant="neutral" pill={false}>batch: {entry.batch_id}</Badge>
            </div>
          </div>
          <p class="mt-1 text-base-700 dark:text-base-200 m-0">{entry.summary}</p>
          {#if entry.affected_paths.length > 0}
            <div class="mt-1.5 font-mono text-[0.75rem] text-base-500">
              paths: {entry.affected_paths.join(', ')}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>
