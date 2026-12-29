<script lang="ts">
  import type { Snippet } from 'svelte';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_APP_SIDEBAR_SHELL_LABELS,
    type AppSidebarShellLabels
  } from '../labels.js';

  export interface AppSidebarShellProps {
    collapsed?: boolean;
    title?: string;
    labels?: Partial<AppSidebarShellLabels>;
    sidebar?: Snippet<[{ collapsed: boolean }]>;
    topbar?: Snippet;
    children?: Snippet;
  }

  let {
    collapsed = $bindable(false),
    title = 'Gateway',
    labels,
    sidebar,
    topbar,
    children
  }: AppSidebarShellProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_APP_SIDEBAR_SHELL_LABELS, labels));
</script>

<div class="flex min-h-screen bg-base-0 text-base-900 dark:bg-base-900 dark:text-base-50">
  <aside
    aria-label={mergedLabels.primaryNavAriaLabel}
    class={`shrink-0 border-r border-base-100 bg-base-50/70 dark:border-base-850 dark:bg-base-950 transition-[width] duration-200 flex flex-col ${
      collapsed ? 'w-14' : 'w-60'
    }`}
  >
    <div class="flex h-12 items-center justify-between px-3 border-b border-base-100 dark:border-base-850">
      {#if !collapsed}
        <span class="text-[0.8125rem] font-medium tracking-tight text-base-900 dark:text-base-0 truncate">
          {title}
        </span>
      {/if}
      <button
        type="button"
        aria-label={collapsed ? mergedLabels.expandSidebarAriaLabel : mergedLabels.collapseSidebarAriaLabel}
        aria-expanded={!collapsed}
        onclick={() => (collapsed = !collapsed)}
        class="size-7 inline-flex items-center justify-center rounded-lg text-base-500 hover:bg-base-100 hover:text-base-900 dark:text-base-400 dark:hover:bg-base-850 dark:hover:text-base-0 cursor-pointer"
      >
        {collapsed ? '»' : '«'}
      </button>
    </div>

    <div class="flex-1 overflow-y-auto p-2 scrollbar-hidden">
      {#if sidebar}
        {@render sidebar({ collapsed })}
      {/if}
    </div>
  </aside>

  <div class="flex flex-1 min-w-0 flex-col">
    <header class="sticky top-0 z-30 flex h-12 items-center justify-between gap-3 border-b border-base-100/80 bg-base-0/75 px-4 backdrop-blur-md dark:border-base-850/70 dark:bg-base-900/70">
      {#if topbar}
        {@render topbar()}
      {/if}
    </header>

    <main class="flex-1 p-4 md:p-5 min-w-0">
      {#if children}
        {@render children()}
      {/if}
    </main>
  </div>
</div>
