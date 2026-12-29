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
    type GovernanceStatusResponse,
    type GovernanceTracesResponse
  } from '../lib/api.js';
  import {
    extractBenchMetricGroups,
    extractTriageSamples,
    isSpanOk,
    ratioPct
  } from '../lib/m3-ui-helpers.js';
  import BenchTriageSamplesTable from './BenchTriageSamplesTable.svelte';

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
    { value: 'all', label: 'All Suites (all)' },
    { value: 'triage', label: 'L3 Shadow Replay (triage)' },
    { value: 'exp-a', label: 'Experiment A — Exoskeleton (exp-a)' },
    { value: 'exp-b', label: 'Experiment B — Chaos HIR (exp-b)' },
    { value: 'exp-c', label: 'Experiment C — 64x SSE DLP (exp-c)' }
  ];

  const governanceSwitches = $derived([
    {
      label: 'Enterprise Master Switch',
      active: Boolean(govStatus?.enterprise_enabled),
      badge: govStatus?.enterprise_enabled ? 'enabled' : 'disabled',
      meta: null
    },
    {
      label: 'OIDC',
      active: Boolean(govStatus?.oidc_enabled),
      badge: govStatus?.oidc_enabled ? 'enabled' : 'disabled',
      meta: null
    },
    {
      label: 'Casbin 5-Tuple',
      active: Boolean(govStatus?.casbin_enabled),
      badge: govStatus?.casbin_enabled ? 'enforcing' : 'disabled',
      meta: null
    },
    {
      label: 'Reversible Pseudonymization',
      active: Boolean(govStatus?.pseudonymization_enabled),
      badge: govStatus?.pseudonymization_enabled ? 'active' : 'disabled',
      meta: `patterns: ${govStatus?.pseudonym_pattern_count ?? 0} (+${govStatus?.approved_dynamic_rules_count ?? 0})`
    },
    {
      label: 'OTLP Tracer',
      active: Boolean(govStatus?.otel_enabled),
      badge: govStatus?.otel_enabled ? 'exporting' : 'ring-only',
      meta: `${traces.exported_spans} / ${traces.dropped_spans}`
    }
  ]);

  const benchGroups = $derived(benchReport ? extractBenchMetricGroups(benchReport) : []);
  const triageSamples = $derived(extractTriageSamples(benchReport));
  const normalizedQuotas = $derived(
    (govStatus?.quotas ?? []).map((q) => {
      const sceneLabel = q.workflow_scene ?? q.scene ?? '*';
      return {
        q,
        sceneLabel,
        pct: ratioPct(q.used_tokens, q.max_tokens),
        key: `${q.role}:${q.classification}:${sceneLabel}`
      };
    })
  );
  const normalizedSpans = $derived(
    traces.spans.map((span) => ({
      span,
      ok: isSpanOk(span),
      attrs: normalizeSpanAttributes(span.attributes)
    }))
  );

  async function loadBenchLatestSafe(): Promise<void> {
    try {
      const benchRes = await fetchBenchLatest();
      benchAvailable = benchRes.available !== false;
      benchReport = benchRes.report ?? null;
    } catch (err) {
      benchAvailable = false;
      benchReport = null;
      if (!(err instanceof ApiHttpError && (err.status === 503 || err.status === 404))) {
        benchErrorNote = err instanceof Error ? err.message : String(err);
      }
    }
  }

  async function loadGovernanceCore(): Promise<void> {
    try {
      const [govRes, tracesRes] = await Promise.all([
        fetchGovernanceStatus(),
        fetchGovernanceTraces()
      ]);
      govStatus = govRes;
      traces = {
        spans: Array.isArray(tracesRes.spans) ? tracesRes.spans : [],
        exported_spans: tracesRes.exported_spans ?? 0,
        dropped_spans: tracesRes.dropped_spans ?? 0
      };
    } catch (err) {
      loadError = err instanceof Error ? err.message : String(err);
    }
  }

  async function loadGovernanceTab(): Promise<void> {
    loadError = null;
    await Promise.all([loadGovernanceCore(), loadBenchLatestSafe()]);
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
      if (err instanceof ApiHttpError && (err.status === 503 || err.status === 404)) {
        benchAvailable = false;
        benchErrorNote = `Bench runner unavailable (HTTP ${err.status}): start gateway with bench runner attached or run gw bench.`;
        ontoast?.({
          title: `Bench runner unavailable (${err.status})`,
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
      {#each governanceSwitches as sw (sw.label)}
        <div class="rounded-xl border border-base-100 bg-base-50/60 p-3 space-y-1 dark:border-base-850 dark:bg-base-950/60">
          <div class="text-base-600 dark:text-base-300">{sw.label}</div>
          <div class="flex flex-wrap items-center gap-1.5">
            <Badge variant={sw.active ? 'success' : 'neutral'}>{sw.badge}</Badge>
            {#if sw.meta}
              <span class="font-mono text-[0.75rem] text-base-500">{sw.meta}</span>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  </div>

  {#if loadError}
    <div
      role="alert"
      class="rounded-2xl border border-red-500/30 bg-red-500/10 p-3 text-[0.8125rem] text-red-700 dark:text-red-200"
    >
      {loadError}
    </div>
  {/if}

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-3">
      3D QuotaLedger Budgets (role × classification × scene)
    </h2>
    {#if normalizedQuotas.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">No 3D quota rules configured.</p>
    {:else}
      <div class="space-y-2.5">
        {#each normalizedQuotas as item (item.key)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-2 dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2 text-[0.8125rem]">
              <div class="flex flex-wrap items-center gap-1.5 font-mono">
                <span class="font-medium text-base-950 dark:text-base-0">{item.q.role}</span>
                <span class="text-base-400">×</span>
                <Badge variant="info" pill={false}>{item.q.classification}</Badge>
                <span class="text-base-400">×</span>
                <Badge variant="neutral" pill={false}>{item.sceneLabel}</Badge>
                <span class="text-[0.75rem] text-base-500">({item.q.window_seconds}s)</span>
              </div>
              <div class="flex flex-wrap items-center gap-3 font-mono text-[0.75rem] text-base-700 dark:text-base-200">
                <span>{item.q.used_tokens} / {item.q.max_tokens ?? '∞'}</span>
                <span>
                  ${item.q.used_cost_usd.toFixed(4)} / {item.q.max_cost_usd != null ? `$${item.q.max_cost_usd.toFixed(4)}` : '∞'}
                </span>
              </div>
            </div>
            <div
              role="progressbar"
              aria-label={`Token quota usage for ${item.q.role} ${item.q.classification} ${item.sceneLabel}`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={item.pct}
              class="h-1.5 w-full overflow-hidden rounded-full bg-base-200 dark:bg-base-800"
            >
              <div
                class="h-full rounded-full bg-base-900 dark:bg-base-0"
                style={`width: ${item.pct}%`}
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
      <div
        role="alert"
        class="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-[0.8125rem] text-amber-800 dark:text-amber-200"
      >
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
      <BenchTriageSamplesTable samples={triageSamples} />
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

    {#if normalizedSpans.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">No recent OpenTelemetry audit spans.</p>
    {:else}
      <div class="space-y-2">
        {#each normalizedSpans as item (`${item.span.trace_id}:${item.span.span_id}`)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-1.5 dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div class="flex items-center gap-2">
                <span class="font-mono text-[0.8125rem] font-medium text-base-950 dark:text-base-0">
                  {item.span.name}
                </span>
                <Badge variant={item.ok ? 'success' : 'error'}>
                  {item.ok ? 'ok' : 'error'}
                </Badge>
              </div>
              <span class="font-mono text-[0.75rem] text-base-500">trace: {item.span.trace_id}</span>
            </div>
            {#if item.attrs.length > 0}
              <div class="flex flex-wrap gap-1.5">
                {#each item.attrs as [k, v] (k)}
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
