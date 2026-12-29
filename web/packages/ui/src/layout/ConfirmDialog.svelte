<script lang="ts">
  import Modal from './Modal.svelte';
  import Button from '../primitives/Button.svelte';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_CONFIRM_DIALOG_LABELS,
    type ConfirmDialogLabels
  } from '../labels.js';

  export interface ConfirmDialogProps {
    open?: boolean;
    title: string;
    message: string;
    confirmLabel?: string;
    cancelLabel?: string;
    variant?: 'primary' | 'danger';
    loading?: boolean;
    labels?: Partial<ConfirmDialogLabels>;
    onconfirm?: () => void;
    oncancel?: () => void;
  }

  let {
    open = $bindable(false),
    title,
    message,
    confirmLabel,
    cancelLabel,
    variant = 'primary',
    loading = false,
    labels,
    onconfirm,
    oncancel
  }: ConfirmDialogProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_CONFIRM_DIALOG_LABELS, labels));
  const resolvedConfirmLabel = $derived(confirmLabel ?? mergedLabels.confirm);
  const resolvedCancelLabel = $derived(cancelLabel ?? mergedLabels.cancel);

  function handleCancel(): void {
    open = false;
    oncancel?.();
  }

  function handleConfirm(): void {
    onconfirm?.();
  }
</script>

<Modal
  bind:open
  {title}
  size="sm"
  labels={{ closeAriaLabel: mergedLabels.closeAriaLabel }}
  onclose={handleCancel}
>
  <p class="text-[0.875rem] text-base-700 dark:text-base-300 m-0">{message}</p>
  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={handleCancel}>{resolvedCancelLabel}</Button>
    <Button {variant} size="sm" {loading} onclick={handleConfirm}>{resolvedConfirmLabel}</Button>
  {/snippet}
</Modal>
