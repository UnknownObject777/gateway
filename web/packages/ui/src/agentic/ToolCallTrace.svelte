<script lang="ts">
  import type { ToolCallTraceEntry } from '../types.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_TOOL_CALL_TRACE_LABELS,
    type ToolCallTraceLabels
  } from '../labels.js';
  import Badge from '../primitives/Badge.svelte';
  import Button from '../primitives/Button.svelte';
  import Collapsible from '../layout/Collapsible.svelte';

  export interface ToolCallTraceProps {
    entry: ToolCallTraceEntry;
    open?: boolean;
    labels?: Partial<ToolCallTraceLabels>;
    class?: string;
    oninspectblob?: (blobId: string) => void;
  }

  let {
    entry,
    open = $bindable(false),
    labels,
    class: className = '',
    oninspectblob
  }: ToolCallTraceProps = $props();

  const mergedLabels = $derived(mergeLabels(DEFAULT_TOOL_CALL_TRACE_LABELS, labels));

  const statusVariant = $derived.by(() => {
    switch (entry.status) {
      case 'running':
        return 'info' as const;
      case 'success':
        return 'success' as const;
      case 'error':
        return 'error' as const;
      case 'folded':
        return 'warning' as const;
    }
  });

  const title = $derived(
    entry.lowered_to ? `${entry.name} -> ${entry.lowered_to}` : entry.name
  );
</script>

<Collapsible
  bind:open
  {title}
  shimmer={entry.status === 'running'}
  meta={entry.duration_ms !== undefined ? `${entry.duration_ms}ms` : undefined}
  class={className}
>
  {#snippet headerExtra()}
    <Badge variant={statusVariant} size="sm">
      {mergedLabels.statusLabels?.[entry.status] ?? entry.status}
    </Badge>
  {/snippet}

  <div class="space-y-2 text-[0.78125rem]">
    <div>
      <div class="text-[0.6875rem] uppercase tracking-wide text-base-500 mb-1">
        {mergedLabels.argumentsHeading}
      </div>
      <pre class="m-0 rounded-lg border border-base-200 bg-base-0 p-2 font-mono text-[0.75rem] overflow-x-auto dark:border-base-800 dark:bg-base-900">{entry.arguments_raw}</pre>
    </div>

    {#if entry.lowered_command}
      <div>
        <div class="text-[0.6875rem] uppercase tracking-wide text-base-500 mb-1">
          {mergedLabels.formatToolLoweringHeading(entry.lowered_to ?? mergedLabels.shellFallback)}
        </div>
        <pre class="m-0 rounded-lg border border-base-200 bg-base-0 p-2 font-mono text-[0.75rem] overflow-x-auto dark:border-base-800 dark:bg-base-900">{entry.lowered_command}</pre>
      </div>
    {/if}

    {#if entry.output_preview}
      <div>
        <div class="text-[0.6875rem] uppercase tracking-wide text-base-500 mb-1">
          {mergedLabels.outputHeading}
        </div>
        <pre class="m-0 rounded-lg border border-base-200 bg-base-0 p-2 font-mono text-[0.75rem] max-h-40 overflow-auto dark:border-base-800 dark:bg-base-900">{entry.output_preview}</pre>
      </div>
    {/if}

    {#if entry.archived_blob_id && oninspectblob}
      <div class="pt-1">
        <Button size="sm" variant="secondary" onclick={() => oninspectblob(entry.archived_blob_id!)}>
          {mergedLabels.formatInspectArchivedLog(entry.archived_blob_id)}
        </Button>
      </div>
    {/if}
  </div>
</Collapsible>
