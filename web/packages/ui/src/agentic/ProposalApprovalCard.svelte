<script lang="ts">
  import type { ProposalItem } from '../types.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_PROPOSAL_APPROVAL_CARD_LABELS,
    type ProposalApprovalCardLabels
  } from '../labels.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';
  import DiffBlock from './DiffBlock.svelte';

  export interface ProposalApprovalCardProps {
    proposal: ProposalItem;
    labels?: Partial<ProposalApprovalCardLabels>;
    class?: string;
    onapprove?: (id: string) => void;
    onreject?: (id: string) => void;
  }

  let {
    proposal,
    labels,
    class: className = '',
    onapprove,
    onreject
  }: ProposalApprovalCardProps = $props();

  const mergedLabels = $derived(
    mergeLabels(DEFAULT_PROPOSAL_APPROVAL_CARD_LABELS, labels)
  );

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
      <Badge variant="info" pill={false}>
        {mergedLabels.classificationLabels?.[proposal.classification] ?? proposal.classification}
      </Badge>
      <Badge variant={statusVariant}>
        {mergedLabels.statusLabels?.[proposal.status] ?? proposal.status}
      </Badge>
    </div>
  </div>

  <DiffBlock diff={proposal.diff} />

  {#if proposal.status === 'pending' && (onapprove || onreject)}
    <div class="flex items-center justify-end gap-2 pt-1">
      {#if onreject}
        <Button size="sm" variant="danger" onclick={() => onreject(proposal.id)}>
          {mergedLabels.reject}
        </Button>
      {/if}
      {#if onapprove}
        <Button size="sm" variant="primary" onclick={() => onapprove(proposal.id)}>
          {mergedLabels.approve}
        </Button>
      {/if}
    </div>
  {/if}
</article>
