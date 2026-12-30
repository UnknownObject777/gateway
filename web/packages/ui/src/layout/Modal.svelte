<script lang="ts">
  import type { Snippet } from 'svelte';
  import { attachFocusTrap } from '../internal/focus-trap.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import { flyAndScale } from '../internal/transitions.js';
  import { DEFAULT_MODAL_LABELS, type ModalLabels } from '../labels.js';

  export interface ModalProps {
    open?: boolean;
    title?: string;
    description?: string;
    size?: 'sm' | 'md' | 'lg' | 'xl';
    closeOnBackdrop?: boolean;
    labels?: Partial<ModalLabels>;
    onclose?: () => void;
    children?: Snippet;
    footer?: Snippet;
  }

  let {
    open = $bindable(false),
    title,
    description,
    size = 'md',
    closeOnBackdrop = true,
    labels,
    onclose,
    children,
    footer
  }: ModalProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_MODAL_LABELS, labels));

  const titleId = `gw-modal-title-${Math.random().toString(36).slice(2, 9)}`;
  const descId = `gw-modal-desc-${Math.random().toString(36).slice(2, 9)}`;

  const sizeClasses: Record<NonNullable<ModalProps['size']>, string> = {
    sm: 'max-w-sm',
    md: 'max-w-lg',
    lg: 'max-w-2xl',
    xl: 'max-w-4xl'
  };

  function close(): void {
    open = false;
    onclose?.();
  }

  function handleBackdropClick(event: MouseEvent): void {
    if (closeOnBackdrop && event.target === event.currentTarget) {
      close();
    }
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="fixed inset-0 z-50 flex items-center justify-center p-4 bg-base-1000/45 dark:bg-base-1000/60 backdrop-blur-[2px]"
    onclick={handleBackdropClick}
    onkeydown={() => {}}
  >
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? titleId : undefined}
      aria-describedby={description ? descId : undefined}
      {@attach attachFocusTrap({ active: open, onEscape: close, restoreFocus: true })}
      transition:flyAndScale={{ y: -8, start: 0.96, duration: 180 }}
      class={`w-full ${sizeClasses[size]} rounded-3xl border border-base-200/60 bg-base-0 p-5 text-base-900 shadow-[0_6px_24px_-4px_rgba(0,0,0,0.12)] dark:border-base-850/40 dark:bg-base-900 dark:text-base-0`}
    >
      {#if title || description}
        <div class="flex items-start justify-between gap-3 pb-3 border-b border-base-100 dark:border-base-850">
          <div>
            {#if title}
              <h2 id={titleId} class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
                {title}
              </h2>
            {/if}
            {#if description}
              <p id={descId} class="mt-1 text-[0.8125rem] text-base-500 dark:text-base-400 m-0">
                {description}
              </p>
            {/if}
          </div>
          <button
            type="button"
            aria-label={mergedLabels.closeAriaLabel}
            onclick={close}
            class="size-7 inline-flex items-center justify-center rounded-lg text-base-500 hover:bg-base-100 hover:text-base-900 dark:text-base-400 dark:hover:bg-base-850 dark:hover:text-base-0 cursor-pointer"
          >
            ✕
          </button>
        </div>
      {/if}

      <div class="py-3 max-h-[75vh] overflow-y-auto scrollbar-hidden">
        {#if children}
          {@render children()}
        {/if}
      </div>

      {#if footer}
        <div class="pt-3 border-t border-base-100 dark:border-base-850 flex items-center justify-end gap-2">
          {@render footer()}
        </div>
      {/if}
    </div>
  </div>
{/if}
