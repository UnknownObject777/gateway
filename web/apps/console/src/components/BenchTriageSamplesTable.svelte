<script lang="ts">
  import { Badge } from '@gateway/ui/primitives';
  import type { TriageSampleRecord } from '../lib/api.js';
  import { formatMessage, getCatalog, type ConsoleLocale } from '../lib/i18n/index.js';
  import { classificationVariant } from '../lib/m3-ui-helpers.js';

  interface Props {
    samples: TriageSampleRecord[];
    locale?: ConsoleLocale;
  }

  let { samples, locale = 'en' }: Props = $props();
  const t = $derived(getCatalog(locale).m3.triageSamples);
</script>

{#if samples.length > 0}
  <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-2 dark:border-base-850 dark:bg-base-950/60">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="font-mono text-[0.75rem] font-medium uppercase text-base-600 dark:text-base-300">
        {t.heading}
      </div>
      <span class="font-mono text-[0.75rem] text-base-500">
        {formatMessage(t.countTemplate, { count: samples.length })}
      </span>
    </div>

    <div class="overflow-x-auto">
      <table
        aria-label={t.tableAriaLabel}
        class="w-full border-collapse text-left font-mono text-[0.75rem]"
      >
        <thead>
          <tr class="border-b border-base-200 text-base-500 dark:border-base-800">
            <th scope="col" class="py-1.5 pr-3 font-medium">signal_type</th>
            <th scope="col" class="py-1.5 pr-3 font-medium">classification</th>
            <th scope="col" class="py-1.5 pr-3 font-medium">workflow_scene</th>
            <th scope="col" class="py-1.5 pr-3 font-medium">harness_lock</th>
            <th scope="col" class="py-1.5 pr-3 font-medium">recommended_tier</th>
            <th scope="col" class="py-1.5 font-medium">guard_signals</th>
          </tr>
        </thead>
        <tbody>
          {#each samples as row, idx (row.id ?? `triage-sample-${idx}`)}
            <tr class="border-b border-base-100/80 last:border-b-0 dark:border-base-850/80">
              <td class="py-1.5 pr-3 text-base-900 dark:text-base-100">{row.signal_type}</td>
              <td class="py-1.5 pr-3">
                <Badge variant={classificationVariant(row.classification)} pill={false}>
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
