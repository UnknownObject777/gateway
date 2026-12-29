<script lang="ts">
  import type { KanbanCardData, KanbanColumnId } from '../types.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';

  export interface KanbanCardProps {
    card: KanbanCardData;
    nowMs?: number;
    class?: string;
    onmove?: (cardId: string, target: KanbanColumnId) => void;
    onresolveask?: (card: KanbanCardData) => void;
    onapprove?: (cardId: string) => void;
    onreject?: (cardId: string) => void;
    oninspectblob?: (blobId: string) => void;
  }

  let {
    card,
    nowMs = Date.now(),
    class: className = '',
    onmove,
    onresolveask,
    onapprove,
    onreject,
    oninspectblob
  }: KanbanCardProps = $props();

  const classificationVariant = $derived.by(() => {
    switch (card.classification) {
      case 'public_L1':
        return 'success' as const;
      case 'internal_L2':
        return 'info' as const;
      case 'secret_L3':
        return 'error' as const;
    }
  });

  const isLeaseActive = $derived(
    Boolean(
      card.has_active_lease ??
        card.lease_active ??
        (card.lease_expires_at_ms &&
          !card.lease_revoked_at_ms &&
          card.lease_expires_at_ms > nowMs &&
          card.column_state !== 'done')
    )
  );

  const leaseRemainingLabel = $derived.by(() => {
    if (!isLeaseActive || !card.lease_expires_at_ms) return 'active';
    const sec = Math.max(0, Math.floor((card.lease_expires_at_ms - nowMs) / 1000));
    const min = Math.floor(sec / 60);
    const remSec = sec % 60;
    return min > 0 ? `${min}m ${remSec}s` : `${remSec}s`;
  });
</script>

<article
  data-card-id={card.id}
  class={`group rounded-2xl border border-base-100 bg-base-0 p-3 shadow-xs transition-colors hover:border-base-200 dark:border-base-850 dark:bg-base-900 dark:hover:border-base-700 ${className}`}
>
  <div class="flex items-start justify-between gap-2">
    <h3 class="text-[0.875rem] font-medium text-base-950 dark:text-base-0 m-0 leading-snug">
      {card.title}
    </h3>
    <span class="shrink-0 font-mono text-[0.6875rem] text-base-400">
      {card.id.slice(0, 8)}
    </span>
  </div>

  {#if card.description}
    <p class="mt-1.5 text-[0.78125rem] text-base-600 dark:text-base-300 m-0 line-clamp-3">
      {card.description}
    </p>
  {/if}

  <div class="mt-2.5 flex flex-wrap items-center gap-1.5">
    <Badge variant="neutral" pill={false}>{card.scene}</Badge>
    <Badge variant={classificationVariant} pill={false}>{card.classification}</Badge>
    {#if card.origin_model_family}
      <Badge variant="neutral" size="sm">origin:{card.origin_model_family}</Badge>
    {/if}
    {#if card.review_rejections > 0}
      <Badge variant="warning" size="sm">
        rejects {card.review_rejections}/{card.max_review_rejections}
      </Badge>
    {/if}
    {#if card.is_unblocked === false && card.column_state === 'ready'}
      <Badge variant="warning" size="sm">blocked by deps</Badge>
    {/if}
  </div>

  {#if isLeaseActive}
    <div
      data-testid="card-lease-badge"
      class="mt-2 flex items-center justify-between gap-2 rounded-xl border border-blue-500/25 bg-blue-500/10 px-2.5 py-1.5 text-[0.75rem]"
    >
      <div class="min-w-0 truncate font-mono text-blue-700 dark:text-blue-200">
        Lease: {card.lease_worktree_id ?? 'worktree'}
      </div>
      <span class="shrink-0 font-mono text-[0.6875rem] text-blue-700 dark:text-blue-200">
        {leaseRemainingLabel}
      </span>
    </div>
  {/if}

  {#if card.depends_on.length > 0}
    <div class="mt-2 flex flex-wrap items-center gap-1 text-[0.6875rem] text-base-500">
      <span>deps:</span>
      {#each card.depends_on as depId (depId)}
        <span class="rounded-md bg-base-100 px-1.5 py-0.5 font-mono text-base-700 dark:bg-base-850 dark:text-base-300">
          {depId.slice(0, 8)}
        </span>
      {/each}
    </div>
  {/if}

  {#if card.ask_blocker}
    <div class="mt-2.5 rounded-xl border border-amber-500/30 bg-amber-500/10 p-2.5 text-[0.75rem]">
      <div class="font-medium text-amber-800 dark:text-amber-200">Ask Blocker</div>
      <p class="mt-1 text-base-800 dark:text-base-200 m-0">{card.ask_blocker.question}</p>
      {#if onresolveask}
        <div class="mt-2">
          <Button size="sm" variant="primary" onclick={() => onresolveask(card)}>
            Resolve Ask
          </Button>
        </div>
      {/if}
    </div>
  {/if}

  {#if card.archived_blob_ids && card.archived_blob_ids.length > 0 && oninspectblob}
    <div class="mt-2 flex flex-wrap gap-1.5">
      {#each card.archived_blob_ids as blobId (blobId)}
        <Button size="sm" variant="secondary" onclick={() => oninspectblob(blobId)}>
          Log {blobId.slice(0, 12)}
        </Button>
      {/each}
    </div>
  {/if}

  {#if card.column_state === 'human_gate'}
    <div class="mt-2.5 flex flex-wrap items-center gap-1.5 pt-2 border-t border-base-100 dark:border-base-850">
      {#if onapprove}
        <Button size="sm" variant="primary" onclick={() => onapprove(card.id)}>
          Approve -&gt; Done
        </Button>
      {/if}
      {#if onreject}
        <Button size="sm" variant="danger" onclick={() => onreject(card.id)}>
          Return
        </Button>
      {/if}
    </div>
  {:else if onmove && card.column_state !== 'done'}
    <div class="mt-2.5 flex flex-wrap items-center gap-1.5 pt-2 border-t border-base-100 dark:border-base-850">
      {#if card.column_state === 'backlog_ask' && !card.ask_blocker}
        <Button size="sm" variant="secondary" onclick={() => onmove(card.id, 'ready')}>
          Move to Ready
        </Button>
      {:else if card.column_state === 'ready'}
        <Button size="sm" variant="secondary" onclick={() => onmove(card.id, 'in_progress')}>
          Start
        </Button>
      {:else if card.column_state === 'in_progress'}
        <Button size="sm" variant="secondary" onclick={() => onmove(card.id, 'ai_review')}>
          Send to AI Review
        </Button>
      {:else if card.column_state === 'ai_review'}
        <Button size="sm" variant="secondary" onclick={() => onmove(card.id, 'human_gate')}>
          Send to Human Gate
        </Button>
      {/if}
    </div>
  {/if}
</article>
