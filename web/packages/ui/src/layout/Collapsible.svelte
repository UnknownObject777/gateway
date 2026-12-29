<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface CollapsibleProps {
    open?: boolean;
    title: string;
    shimmer?: boolean;
    meta?: string;
    class?: string;
    headerExtra?: Snippet;
    children?: Snippet;
  }

  let {
    open = $bindable(false),
    title,
    shimmer = false,
    meta,
    class: className = '',
    headerExtra,
    children
  }: CollapsibleProps = $props();

  const panelId = `gw-collapsible-${Math.random().toString(36).slice(2, 9)}`;
</script>

<div class={`rounded-2xl border border-base-100 bg-base-50/60 dark:border-base-850 dark:bg-base-950/60 ${className}`}>
  <div class="flex items-center justify-between gap-2 px-3 py-2">
    <button
      type="button"
      aria-expanded={open}
      aria-controls={panelId}
      onclick={() => (open = !open)}
      class="flex flex-1 items-center gap-2 text-left text-[0.9375rem] font-medium text-base-500 hover:text-base-900 dark:text-base-400 dark:hover:text-base-100 transition-colors cursor-pointer"
    >
      <span class={`inline-block text-[0.75rem] transition-transform ${open ? 'rotate-90' : ''}`}>▸</span>
      <span class={shimmer ? 'shimmer' : ''}>{title}</span>
      {#if meta}
        <span class="ml-auto font-mono text-[0.75rem] text-base-400 dark:text-base-500">{meta}</span>
      {/if}
    </button>
    {#if headerExtra}
      <div class="shrink-0">
        {@render headerExtra()}
      </div>
    {/if}
  </div>

  {#if open}
    <div id={panelId} class="border-t border-base-100 px-3 py-2.5 dark:border-base-850">
      {#if children}
        {@render children()}
      {/if}
    </div>
  {/if}
</div>
