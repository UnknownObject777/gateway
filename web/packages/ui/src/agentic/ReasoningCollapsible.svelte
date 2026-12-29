<script lang="ts">
  import Collapsible from '../layout/Collapsible.svelte';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_REASONING_COLLAPSIBLE_LABELS,
    type ReasoningCollapsibleLabels
  } from '../labels.js';

  export interface ReasoningCollapsibleProps {
    content: string;
    streaming?: boolean;
    durationSec?: number;
    open?: boolean;
    labels?: Partial<ReasoningCollapsibleLabels>;
    class?: string;
  }

  let {
    content,
    streaming = false,
    durationSec,
    open = $bindable(false),
    labels,
    class: className = ''
  }: ReasoningCollapsibleProps = $props();

  const mergedLabels = $derived(
    mergeLabels(DEFAULT_REASONING_COLLAPSIBLE_LABELS, labels)
  );

  const headerTitle = $derived(
    streaming
      ? mergedLabels.thinkingTitle
      : durationSec !== undefined
        ? mergedLabels.formatThoughtDuration(durationSec)
        : mergedLabels.reasoningTraceTitle
  );
</script>

<Collapsible bind:open title={headerTitle} shimmer={streaming} class={className}>
  <div class="markdown-prose whitespace-pre-wrap font-mono text-[0.78125rem] text-base-700 dark:text-base-300">
    {content || (streaming ? mergedLabels.waitingText : mergedLabels.emptyText)}
  </div>
</Collapsible>
