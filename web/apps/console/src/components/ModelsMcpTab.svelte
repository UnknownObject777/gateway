<script lang="ts">
  import { Button } from '@gateway/ui/primitives';
  import type { ModelCatalogEntry } from '../lib/api.js';
  import { getCatalog, type ConsoleLocale } from '../lib/i18n/index.js';

  interface Props {
    models: ModelCatalogEntry[];
    mcpOutput: string;
    locale?: ConsoleLocale;
    onreloadmodels: () => void;
    onprobemcp: (method: 'initialize' | 'tools/list') => void;
  }

  let {
    models,
    mcpOutput,
    locale = 'en',
    onreloadmodels,
    onprobemcp
  }: Props = $props();

  const catalog = $derived(getCatalog(locale));
</script>

<section class="space-y-4">
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <div class="flex items-center justify-between gap-2 mb-3">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {catalog.models.catalogHeading}
      </h2>
      <Button size="sm" variant="secondary" onclick={onreloadmodels}>
        {catalog.models.reloadModels}
      </Button>
    </div>
    <div class="overflow-x-auto">
      <table class="w-full border-collapse text-[0.8125rem]">
        <thead>
          <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
            <th class="py-2 pr-3 font-medium">{catalog.models.colModelId}</th>
            <th class="py-2 pr-3 font-medium">{catalog.models.colTrackOwner}</th>
            <th class="py-2 pr-3 font-medium">{catalog.models.colContextMaxOut}</th>
            <th class="py-2 pr-3 font-medium">{catalog.models.colPricing}</th>
            <th class="py-2 font-medium">{catalog.models.colCapabilities}</th>
          </tr>
        </thead>
        <tbody>
          {#if models.length === 0}
            <tr>
              <td colspan="5" class="py-4 text-base-500">{catalog.models.empty}</td>
            </tr>
          {:else}
            {#each models.slice(0, 30) as model (model.id)}
              <tr class="border-b border-base-100/70 dark:border-base-850/70">
                <td class="py-2 pr-3 font-mono text-[0.75rem]">{model.id}</td>
                <td class="py-2 pr-3 font-mono text-[0.75rem]">
                  {model.track_id ?? model.owned_by ?? 'gateway'}
                </td>
                <td class="py-2 pr-3 font-mono text-[0.75rem]">
                  {model.context_window ?? '—'} / {model.max_output_tokens ?? '—'}
                </td>
                <td class="py-2 pr-3 font-mono text-[0.75rem]">
                  {model.pricing?.input_cost_per_token != null
                    ? model.pricing.input_cost_per_token.toExponential(2)
                    : '—'}
                  /
                  {model.pricing?.output_cost_per_token != null
                    ? model.pricing.output_cost_per_token.toExponential(2)
                    : '—'}
                </td>
                <td class="py-2 text-[0.75rem]">
                  {[
                    model.supports_reasoning ? catalog.models.capReasoning : null,
                    model.supports_function_calling ? catalog.models.capTools : null,
                    model.supports_prompt_caching ? catalog.models.capCache : null
                  ]
                    .filter(Boolean)
                    .join(', ') || '—'}
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2 mb-3">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {catalog.models.mcpHeading}
      </h2>
      <div class="flex items-center gap-2">
        <Button size="sm" variant="primary" onclick={() => onprobemcp('initialize')}>
          {catalog.models.probeInitialize}
        </Button>
        <Button size="sm" variant="secondary" onclick={() => onprobemcp('tools/list')}>
          {catalog.models.probeToolsList}
        </Button>
      </div>
    </div>
    <pre class="m-0 max-h-72 overflow-auto rounded-xl border border-base-100 bg-base-50 p-3 font-mono text-[0.75rem] dark:border-base-850 dark:bg-base-950">{mcpOutput}</pre>
  </div>
</section>
