<script lang="ts">
  import type { Snippet } from 'svelte';
  import { pushEscapeHandler } from '../internal/escape-stack.js';
  import { handleMenuKeyDown } from '../internal/keyboard-nav.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import { flyAndScale } from '../internal/transitions.js';
  import {
    DEFAULT_DROPDOWN_MENU_LABELS,
    type DropdownMenuLabels
  } from '../labels.js';

  export interface DropdownMenuItem {
    id: string;
    label: string;
    shortcut?: string;
    danger?: boolean;
    disabled?: boolean;
  }

  export interface DropdownMenuProps {
    items: DropdownMenuItem[];
    label?: string;
    align?: 'left' | 'right';
    open?: boolean;
    labels?: Partial<DropdownMenuLabels>;
    class?: string;
    onselect?: (item: DropdownMenuItem) => void;
    trigger?: Snippet<[{ open: boolean; toggle: () => void }]>;
  }

  let {
    items,
    label,
    align = 'right',
    open = $bindable(false),
    labels,
    class: className = '',
    onselect,
    trigger
  }: DropdownMenuProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_DROPDOWN_MENU_LABELS, labels));
  const resolvedLabel = $derived(label ?? mergedLabels.defaultTriggerLabel);

  let menuEl = $state<HTMLDivElement | null>(null);
  let defaultTriggerEl = $state<HTMLButtonElement | null>(null);
  let triggerSlotEl = $state<HTMLSpanElement | null>(null);
  let returnFocusEl: HTMLElement | null = null;
  let activeIndex = $state(-1);

  function resolveTriggerElement(): HTMLElement | null {
    if (defaultTriggerEl) return defaultTriggerEl;
    if (!triggerSlotEl) return null;
    return triggerSlotEl.querySelector<HTMLElement>(
      'button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'
    );
  }

  function closeFromEscape(): void {
    const target = returnFocusEl;
    open = false;
    if (target?.isConnected) {
      target.focus();
    }
  }

  $effect(() => {
    if (!open) return;
    const activeEl =
      typeof document !== 'undefined' && document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const triggerEl = resolveTriggerElement();
    returnFocusEl =
      activeEl && triggerSlotEl?.contains(activeEl)
        ? activeEl
        : (triggerEl ?? (activeEl && activeEl !== document.body ? activeEl : null));

    const popEscape = pushEscapeHandler(() => {
      closeFromEscape();
    });
    const onOutsideClick = (event: MouseEvent) => {
      if (menuEl && !menuEl.parentElement?.contains(event.target as Node)) {
        open = false;
      }
    };
    document.addEventListener('mousedown', onOutsideClick);
    queueMicrotask(() => {
      if (!open) return;
      const buttons = getMenuItems();
      if (buttons.length > 0 && buttons[0]) {
        buttons[0].focus();
        activeIndex = 0;
      }
    });
    return () => {
      popEscape();
      document.removeEventListener('mousedown', onOutsideClick);
    };
  });

  function getMenuItems(): HTMLElement[] {
    if (!menuEl) return [];
    return Array.from(menuEl.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])'));
  }

  function toggle(): void {
    open = !open;
  }

  function handleSelect(item: DropdownMenuItem): void {
    if (item.disabled) return;
    open = false;
    onselect?.(item);
  }

  function onMenuKeyDown(event: KeyboardEvent): void {
    activeIndex = handleMenuKeyDown(
      event,
      getMenuItems(),
      activeIndex,
      (idx) => (activeIndex = idx),
      () => {
        if (event.key === 'Escape') {
          closeFromEscape();
        } else {
          open = false;
        }
      }
    );
  }
</script>

<div class={`relative inline-block ${className}`}>
  {#if trigger}
    <span bind:this={triggerSlotEl} class="inline-flex">
      {@render trigger({ open, toggle })}
    </span>
  {:else}
    <button
      bind:this={defaultTriggerEl}
      type="button"
      aria-haspopup="menu"
      aria-expanded={open}
      onclick={toggle}
      class="inline-flex h-8 items-center gap-1.5 rounded-xl border border-base-200 bg-base-0 px-3 text-[0.8125rem] font-medium text-base-800 hover:bg-base-50 dark:border-base-850 dark:bg-base-900 dark:text-base-100 dark:hover:bg-base-850 cursor-pointer"
    >
      <span>{resolvedLabel}</span>
      <span class="text-[0.6875rem] text-base-400">▾</span>
    </button>
  {/if}

  {#if open}
    <div
      bind:this={menuEl}
      role="menu"
      tabindex="-1"
      onkeydown={onMenuKeyDown}
      transition:flyAndScale={{ y: -6, start: 0.96, duration: 150 }}
      class={`absolute z-50 mt-1.5 min-w-[11rem] rounded-xl border border-base-100 bg-base-0 p-0.5 shadow-lg dark:border-base-800 dark:bg-base-850 ${
        align === 'right' ? 'right-0' : 'left-0'
      }`}
    >
      {#each items as item (item.id)}
        <button
          type="button"
          role="menuitem"
          disabled={item.disabled}
          onclick={() => handleSelect(item)}
          class={`flex w-full h-[1.6875rem] items-center justify-between gap-3 rounded-xl px-2 text-left text-[0.8125rem] transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
            item.danger
              ? 'text-red-600 hover:bg-red-500/10 dark:text-red-300'
              : 'text-base-800 hover:bg-base-50/80 dark:text-base-100 dark:hover:bg-base-800/60'
          }`}
        >
          <span class="truncate">{item.label}</span>
          {#if item.shortcut}
            <span class="font-mono text-[0.6875rem] text-base-400">{item.shortcut}</span>
          {/if}
        </button>
      {/each}
    </div>
  {/if}
</div>
