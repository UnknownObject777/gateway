<script lang="ts">
  export interface SelectOption {
    value: string;
    label: string;
    disabled?: boolean;
  }

  export interface SelectProps {
    value?: string;
    options: SelectOption[];
    id?: string;
    name?: string;
    disabled?: boolean;
    compact?: boolean;
    ariaLabel?: string;
    class?: string;
    onchange?: (value: string) => void;
  }

  let {
    value = $bindable(''),
    options,
    id,
    name,
    disabled = false,
    compact = false,
    ariaLabel,
    class: className = '',
    onchange
  }: SelectProps = $props();

  function handleChange(event: Event): void {
    const next = (event.currentTarget as HTMLSelectElement).value;
    value = next;
    onchange?.(next);
  }
</script>

<select
  {id}
  {name}
  {value}
  {disabled}
  aria-label={ariaLabel}
  onchange={handleChange}
  class={`rounded-lg border border-base-200 bg-base-0 px-2.5 text-base-900 transition-colors focus:border-blue-500 focus:outline-none dark:border-base-850 dark:bg-base-900 dark:text-base-0 dark:focus:border-blue-400 disabled:opacity-50 cursor-pointer ${
    compact ? 'h-7 text-[0.8125rem]' : 'h-9 text-[0.875rem]'
  } ${className}`}
>
  {#each options as opt (opt.value)}
    <option value={opt.value} disabled={opt.disabled}>{opt.label}</option>
  {/each}
</select>
