<script lang="ts">
  import type { KanbanCardData, KanbanColumnId } from '@gateway/ui';
  import { Switch } from '@gateway/ui/primitives';
  import { KanbanBoard } from '@gateway/ui/agentic';
  import {
    buildKanbanBoardLabels,
    formatMessage,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';

  interface Props {
    cards: KanbanCardData[];
    counts: Partial<Record<KanbanColumnId, number>>;
    showDone: boolean;
    kanbanError: string | null;
    locale?: ConsoleLocale;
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
    locale = 'en',
    oncreatecard,
    onmove,
    onresolveask,
    onapprove,
    onreject,
    oninspectblob
  }: Props = $props();

  const catalog = $derived(getCatalog(locale));
  const boardLabels = $derived(buildKanbanBoardLabels(locale));
</script>

<section class="space-y-3" aria-label={catalog.kanban.sectionAriaLabel}>
  <div class="flex flex-wrap items-center justify-between gap-2">
    <div>
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {catalog.kanban.workspaceTitle}
      </h2>
      <p class="text-[0.75rem] text-base-500 m-0">
        {catalog.kanban.workspaceSubtitle}
      </p>
    </div>
    <div class="flex items-center gap-3">
      <label class="flex items-center gap-2 text-[0.8125rem] text-base-700 dark:text-base-300">
        <span>{catalog.kanban.showDone}</span>
        <Switch bind:checked={showDone} label={catalog.kanban.showDoneAriaLabel} />
      </label>
    </div>
  </div>

  {#if kanbanError}
    <div
      role="alert"
      class="rounded-2xl border border-red-500/30 bg-red-500/10 px-4 py-2.5 text-[0.8125rem] text-red-700 dark:text-red-200"
    >
      {formatMessage(catalog.kanban.endpointUnavailableTemplate, { error: kanbanError })}
    </div>
  {/if}

  <KanbanBoard
    {cards}
    {counts}
    {showDone}
    labels={boardLabels}
    {oncreatecard}
    {onmove}
    {onresolveask}
    {onapprove}
    {onreject}
    {oninspectblob}
  />
</section>
