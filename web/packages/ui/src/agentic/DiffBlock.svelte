<script lang="ts">
  export interface DiffBlockProps {
    diff: string;
    filename?: string;
    class?: string;
  }

  let { diff, filename, class: className = '' }: DiffBlockProps = $props();

  const lines = $derived(diff.split(/\r?\n/));

  function lineClass(line: string): string {
    if (line.startsWith('+++') || line.startsWith('---')) {
      return 'text-base-500 dark:text-base-400 font-medium';
    }
    if (line.startsWith('@@')) {
      return 'bg-blue-500/10 text-blue-700 dark:text-blue-200';
    }
    if (line.startsWith('+')) {
      return 'bg-green-500/10 text-green-800 dark:text-green-200';
    }
    if (line.startsWith('-')) {
      return 'bg-red-500/10 text-red-800 dark:text-red-200';
    }
    return 'text-base-800 dark:text-base-200';
  }
</script>

<div class={`rounded-xl border border-base-200 bg-base-50/50 dark:border-base-850 dark:bg-base-950 overflow-hidden ${className}`}>
  {#if filename}
    <div class="border-b border-base-200 bg-base-100/60 px-3 py-1.5 font-mono text-[0.75rem] text-base-700 dark:border-base-850 dark:bg-base-900 dark:text-base-300">
      {filename}
    </div>
  {/if}
  <pre class="m-0 max-h-72 overflow-auto p-2 font-mono text-[0.75rem] leading-5 scrollbar-hidden">{#each lines as line, idx (idx)}<div class={`px-2 ${lineClass(line)}`}>{line || ' '}</div>{/each}</pre>
</div>
