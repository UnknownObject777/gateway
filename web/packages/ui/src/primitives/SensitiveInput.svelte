<script lang="ts">
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_SENSITIVE_INPUT_LABELS,
    type SensitiveInputLabels
  } from '../labels.js';

  export interface SensitiveInputProps {
    value?: string;
    id?: string;
    name?: string;
    placeholder?: string;
    disabled?: boolean;
    ariaLabel?: string;
    labels?: Partial<SensitiveInputLabels>;
    class?: string;
    oninput?: (value: string) => void;
  }

  let {
    value = $bindable(''),
    id,
    name,
    placeholder,
    disabled = false,
    ariaLabel,
    labels,
    class: className = '',
    oninput
  }: SensitiveInputProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_SENSITIVE_INPUT_LABELS, labels));
  const resolvedPlaceholder = $derived(placeholder ?? mergedLabels.placeholder);
  const resolvedAriaLabel = $derived(ariaLabel ?? mergedLabels.ariaLabel);

  let revealed = $state(false);
  const isVaultUri = $derived(value.trim().startsWith('vault://'));
  const inputType = $derived(isVaultUri || revealed ? 'text' : 'password');

  function handleInput(event: Event): void {
    const next = (event.currentTarget as HTMLInputElement).value;
    value = next;
    oninput?.(next);
  }
</script>

<div class={`relative flex items-center gap-1.5 ${className}`}>
  <div class="relative flex-1">
    <input
      {id}
      {name}
      type={inputType}
      {value}
      placeholder={resolvedPlaceholder}
      {disabled}
      aria-label={resolvedAriaLabel}
      autocomplete="off"
      spellcheck="false"
      oninput={handleInput}
      class={`w-full h-9 rounded-lg border bg-base-50/60 px-2.5 pr-20 font-mono text-[0.8125rem] transition-colors focus:outline-none dark:bg-base-0/[0.04] disabled:opacity-50 ${
        isVaultUri
          ? 'border-blue-500/60 text-blue-700 dark:border-blue-400/60 dark:text-blue-200'
          : 'border-base-200 text-base-900 focus:border-blue-500 dark:border-base-850 dark:text-base-0 dark:focus:border-blue-400'
      }`}
    />
    <div class="absolute right-1.5 top-1/2 -translate-y-1/2 flex items-center gap-1">
      {#if isVaultUri}
        <span
          data-testid="vault-ref-badge"
          class="rounded-md bg-blue-500/20 px-1.5 py-0.5 font-mono text-[0.6875rem] font-medium text-blue-700 dark:text-blue-200"
        >
          vault://
        </span>
      {:else}
        <button
          type="button"
          aria-pressed={revealed}
          aria-label={revealed ? mergedLabels.hideSecretAriaLabel : mergedLabels.showSecretAriaLabel}
          {disabled}
          onclick={() => (revealed = !revealed)}
          class="rounded-md px-1.5 py-0.5 text-[0.6875rem] font-medium text-base-600 hover:bg-base-100 dark:text-base-300 dark:hover:bg-base-800 cursor-pointer"
        >
          {revealed ? mergedLabels.hideSecretText : mergedLabels.showSecretText}
        </button>
      {/if}
    </div>
  </div>
</div>
