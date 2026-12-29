<script lang="ts">
  import type { Snippet } from 'svelte';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_RESIZABLE_SIDE_PANEL_LABELS,
    type ResizableSidePanelLabels
  } from '../labels.js';

  export interface ResizableSidePanelProps {
    width?: number;
    minWidth?: number;
    maxWidth?: number;
    side?: 'left' | 'right';
    labels?: Partial<ResizableSidePanelLabels>;
    class?: string;
    panel?: Snippet;
    children?: Snippet;
  }

  let {
    width = $bindable(320),
    minWidth = 220,
    maxWidth = 560,
    side = 'right',
    labels,
    class: className = '',
    panel,
    children
  }: ResizableSidePanelProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_RESIZABLE_SIDE_PANEL_LABELS, labels));

  let dragging = $state(false);

  function clamp(val: number): number {
    return Math.min(maxWidth, Math.max(minWidth, val));
  }

  function startDrag(event: PointerEvent): void {
    event.preventDefault();
    dragging = true;
    const startX = event.clientX;
    const startWidth = width;

    const onMove = (moveEvent: PointerEvent) => {
      const dx = moveEvent.clientX - startX;
      width = clamp(side === 'right' ? startWidth - dx : startWidth + dx);
    };

    const onUp = () => {
      dragging = false;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function onHandleKeyDown(event: KeyboardEvent): void {
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      width = clamp(side === 'right' ? width + 16 : width - 16);
    } else if (event.key === 'ArrowRight') {
      event.preventDefault();
      width = clamp(side === 'right' ? width - 16 : width + 16);
    }
  }
</script>

<div class={`flex min-h-0 w-full ${side === 'left' ? 'flex-row-reverse' : 'flex-row'} ${className}`}>
  <div class="flex-1 min-w-0">
    {#if children}
      {@render children()}
    {/if}
  </div>

  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div
    role="separator"
    aria-orientation="vertical"
    aria-label={mergedLabels.resizeHandleAriaLabel}
    aria-valuemin={minWidth}
    aria-valuemax={maxWidth}
    aria-valuenow={width}
    tabindex="0"
    onpointerdown={startDrag}
    onkeydown={onHandleKeyDown}
    class={`w-1.5 shrink-0 cursor-col-resize transition-colors hover:bg-blue-500/40 ${
      dragging ? 'bg-blue-500/60' : 'bg-base-200/70 dark:bg-base-850/70'
    }`}
  ></div>

  <aside
    style={`width: ${width}px;`}
    class="shrink-0 overflow-y-auto border-base-100 bg-base-50/50 dark:border-base-850 dark:bg-base-950/60 scrollbar-hidden"
  >
    {#if panel}
      {@render panel()}
    {/if}
  </aside>
</div>
