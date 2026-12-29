<script lang="ts">
  import Modal from './Modal.svelte';
  import Button from '../primitives/Button.svelte';

  export interface ConfirmDialogProps {
    open?: boolean;
    title: string;
    message: string;
    confirmLabel?: string;
    cancelLabel?: string;
    variant?: 'primary' | 'danger';
    loading?: boolean;
    onconfirm?: () => void;
    oncancel?: () => void;
  }

  let {
    open = $bindable(false),
    title,
    message,
    confirmLabel = 'Confirm',
    cancelLabel = 'Cancel',
    variant = 'primary',
    loading = false,
    onconfirm,
    oncancel
  }: ConfirmDialogProps = $props();

  function handleCancel(): void {
    open = false;
    oncancel?.();
  }

  function handleConfirm(): void {
    onconfirm?.();
  }
</script>

<Modal bind:open {title} size="sm" onclose={handleCancel}>
  <p class="text-[0.875rem] text-base-700 dark:text-base-300 m-0">{message}</p>
  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={handleCancel}>{cancelLabel}</Button>
    <Button {variant} size="sm" {loading} onclick={handleConfirm}>{confirmLabel}</Button>
  {/snippet}
</Modal>
