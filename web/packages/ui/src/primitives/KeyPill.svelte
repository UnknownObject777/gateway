<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface KeyPillProps {
    class?: string;
    children?: Snippet;
  }

  let { class: className = '', children }: KeyPillProps = $props();
</script>

<kbd
  class={`inline-flex items-center justify-center rounded-md border border-base-200 bg-base-100 px-1.5 py-0.5 font-mono text-[0.6875rem] font-medium text-base-700 dark:border-base-800 dark:bg-base-850 dark:text-base-300 ${className}`}
>
  {#if children}
    {@render children()}
  {/if}
</kbd>
