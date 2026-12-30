<script lang="ts">
  import type { KanbanCardData, KanbanColumnId } from '../types.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_KANBAN_BOARD_LABELS,
    type KanbanBoardLabels
  } from '../labels.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';
  import KanbanCard from './KanbanCard.svelte';
  import { resolveKanbanColumns } from './kanban-columns.js';

  export interface KanbanBoardProps {
    cards: KanbanCardData[];
    counts?: Partial<Record<KanbanColumnId, number>>;
    showDone?: boolean;
    nowMs?: number;
    labels?: Partial<KanbanBoardLabels>;
    class?: string;
    oncreatecard?: () => void;
    onmove?: (cardId: string, target: KanbanColumnId) => void;
    onresolveask?: (card: KanbanCardData) => void;
    onapprove?: (cardId: string) => void;
    onreject?: (cardId: string) => void;
    oninspectblob?: (blobId: string) => void;
  }

  let {
    cards = [],
    counts,
    showDone = false,
    nowMs = Date.now(),
    labels,
    class: className = '',
    oncreatecard,
    onmove,
    onresolveask,
    onapprove,
    onreject,
    oninspectblob
  }: KanbanBoardProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_KANBAN_BOARD_LABELS, labels));
  const columns = $derived(resolveKanbanColumns(showDone, mergedLabels.columns));

  function cardsForColumn(colId: KanbanColumnId): KanbanCardData[] {
    return cards.filter((c) => c.column_state === colId);
  }
</script>

<div class={`space-y-3 ${className}`}>
  <div class="flex flex-wrap items-center justify-between gap-2">
    <div class="text-[0.8125rem] text-base-500 dark:text-base-400">
      {mergedLabels.formatSummary(columns.length, cards.length)}
    </div>
    {#if oncreatecard}
      <Button size="sm" variant="primary" onclick={oncreatecard}>
        {mergedLabels.newCardButton}
      </Button>
    {/if}
  </div>

  <div
    class={`grid gap-3 overflow-x-auto pb-2 ${
      showDone
        ? 'grid-cols-1 md:grid-cols-3 xl:grid-cols-6'
        : 'grid-cols-1 md:grid-cols-3 xl:grid-cols-5'
    }`}
  >
    {#each columns as col (col.id)}
      <section
        aria-label={col.label}
        data-kanban-column={col.id}
        class="flex min-h-[16rem] flex-col rounded-2xl border border-base-100 bg-base-50/70 p-3 dark:border-base-850 dark:bg-base-950/70"
      >
        <div class="flex items-center justify-between gap-2 pb-2.5 mb-2.5 border-b border-base-100 dark:border-base-850">
          <div>
            <h2 class="text-[0.875rem] font-medium text-base-950 dark:text-base-0 m-0">
              {col.label}
            </h2>
            <p class="text-[0.6875rem] text-base-500 dark:text-base-400 m-0">{col.subtitle}</p>
          </div>
          <Badge variant="neutral" size="sm">
            {counts?.[col.id] ?? cardsForColumn(col.id).length}
          </Badge>
        </div>

        <div class="flex flex-1 flex-col gap-2.5">
          {#if cardsForColumn(col.id).length === 0}
            <div class="flex flex-1 items-center justify-center rounded-xl border border-dashed border-base-200/80 p-4 text-center text-[0.75rem] text-base-400 dark:border-base-850 dark:text-base-500">
              {mergedLabels.emptyColumn}
            </div>
          {:else}
            {#each cardsForColumn(col.id) as card (card.id)}
              <KanbanCard
                {card}
                {nowMs}
                labels={mergedLabels.card}
                {onmove}
                {onresolveask}
                {onapprove}
                {onreject}
                {oninspectblob}
              />
            {/each}
          {/if}
        </div>
      </section>
    {/each}
  </div>
</div>
