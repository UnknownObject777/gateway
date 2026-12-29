<script lang="ts">
  import Collapsible from '../layout/Collapsible.svelte';

  export interface ReasoningCollapsibleProps {
    content: string;
    streaming?: boolean;
    durationSec?: number;
    open?: boolean;
    class?: string;
  }

  let {
    content,
    streaming = false,
    durationSec,
    open = $bindable(false),
    class: className = ''
  }: ReasoningCollapsibleProps = $props();

  const headerTitle = $derived(
    streaming
      ? 'Thinking…'
      : durationSec !== undefined
        ? `Thought for ${durationSec.toFixed(1)}s`
        : 'Reasoning trace'
  );
</script>

<Collapsible bind:open title={headerTitle} shimmer={streaming} class={className}>
  <div class="markdown-prose whitespace-pre-wrap font-mono text-[0.78125rem] text-base-700 dark:text-base-300">
    {content || (streaming ? 'Waiting for reasoning tokens…' : 'No reasoning output.')}
  </div>
</Collapsible>
