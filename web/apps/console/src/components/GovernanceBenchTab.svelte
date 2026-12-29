<script lang="ts">
  import type { ToastMessage } from '@gateway/ui';
  import { Badge, Button, Select } from '@gateway/ui/primitives';
  import {
    ApiHttpError,
    fetchBenchLatest,
    fetchGovernanceStatus,
    fetchGovernanceTraces,
    normalizeSpanAttributes,
    triggerBenchRun,
    type BenchReportSummary,
    type BenchSuiteId,
    type GatewaySpanDto,
    type GovernanceStatusResponse,
    type GovernanceTracesResponse
  } from '../lib/api.js';

  interface Props {
    refreshTick?: number;
    ontoast?: (toast: Omit<ToastMessage, 'id'>) => void;
  }

  let { refreshTick = 0, ontoast }: Props = $props();

  let govStatus = $state<GovernanceStatusResponse | null>(null);
  let traces = $state<GovernanceTracesResponse>({
    spans: [],
    exported_spans: 0,
    dropped_spans: 0
  });
  let benchReport = $state<BenchReportSummary | null>(null);
  let benchAvailable = $state(true);
  let benchErrorNote = $state<string | null>(null);
  let selectedSuite = $state<BenchSuiteId>('all');
  let runningBench = $state(false);
  let loadError = $state<string | null>(null);

  const suiteOptions: Array<{ value: BenchSuiteId; label: string }> = [
    { value: 'all', label: 'all (Full Suite)' },
    { value: 'triage', label: 'triage (L3 Shadow Replay)' },
    { value: 'exoskeleton', label: 'exoskeleton (Exp A)' },
    { value: 'hir', label: 'hir (Exp B Chaos)' },
    { value: 'dlp', label: 'dlp (Exp C Sluice & Pseudonym)' }
  ];

  function extractBenchMetricGroups(
    report: BenchReportSummary
  ): Array<{ group: string; entries: Array<[string, string]> }> {
    const groups: Array<{ group: string; entries: Array<[string, string]> }> = [];
    const scalarEntries: Array<[string, string]> = [];

    for (const [key, val] of Object.entries(report)) {
      if (val == null || key === 'samples' || key === 'triage_samples') continue;
      if (typeof val === 'object' && !Array.isArray(val)) {
        const sub = Object.entries(val as Record<string, unknown>)
          .filter(([, v]) => v != null && typeof v !== 'object')
          .map(([k, v]): [string, string] => [k, String(v)]);
        if (sub.length > 0) {
          groups.push({ group: key, entries: sub });
        }
      } else if (typeof val === 'string' || typeof val === 'number' || typeof val === 'boolean') {
        scalarEntries.push([key, String(val)]);
      }
    }

    if (scalarEntries.length > 0) {
      groups.unshift({ group: 'summary', entries: scalarEntries });
    }
    return groups;
  }

  const benchGroups = $derived(benchReport ? extractBenchMetricGroups(benchReport) : []);

  function isSpanOk(span: GatewaySpanDto): boolean {
    if (typeof span.status_ok === 'boolean') return span.status_ok;
    if (typeof span.status_code === 'number') return span.status_code < 400;
    return true;
  }

  function ratioPct(used: number, max?: number | null): number {
    if (!max || max <= 0) return 0;
    return Math.min(100, Math.max(0, Math.round((used / max) * 100)));
  }

  async function loadGovernanceTab(): Promise<void> {
    loadError = null;
    try {
      const [govRes, tracesRes, benchRes] = await Promise.all([
        fetchGovernanceStatus(),
        fetchGovernanceTraces(),
        fetchBenchLatest()
      ]);
      govStatus = govRes;
      traces = {
        spans: Array.isArray(tracesRes.spans) ? tracesRes.spans : [],
        exported_spans: tracesRes.exported_spans ?? 0,
        dropped_spans: tracesRes.dropped_spans ?? 0
      };
      if (benchRes.available === false) {
        benchAvailable = false;
      } else {
        benchAvailable = true;
      }
      benchReport = benchRes.report ?? null;
    } catch (err) {
      loadError = err instanceof Error ? err.message : String(err);
    }
  }

  let lastTick = -1;
  $effect(() => {
    const tick = refreshTick;
    if (tick !== lastTick) {
      lastTick = tick;
      void loadGovernanceTab();
    }
  });

  async function handleRunBenchmark(): Promise<void> {
    runningBench = true;
    benchErrorNote = null;
    try {
      const res = await triggerBenchRun(selectedSuite);
      benchAvailable = true;
      benchReport = res.report;
      ontoast?.({
        title: `Benchmark suite '${selectedSuite}' completed`,
        variant: res.report.passed === false ? 'warning' : 'success'
      });
    } catch (err) {
      if (err instanceof ApiHttpError && err.status === 503) {
        benchAvailable = false;
        benchErrorNote = 'Bench runner unavailable (HTTP 503): start gateway with bench runner attached or run gw bench.';
        ontoast?.({
          title: 'Bench runner unavailable (503)',
          description: 'Run `gw bench` via CLI or attach an in-process benchmark runner.',
          variant: 'warning'
        });
      } else {
        benchErrorNote = err instanceof Error ? err.message : String(err);
        ontoast?.({
          title: 'Benchmark execution failed',
          description: benchErrorNote,
          variant: 'error'
        });
      }
    } finally {
      runningBench = false;
    }
  }
</script>

<section class="space-y-4" aria-label="Enterprise Governance and Benchmark">
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        Enterprise Governance &amp; DLP Switches
      </h2>
      {#if govStatus?.default_role}
        <Badge variant="neutral" pill={false}>default_role: {govStatus.default_role}</Badge>
      {/if}
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-2.5 text-[0.8125rem]">
      <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
        <div class="text-base-600 dark:text-base-300">Enterprise Master Switch</div>
        <Badge variant={govStatus?.enterprise_enabled ? 'success' : 'neutral'}>
          {govStatus?.enterprise_enabled ? 'enabled' : 'disabled'}
        </Badge>
      </div>

      <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
        <div class="text-base-600 dark:text-base-300">OIDC</div>
        <Badge variant={govStatus?.oidc_enabled ? 'success' : 'neutral'}>
          {govStatus?.oidc_enabled ? 'enabled' : 'disabled'}
        </Badge>
      </div>

      <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
        <div class="text-base-600 dark:text-base-300">Casbin 5-Tuple</div>
        <Badge variant={govStatus?.casbin_enabled ? 'success' : 'neutral'}>
          {govStatus?.casbin_enabled ? 'enforcing' : 'disabled'}
        </Badge>
      </div>

      <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
        <div class="text-base-600 dark:text-base-300">Reversible Pseudonymization</div>
        <div class="flex flex-wrap items-center gap-1.5">
          <Badge variant={govStatus?.pseudonymization_enabled ? 'success' : 'neutral'}>
            {govStatus?.pseudonymization_enabled ? 'active' : 'disabled'}
          </Badge>
          <span class="font-mono text-[0.75rem] text-base-500">
            patterns: {govStatus?.pseudonym_pattern_count ?? 0} (+{govStatus?.approved_dynamic_rules_count ?? 0})
          </span>
        </div>
      </div>

      <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
        <div class="text-base-600 dark:text-base-300">OTLP Tracer</div>
        <div class="flex flex-wrap items-center gap-1.5">
          <Badge variant={govStatus?.otel_enabled ? 'success' : 'neutral'}>
            {govStatus?.otel_enabled ? 'exporting' : 'ring-only'}
          </Badge>
          <span class="font-mono text-[0.75rem] text-base-500">
            {traces.exported_spans} / {traces.dropped_spans}
          </span>
        </div>
      </div>
    </div>
  </div>

  {#if loadError}
    <div class="rounded-2xl border border-red-500/30 bg-red-500/10 p-3 text-[0.8125rem] text-red-700 dark:text-red-200">
      {loadError}
    </div>
  {/if}

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-3">
      3D QuotaLedger Budgets (role × classification × scene)
    </h2>
    {#if !govStatus || govStatus.quotas.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">No 3D quota rules configured.</p>
    {:else}
      <div class="space-y-2.5">
        {#each govStatus.quotas as q (`${q.role}:${q.classification}:${q.workflow_scene ?? q.scene ?? '*'}`)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-2 dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2 text-[0.8125rem]">
              <div class="flex flex-wrap items-center gap-1.5 font-mono">
                <span class="font-medium text-base-950 dark:text-base-0">{q.role}</span>
                <span class="text-base-400">×</span>
                <Badge variant="info" pill={false}>{q.classification}</Badge>
                <span class="text-base-400">×</span>
                <Badge variant="neutral" pill={false}>{q.workflow_scene ?? q.scene ?? '*'}</Badge>
                <span class="text-[0.75rem] text-base-500">({q.window_seconds}s)</span>
              </div>
              <div class="flex flex-wrap items-center gap-3 font-mono text-[0.75rem] text-base-700 dark:text-base-200">
                <span>{q.used_tokens} / {q.max_tokens ?? '∞'}</span>
                <span>
                  ${q.used_cost_usd.toFixed(4)} / {q.max_cost_usd != null ? `$${q.max_cost_usd.toFixed(4)}` : '∞'}
                </span>
              </div>
            </div>
            <div class="h-1.5 w-full overflow-hidden rounded-full bg-base-200 dark:bg-base-800">
              <div
                class="h-full rounded-full bg-base-900 dark:bg-base-0"
                style={`width: ${ratioPct(q.used_tokens, q.max_tokens)}%`}
              ></div>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex items-center gap-2">
        <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
          Agentic-Gateway-Bench
        </h2>
        {#if !benchAvailable}
          <Badge variant="warning">Bench runner unavailable</Badge>
        {:else if benchReport}
          <Badge variant={benchReport.passed === false ? 'error' : 'success'}>
            {benchReport.passed === false ? 'failed' : 'passed'}
          </Badge>
        {/if}
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <Select
          compact
          ariaLabel="Select benchmark suite"
          bind:value={selectedSuite}
          options={suiteOptions}
        />
        <Button size="sm" variant="primary" loading={runningBench} onclick={handleRunBenchmark}>
          Run Benchmark
        </Button>
      </div>
    </div>

    {#if benchErrorNote}
      <div class="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-[0.8125rem] text-amber-800 dark:text-amber-200">
        {benchErrorNote}
      </div>
    {/if}

    {#if benchReport}
      <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
        {#each benchGroups as section (section.group)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-1.5 dark:border-base-850 dark:bg-base-950/60">
            <div class="font-mono text-[0.75rem] font-medium uppercase text-base-500">
              {section.group}
            </div>
            <dl class="grid grid-cols-1 gap-1 m-0 text-[0.8125rem]">
              {#each section.entries as [k, v] (k)}
                <div class="flex items-center justify-between gap-2 font-mono text-[0.75rem]">
                  <dt class="text-base-600 dark:text-base-300">{k}</dt>
                  <dd class="m-0 font-medium text-base-950 dark:text-base-0">{v}</dd>
                </div>
              {/each}
            </dl>
          </div>
        {/each}
      </div>
    {:else if !benchErrorNote}
      <p class="text-[0.8125rem] text-base-500 m-0">
        No benchmark report loaded yet. Select a suite and click "Run Benchmark".
      </p>
    {/if}
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        Scrubbed OpenTelemetry Audit Spans
      </h2>
      <span class="font-mono text-[0.75rem] text-base-500">
        exported: {traces.exported_spans} · dropped: {traces.dropped_spans}
      </span>
    </div>

    {#if traces.spans.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">No recent OpenTelemetry audit spans.</p>
    {:else}
      <div class="space-y-2">
        {#each traces.spans as span (`${span.trace_id}:${span.span_id}`)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-1.5 dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div class="flex items-center gap-2">
                <span class="font-mono text-[0.8125rem] font-medium text-base-950 dark:text-base-0">
                  {span.name}
                </span>
                <Badge variant={isSpanOk(span) ? 'success' : 'error'}>
                  {isSpanOk(span) ? 'ok' : 'error'}
                </Badge>
              </div>
              <span class="font-mono text-[0.75rem] text-base-500">trace: {span.trace_id}</span>
            </div>
            {#if normalizeSpanAttributes(span.attributes).length > 0}
              <div class="flex flex-wrap gap-1.5">
                {#each normalizeSpanAttributes(span.attributes) as [k, v] (k)}
                  <Badge variant="neutral" pill={false}>{k}={v}</Badge>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>
</section>
