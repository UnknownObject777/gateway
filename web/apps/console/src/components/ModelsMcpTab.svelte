<script lang="ts">
  import { Button } from '@gateway/ui/primitives';
  import type { ModelCatalogEntry } from '../lib/api.js';

  interface Props {
    models: ModelCatalogEntry[];
    mcpOutput: string;
    onreloadmodels: () => void;
    onprobemcp: (method: 'initialize' | 'tools/list') => void;
  }

  let { models, mcpOutput, onreloadmodels, onprobemcp }: Props = $props();
</script>

<section class="space-y-4">
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <div class="flex items-center justify-between gap-2 mb-3">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        Model Catalog &amp; Pricing (/v1/models)
      </h2>
      <Button size="sm" variant="secondary" onclick={onreloadmodels}>Reload Models</Button>
    </div>
    <div class="overflow-x-auto">
      <table class="w-full border-collapse text-[0.8125rem]">
        <thead>
          <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
            <th class="py-2 pr-3 font-medium">Model ID</th>
            <th class="py-2 pr-3 font-medium">Track / Owner</th>
            <th class="py-2 pr-3 font-medium">Context / Max Out</th>
            <th class="py-2 pr-3 font-medium">Input / Output ($/tok)</th>
            <th class="py-2 font-medium">Capabilities</th>
          </tr>
        </thead>
        <tbody>
          {#if models.length === 0}
            <tr>
              <td colspan="5" class="py-4 text-base-500">No models loaded.</td>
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
                    model.supports_reasoning ? 'reasoning' : null,
                    model.supports_function_calling ? 'tools' : null,
                    model.supports_prompt_caching ? 'cache' : null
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
        Control Plane MCP Probe (/mcp)
      </h2>
      <div class="flex items-center gap-2">
        <Button size="sm" variant="primary" onclick={() => onprobemcp('initialize')}>
          Probe MCP initialize
        </Button>
        <Button size="sm" variant="secondary" onclick={() => onprobemcp('tools/list')}>
          Probe tools/list
        </Button>
      </div>
    </div>
    <pre class="m-0 max-h-72 overflow-auto rounded-xl border border-base-100 bg-base-50 p-3 font-mono text-[0.75rem] dark:border-base-850 dark:bg-base-950">{mcpOutput}</pre>
  </div>
</section>
