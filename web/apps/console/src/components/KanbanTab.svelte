<script lang="ts">
  import type { KanbanCardData, KanbanColumnId } from '@gateway/ui';
  import { Switch } from '@gateway/ui/primitives';
  import { KanbanBoard } from '@gateway/ui/agentic';

  interface Props {
    cards: KanbanCardData[];
    counts: Partial<Record<KanbanColumnId, number>>;
    showDone: boolean;
    kanbanError: string | null;
    oncreatecard: () => void;
    onmove: (cardId: string, target: KanbanColumnId) => void;
    onresolveask: (card: KanbanCardData) => void;
    onapprove: (cardId: string) => void;
    onreject: (cardId: string) => void;
    oninspectblob: (blobId: string) => void;
  }

  let {
    cards,
    counts,
    showDone = $bindable(false),
    kanbanError,
    oncreatecard,
    onmove,
    onresolveask,
    onapprove,
    onreject,
    oninspectblob
  }: Props = $props();
</script>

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
    {oncreatecard}
    {onmove}
    {onresolveask}
    {onapprove}
    {onreject}
    {oninspectblob}
  />
</section>
