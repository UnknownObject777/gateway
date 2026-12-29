<script lang="ts">
  export interface CheckboxProps {
    checked?: boolean;
    disabled?: boolean;
    label?: string;
    id?: string;
    class?: string;
    onchange?: (checked: boolean) => void;
  }

  let {
    checked = $bindable(false),
    disabled = false,
    label,
    id,
    class: className = '',
    onchange
  }: CheckboxProps = $props();

  function handleChange(event: Event): void {
    const target = event.currentTarget as HTMLInputElement;
    checked = target.checked;
    onchange?.(checked);
  }
</script>

<label
  class={`inline-flex items-center gap-2 text-[0.8125rem] text-base-800 dark:text-base-200 select-none ${
    disabled ? 'opacity-50 cursor-not-allowed' : 'cursor-pointer'
  } ${className}`}
>
  <input
    {id}
    type="checkbox"
    {checked}
    {disabled}
    onchange={handleChange}
    class="size-4 rounded border border-base-300 dark:border-base-700 accent-base-900 dark:accent-base-0 cursor-pointer"
  />
  {#if label}
    <span>{label}</span>
  {/if}
</label>
