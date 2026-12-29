<script lang="ts">
  import type { ToastMessage } from '../types.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import { flyAndScale } from '../internal/transitions.js';
  import { DEFAULT_TOASTER_LABELS, type ToasterLabels } from '../labels.js';

  export interface ToasterProps {
    toasts: ToastMessage[];
    labels?: Partial<ToasterLabels>;
    ondismiss?: (id: string) => void;
  }

  let { toasts = [], labels, ondismiss }: ToasterProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_TOASTER_LABELS, labels));

  const variantAccent: Record<NonNullable<ToastMessage['variant']>, string> = {
    neutral: 'border-base-200 dark:border-base-800',
    info: 'border-blue-500/40',
    success: 'border-green-500/40',
    warning: 'border-amber-500/40',
    error: 'border-red-500/40'
  };
</script>

<div
  aria-live="polite"
  aria-atomic="false"
  class="pointer-events-none fixed bottom-4 right-4 z-[60] flex w-80 max-w-[calc(100vw-2rem)] flex-col gap-2"
>
  {#each toasts as toast (toast.id)}
    <div
      role="status"
      transition:flyAndScale={{ y: 8, start: 0.96, duration: 160 }}
      class={`pointer-events-auto flex items-start justify-between gap-3 rounded-2xl border bg-base-0/95 p-3 shadow-lg backdrop-blur-md dark:bg-base-900/95 ${
        variantAccent[toast.variant ?? 'neutral']
      }`}
    >
      <div class="min-w-0">
        <div class="text-[0.8125rem] font-medium text-base-950 dark:text-base-0">{toast.title}</div>
        {#if toast.description}
          <div class="mt-0.5 text-[0.75rem] text-base-500 dark:text-base-400">{toast.description}</div>
        {/if}
      </div>
      {#if ondismiss}
        <button
          type="button"
          aria-label={mergedLabels.dismissAriaLabel}
          onclick={() => ondismiss(toast.id)}
          class="size-6 shrink-0 inline-flex items-center justify-center rounded-lg text-base-400 hover:bg-base-100 hover:text-base-900 dark:hover:bg-base-850 dark:hover:text-base-0 cursor-pointer"
        >
          ✕
        </button>
      {/if}
    </div>
  {/each}
</div>
