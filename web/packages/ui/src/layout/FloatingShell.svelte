<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface FloatingShellProps {
    class?: string;
    children?: Snippet;
  }

  let { class: className = '', children }: FloatingShellProps = $props();
</script>

<div
  class={`rounded-3xl border border-base-200/60 bg-base-0/70 p-4 backdrop-blur-md shadow-[0_6px_24px_-4px_rgba(0,0,0,0.1)] dark:border-base-850/40 dark:bg-base-900/60 ${className}`}
>
  {#if children}
    {@render children()}
  {/if}
</div>
