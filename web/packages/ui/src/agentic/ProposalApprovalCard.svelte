<script lang="ts">
  import type { ProposalItem } from '../types.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';
  import DiffBlock from './DiffBlock.svelte';

  export interface ProposalApprovalCardProps {
    proposal: ProposalItem;
    class?: string;
    onapprove?: (id: string) => void;
    onreject?: (id: string) => void;
  }

  let {
    proposal,
    class: className = '',
    onapprove,
    onreject
  }: ProposalApprovalCardProps = $props();

  const statusVariant = $derived.by(() => {
    if (proposal.status === 'approved') return 'success' as const;
    if (proposal.status === 'rejected') return 'error' as const;
    return 'warning' as const;
  });
</script>

<article
  class={`rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900 ${className}`}
>
  <div class="flex flex-wrap items-start justify-between gap-2">
    <div>
      <h3 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {proposal.title}
      </h3>
      <p class="mt-1 text-[0.8125rem] text-base-600 dark:text-base-300 m-0">
        {proposal.summary}
      </p>
    </div>
    <div class="flex items-center gap-1.5">
      <Badge variant="neutral" pill={false}>{proposal.category}</Badge>
      <Badge variant="info" pill={false}>{proposal.classification}</Badge>
      <Badge variant={statusVariant}>{proposal.status}</Badge>
    </div>
  </div>

  <DiffBlock diff={proposal.diff} />

  {#if proposal.status === 'pending' && (onapprove || onreject)}
    <div class="flex items-center justify-end gap-2 pt-1">
      {#if onreject}
        <Button size="sm" variant="danger" onclick={() => onreject(proposal.id)}>Reject</Button>
      {/if}
      {#if onapprove}
        <Button size="sm" variant="primary" onclick={() => onapprove(proposal.id)}>Approve</Button>
      {/if}
    </div>
  {/if}
</article>
