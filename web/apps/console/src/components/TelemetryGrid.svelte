<script lang="ts">
  import type { TelemetrySnapshot } from '../lib/api.js';

  interface Props {
    telemetry: TelemetrySnapshot;
    activeTier?: string;
  }

  let { telemetry, activeTier }: Props = $props();
</script>

<section
  aria-label="Telemetry Metrics"
  class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3"
>
  <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
    <div class="text-[0.75rem] text-base-500">Total Requests</div>
    <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
      {telemetry.total_requests ?? 0}
    </div>
    <div class="mt-0.5 text-[0.75rem] text-base-500">
      dropped: {telemetry.dropped_telemetry_events ?? 0}
    </div>
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
    <div class="text-[0.75rem] text-base-500">Tokens (Prompt / Completion)</div>
    <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
      {telemetry.prompt_tokens ?? 0} / {telemetry.completion_tokens ?? 0}
    </div>
    <div class="mt-0.5 text-[0.75rem] text-base-500">
      cached: {telemetry.cached_tokens ?? 0}
    </div>
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
    <div class="text-[0.75rem] text-base-500">Estimated Cost / Savings</div>
    <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
      ${Number(telemetry.estimated_cost_usd ?? 0).toFixed(6)}
    </div>
    <div class="mt-0.5 text-[0.75rem] text-green-700 dark:text-green-200">
      saved: ${Number(telemetry.estimated_savings_usd ?? 0).toFixed(6)}
    </div>
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-50/70 p-3.5 dark:border-base-850 dark:bg-base-950">
    <div class="text-[0.75rem] text-base-500">Secret Redactions</div>
    <div class="mt-1 font-mono text-xl font-medium text-base-950 dark:text-base-0">
      {telemetry.redactions_count ?? 0}
    </div>
    <div class="mt-0.5 text-[0.75rem] text-base-500">
      tier: {activeTier ?? '—'}
    </div>
  </div>
</section>
