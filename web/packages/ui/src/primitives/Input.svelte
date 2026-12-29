<script lang="ts">
  import type { HTMLInputAttributes } from 'svelte/elements';

  export interface InputProps extends Omit<HTMLInputAttributes, 'value'> {
    value?: string;
    compact?: boolean;
  }

  let {
    value = $bindable(''),
    compact = false,
    class: className = '',
    ...rest
  }: InputProps = $props();
</script>

<input
  bind:value
  class={`w-full rounded-lg border border-base-200 bg-base-50/60 px-2.5 text-base-900 placeholder:text-base-400 transition-colors focus:border-blue-500 focus:outline-none dark:border-base-850 dark:bg-base-0/[0.04] dark:text-base-0 dark:placeholder:text-base-500 dark:focus:border-blue-400 disabled:opacity-50 ${
    compact ? 'h-7 text-[0.8125rem]' : 'h-9 text-[0.90625rem]'
  } ${className}`}
  {...rest}
/>
