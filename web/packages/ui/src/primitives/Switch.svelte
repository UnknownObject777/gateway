<script lang="ts">
  export interface SwitchProps {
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
  }: SwitchProps = $props();

  function toggle(): void {
    if (disabled) return;
    checked = !checked;
    onchange?.(checked);
  }
</script>

<button
  {id}
  type="button"
  role="switch"
  aria-checked={checked}
  aria-label={label}
  {disabled}
  onclick={toggle}
  class={`relative inline-flex h-4 w-7 shrink-0 items-center rounded-full p-0.5 transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed ${
    checked
      ? 'bg-base-900 dark:bg-base-0'
      : 'bg-base-300 dark:bg-base-700'
  } ${className}`}
>
  <span
    class={`pointer-events-none block size-3 rounded-full transition-transform ${
      checked
        ? 'translate-x-3 bg-base-0 dark:bg-base-1000'
        : 'translate-x-0 bg-base-0 dark:bg-base-200'
    }`}
  ></span>
</button>
