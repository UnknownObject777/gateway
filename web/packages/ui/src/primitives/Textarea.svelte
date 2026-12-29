<script lang="ts">
  import type { HTMLTextareaAttributes } from 'svelte/elements';

  export interface TextareaProps extends Omit<HTMLTextareaAttributes, 'value'> {
    value?: string;
  }

  let {
    value = $bindable(''),
    rows = 3,
    class: className = '',
    ...rest
  }: TextareaProps = $props();
</script>

<textarea
  bind:value
  {rows}
  class={`w-full rounded-lg border border-base-200 bg-base-50/60 p-2.5 text-[0.90625rem] text-base-900 placeholder:text-base-400 transition-colors focus:border-blue-500 focus:outline-none dark:border-base-850 dark:bg-base-0/[0.04] dark:text-base-0 dark:placeholder:text-base-500 dark:focus:border-blue-400 disabled:opacity-50 ${className}`}
  {...rest}
></textarea>
