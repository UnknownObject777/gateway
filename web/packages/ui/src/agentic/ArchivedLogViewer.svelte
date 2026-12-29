<script lang="ts">
  import type { ArchivedLogSlice } from '../types.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';
  import Input from '../primitives/Input.svelte';

  export interface ArchivedLogViewerProps {
    slice: ArchivedLogSlice | null;
    loading?: boolean;
    error?: string | null;
    pageSize?: number;
    class?: string;
    onpage?: (startLine: number, endLine: number) => void;
  }

  let {
    slice,
    loading = false,
    error = null,
    pageSize = 200,
    class: className = '',
    onpage
  }: ArchivedLogViewerProps = $props();

  let jumpStart = $state('1');
  let jumpEnd = $state('200');

  $effect(() => {
    if (slice) {
      jumpStart = String(slice.start_line);
      jumpEnd = String(slice.end_line);
    }
  });

  const canPrev = $derived(Boolean(slice && slice.start_line > 1));
  const canNext = $derived(Boolean(slice && slice.end_line < slice.total_lines));

  function handlePrev(): void {
    if (!slice || !onpage) return;
    const nextStart = Math.max(1, slice.start_line - pageSize);
    const nextEnd = Math.min(slice.total_lines, nextStart + pageSize - 1);
    onpage(nextStart, nextEnd);
  }

  function handleNext(): void {
    if (!slice || !onpage) return;
    const nextStart = Math.min(slice.total_lines, slice.end_line + 1);
    const nextEnd = Math.min(slice.total_lines, nextStart + pageSize - 1);
    onpage(nextStart, nextEnd);
  }

  function handleJump(event: SubmitEvent): void {
    event.preventDefault();
    if (!onpage) return;
    const parsedStart = Math.max(1, Number.parseInt(jumpStart, 10) || 1);
    const parsedEnd = Math.max(parsedStart, Number.parseInt(jumpEnd, 10) || parsedStart + pageSize - 1);
    onpage(parsedStart, parsedEnd);
  }
</script>

<div class={`space-y-3 ${className}`}>
  {#if slice}
    <div class="flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-base-100 bg-base-50/70 px-3 py-2 dark:border-base-850 dark:bg-base-950">
      <div class="flex flex-wrap items-center gap-2 text-[0.75rem]">
        <Badge variant="info" pill={false}>{slice.blob_id}</Badge>
        <span class="font-mono text-base-600 dark:text-base-300">
          lines {slice.start_line}–{slice.end_line} / {slice.total_lines}
        </span>
        <span class="font-mono text-base-400">
          ({slice.total_bytes.toLocaleString()} bytes)
        </span>
      </div>

      <div class="flex items-center gap-1.5">
        <Button size="sm" variant="secondary" disabled={!canPrev || loading} onclick={handlePrev}>
          Prev {pageSize}
        </Button>
        <Button size="sm" variant="secondary" disabled={!canNext || loading} onclick={handleNext}>
          Next {pageSize}
        </Button>
      </div>
    </div>
  {/if}

  {#if onpage}
    <form class="flex flex-wrap items-end gap-2" onsubmit={handleJump}>
      <label class="flex flex-col gap-1 text-[0.75rem] text-base-500">
        <span>Start line</span>
        <Input compact type="number" min="1" bind:value={jumpStart} class="w-24 font-mono" aria-label="Start line" />
      </label>
      <label class="flex flex-col gap-1 text-[0.75rem] text-base-500">
        <span>End line</span>
        <Input compact type="number" min="1" bind:value={jumpEnd} class="w-24 font-mono" aria-label="End line" />
      </label>
      <Button size="sm" type="submit" variant="primary" {loading}>Load Range</Button>
    </form>
  {/if}

  {#if error}
    <div
      role="alert"
      class="rounded-xl border border-red-500/30 bg-red-500/10 px-3 py-2 text-[0.8125rem] text-red-700 dark:text-red-200"
    >
      {error}
    </div>
  {:else if loading}
    <div class="rounded-2xl border border-base-100 bg-base-50 p-4 text-[0.8125rem] dark:border-base-850 dark:bg-base-950">
      <span class="shimmer">Loading archived log slice…</span>
    </div>
  {:else if slice}
    <div class="rounded-2xl border border-base-200 bg-base-50/40 dark:border-base-850 dark:bg-base-950 overflow-hidden">
      <div class="max-h-[60vh] overflow-auto font-mono text-[0.75rem] leading-5 scrollbar-hidden">
        {#each slice.lines as line, idx (`${slice.start_line + idx}`)}
          <div class="flex border-b border-base-100/60 dark:border-base-850/40 hover:bg-base-100/40 dark:hover:bg-base-850/40">
            <span class="w-14 shrink-0 select-none border-r border-base-100 px-2 py-0.5 text-right text-base-400 dark:border-base-850 dark:text-base-500">
              {slice.start_line + idx}
            </span>
            <span class="whitespace-pre-wrap break-all px-3 py-0.5 text-base-800 dark:text-base-100">
              {line}
            </span>
          </div>
        {/each}
      </div>
    </div>
  {:else}
    <div class="rounded-2xl border border-dashed border-base-200 p-4 text-[0.8125rem] text-base-500 dark:border-base-850">
      Select or enter a <code class="font-mono">blob_id</code> to inspect archived tool output.
    </div>
  {/if}
</div>
