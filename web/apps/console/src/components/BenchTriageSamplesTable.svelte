<script lang="ts">
  import { Badge } from '@gateway/ui/primitives';
  import type { TriageSampleRecord } from '../lib/api.js';

  interface Props {
    samples: TriageSampleRecord[];
  }

  let { samples }: Props = $props();

  function classBadgeVariant(cls: string): 'info' | 'warning' | 'error' {
    if (cls === 'secret_L3') return 'error';
    if (cls === 'internal_L2') return 'warning';
    return 'info';
  }
</script>

{#if samples.length > 0}
  <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-2 dark:border-base-850 dark:bg-base-950/60">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="font-mono text-[0.75rem] font-medium uppercase text-base-600 dark:text-base-300">
        L3 TriageRecordOutput Samples (6-Field Schema)
      </div>
      <span class="font-mono text-[0.75rem] text-base-500">
        showing {samples.length} sample(s)
      </span>
    </div>

    <div class="overflow-x-auto">
      <table
        aria-label="L3 TriageRecordOutput samples"
        class="w-full border-collapse text-left font-mono text-[0.75rem]"
      >
        <thead>
          <tr class="border-b border-base-200 text-base-500 dark:border-base-800">
            <th class="py-1.5 pr-3 font-medium">signal_type</th>
            <th class="py-1.5 pr-3 font-medium">classification</th>
            <th class="py-1.5 pr-3 font-medium">workflow_scene</th>
            <th class="py-1.5 pr-3 font-medium">harness_lock</th>
            <th class="py-1.5 pr-3 font-medium">recommended_tier</th>
            <th class="py-1.5 font-medium">guard_signals</th>
          </tr>
        </thead>
        <tbody>
          {#each samples as row, idx (row.id ?? `triage-sample-${idx}`)}
            <tr class="border-b border-base-100/80 last:border-b-0 dark:border-base-850/80">
              <td class="py-1.5 pr-3 text-base-900 dark:text-base-100">{row.signal_type}</td>
              <td class="py-1.5 pr-3">
                <Badge variant={classBadgeVariant(row.classification)} pill={false}>
                  {row.classification}
                </Badge>
              </td>
              <td class="py-1.5 pr-3 text-base-900 dark:text-base-100">{row.workflow_scene}</td>
              <td class="py-1.5 pr-3 text-base-700 dark:text-base-300">{row.harness_lock}</td>
              <td class="py-1.5 pr-3 font-medium text-base-950 dark:text-base-0">
                {row.recommended_tier}
              </td>
              <td class="py-1.5">
                {#if row.guard_signals.length === 0}
                  <span class="text-base-400">[]</span>
                {:else}
                  <div class="flex flex-wrap gap-1">
                    {#each row.guard_signals as sig (sig)}
                      <Badge variant="neutral" pill={false}>{sig}</Badge>
                    {/each}
                  </div>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </div>
{/if}
