<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface TooltipProps {
    text: string;
    placement?: 'top' | 'bottom';
    class?: string;
    children?: Snippet;
  }

  let {
    text,
    placement = 'top',
    class: className = '',
    children
  }: TooltipProps = $props();

  let open = $state(false);
  const tooltipId = `gw-tooltip-${Math.random().toString(36).slice(2, 9)}`;
</script>

<span
  role="group"
  class={`relative inline-flex items-center ${className}`}
  onmouseenter={() => (open = true)}
  onmouseleave={() => (open = false)}
  onfocusin={() => (open = true)}
  onfocusout={() => (open = false)}
>
  <span aria-describedby={open ? tooltipId : undefined}>
    {#if children}
      {@render children()}
    {/if}
  </span>
  {#if open && text}
    <span
      id={tooltipId}
      role="tooltip"
      class={`pointer-events-none absolute left-1/2 z-50 -translate-x-1/2 whitespace-nowrap rounded-lg bg-base-950 px-2 py-1 text-[0.75rem] font-medium text-base-0 shadow-md dark:bg-base-850 ${
        placement === 'top' ? 'bottom-full mb-1.5' : 'top-full mt-1.5'
      }`}
    >
      {text}
    </span>
  {/if}
</span>
