<script lang="ts">
  import type { Snippet } from 'svelte';
  import { attachFocusTrap } from '../internal/focus-trap.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import { flyAndScale } from '../internal/transitions.js';
  import { DEFAULT_DRAWER_LABELS, type DrawerLabels } from '../labels.js';

  export interface DrawerProps {
    open?: boolean;
    title?: string;
    subtitle?: string;
    side?: 'right' | 'left';
    widthClass?: string;
    labels?: Partial<DrawerLabels>;
    onclose?: () => void;
    children?: Snippet;
    footer?: Snippet;
  }

  let {
    open = $bindable(false),
    title,
    subtitle,
    side = 'right',
    widthClass = 'max-w-2xl',
    labels,
    onclose,
    children,
    footer
  }: DrawerProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_DRAWER_LABELS, labels));

  const titleId = `gw-drawer-title-${Math.random().toString(36).slice(2, 9)}`;

  function close(): void {
    open = false;
    onclose?.();
  }

  function handleBackdropClick(event: MouseEvent): void {
    if (event.target === event.currentTarget) {
      close();
    }
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class={`fixed inset-0 z-50 flex bg-base-1000/45 dark:bg-base-1000/60 backdrop-blur-[2px] ${
      side === 'right' ? 'justify-end' : 'justify-start'
    }`}
    onclick={handleBackdropClick}
    onkeydown={() => {}}
  >
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? titleId : undefined}
      {@attach attachFocusTrap({ active: open, onEscape: close, restoreFocus: true })}
      transition:flyAndScale={{ x: side === 'right' ? 24 : -24, y: 0, start: 0.99, duration: 180 }}
      class={`h-full w-full ${widthClass} flex flex-col bg-base-0 text-base-900 border-base-200 dark:bg-base-900 dark:text-base-0 dark:border-base-850 shadow-2xl ${
        side === 'right' ? 'border-l' : 'border-r'
      }`}
    >
      <div class="flex items-start justify-between gap-3 px-5 py-4 border-b border-base-100 dark:border-base-850">
        <div class="min-w-0">
          {#if title}
            <h2 id={titleId} class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 truncate">
              {title}
            </h2>
          {/if}
          {#if subtitle}
            <p class="mt-0.5 text-[0.75rem] font-mono text-base-500 dark:text-base-400 m-0 truncate">
              {subtitle}
            </p>
          {/if}
        </div>
        <button
          type="button"
          aria-label={mergedLabels.closeAriaLabel}
          onclick={close}
          class="size-7 shrink-0 inline-flex items-center justify-center rounded-lg text-base-500 hover:bg-base-100 hover:text-base-900 dark:text-base-400 dark:hover:bg-base-850 dark:hover:text-base-0 cursor-pointer"
        >
          ✕
        </button>
      </div>

      <div class="flex-1 overflow-y-auto p-5 scrollbar-hidden">
        {#if children}
          {@render children()}
        {/if}
      </div>

      {#if footer}
        <div class="px-5 py-3 border-t border-base-100 dark:border-base-850 flex items-center justify-end gap-2">
          {@render footer()}
        </div>
      {/if}
    </div>
  </div>
{/if}
