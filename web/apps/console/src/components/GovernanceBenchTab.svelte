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
    formatMessage,
    formatProjectClassification,
    formatWorkflowScene,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';
  import {
    extractBenchMetricGroups,
    extractTriageSamples,
    isSpanOk,
    ratioPct
  } from '../lib/m3-ui-helpers.js';
  import BenchTriageSamplesTable from './BenchTriageSamplesTable.svelte';

  interface Props {
    refreshTick?: number;
    locale?: ConsoleLocale;
    ontoast?: (toast: Omit<ToastMessage, 'id'>) => void;
  }

  let { refreshTick = 0, locale = 'en', ontoast }: Props = $props();
  const t = $derived(getCatalog(locale).m3.governance);

  let govStatus = $state<GovernanceStatusResponse | null>(null);
  let traces = $state<GovernanceTracesResponse>({
    spans: [],
    exported_spans: 0,
    dropped_spans: 0
  });
  let benchReport = $state<BenchReportSummary | null>(null);
  let benchAvailable = $state(true);
  let benchErrorStatus = $state<number | null>(null);
  let benchErrorRaw = $state<string | null>(null);
  let selectedSuite = $state<BenchSuiteId>('all');
  let runningBench = $state(false);
  let loadError = $state<string | null>(null);

  const benchErrorNote = $derived.by(() => {
    if (benchErrorStatus !== null) {
      return formatMessage(t.benchUnavailableAlertTemplate, { status: benchErrorStatus });
    }
    return benchErrorRaw;
  });

  const suiteOptions = $derived<Array<{ value: BenchSuiteId; label: string }>>([
    { value: 'all', label: t.suiteAll },
    { value: 'triage', label: t.suiteTriage },
    { value: 'exp-a', label: t.suiteExpA },
    { value: 'exp-b', label: t.suiteExpB },
    { value: 'exp-c', label: t.suiteExpC }
  ]);

  const governanceSwitches = $derived([
    {
      id: 'enterprise',
      label: t.switchEnterprise,
      active: Boolean(govStatus?.enterprise_enabled),
      badge: govStatus?.enterprise_enabled ? t.badgeEnabled : t.badgeDisabled,
      meta: null
    },
    {
      id: 'oidc',
      label: t.switchOidc,
      active: Boolean(govStatus?.oidc_enabled),
      badge: govStatus?.oidc_enabled ? t.badgeEnabled : t.badgeDisabled,
      meta: null
    },
    {
      id: 'casbin',
      label: t.switchCasbin,
      active: Boolean(govStatus?.casbin_enabled),
      badge: govStatus?.casbin_enabled ? t.badgeEnforcing : t.badgeDisabled,
      meta: null
    },
    {
      id: 'pseudonymization',
      label: t.switchPseudonymization,
      active: Boolean(govStatus?.pseudonymization_enabled),
      badge: govStatus?.pseudonymization_enabled ? t.badgeActive : t.badgeDisabled,
      meta: formatMessage(t.patternsMetaTemplate, {
        base: govStatus?.pseudonym_pattern_count ?? 0,
        dynamic: govStatus?.approved_dynamic_rules_count ?? 0
      })
    },
    {
      id: 'otel',
      label: t.switchOtel,
      active: Boolean(govStatus?.otel_enabled),
      badge: govStatus?.otel_enabled ? t.badgeExporting : t.badgeRingOnly,
      meta: `${traces.exported_spans} / ${traces.dropped_spans}`
    }
  ]);

  const benchGroups = $derived(benchReport ? extractBenchMetricGroups(benchReport, locale) : []);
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
        benchErrorRaw = err instanceof Error ? err.message : String(err);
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
    benchErrorStatus = null;
    benchErrorRaw = null;
    try {
      const res = await triggerBenchRun(selectedSuite);
      benchAvailable = true;
      benchReport = res.report;
      ontoast?.({
        title: formatMessage(t.benchCompletedToastTemplate, { suite: selectedSuite }),
        variant: res.report.passed === false ? 'warning' : 'success'
      });
    } catch (err) {
      if (err instanceof ApiHttpError && (err.status === 503 || err.status === 404)) {
        benchAvailable = false;
        benchErrorStatus = err.status;
        ontoast?.({
          title: formatMessage(t.benchUnavailableToastTemplate, { status: err.status }),
          description: t.benchUnavailableToastDesc,
          variant: 'warning'
        });
      } else {
        benchErrorRaw = err instanceof Error ? err.message : String(err);
        ontoast?.({
          title: t.benchFailedToast,
          description: benchErrorRaw,
          variant: 'error'
        });
      }
    } finally {
      runningBench = false;
    }
  }
</script>

<section class="space-y-4" aria-label={t.sectionAriaLabel}>
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {t.switchesHeading}
      </h2>
      {#if govStatus?.default_role}
        <Badge variant="neutral" pill={false}>
          {formatMessage(t.defaultRoleTemplate, { role: govStatus.default_role })}
        </Badge>
      {/if}
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-2.5 text-[0.8125rem]">
      {#each governanceSwitches as sw (sw.id)}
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
      {t.quotasHeading}
    </h2>
    {#if normalizedQuotas.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">{t.emptyQuotas}</p>
    {:else}
      <div class="space-y-2.5">
        {#each normalizedQuotas as item (item.key)}
          <div class="rounded-xl border border-base-100 bg-base-50/50 p-3 space-y-2 dark:border-base-850 dark:bg-base-950/60">
            <div class="flex flex-wrap items-center justify-between gap-2 text-[0.8125rem]">
              <div class="flex flex-wrap items-center gap-1.5 font-mono">
                <span class="font-medium text-base-950 dark:text-base-0">{item.q.role}</span>
                <span class="text-base-400">×</span>
                <Badge variant="info" pill={false}>
                  {formatProjectClassification(locale, item.q.classification)}
                </Badge>
                <span class="text-base-400">×</span>
                <Badge variant="neutral" pill={false}>
                  {formatWorkflowScene(locale, item.sceneLabel)}
                </Badge>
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
              aria-label={formatMessage(t.quotaProgressAriaTemplate, {
                role: item.q.role,
                classification: formatProjectClassification(locale, item.q.classification),
                scene: formatWorkflowScene(locale, item.sceneLabel)
              })}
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
          {t.benchHeading}
        </h2>
        {#if !benchAvailable}
          <Badge variant="warning">{t.benchUnavailableBadge}</Badge>
        {:else if benchReport}
          <Badge variant={benchReport.passed === false ? 'error' : 'success'}>
            {benchReport.passed === false ? t.benchFailed : t.benchPassed}
          </Badge>
        {/if}
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <Select
          compact
          ariaLabel={t.selectSuiteAriaLabel}
          bind:value={selectedSuite}
          options={suiteOptions}
        />
        <Button size="sm" variant="primary" loading={runningBench} onclick={handleRunBenchmark}>
          {t.runBenchButton}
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
      <BenchTriageSamplesTable samples={triageSamples} {locale} />
    {:else if !benchErrorNote}
      <p class="text-[0.8125rem] text-base-500 m-0">{t.emptyBench}</p>
    {/if}
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {t.otelHeading}
      </h2>
      <span class="font-mono text-[0.75rem] text-base-500">
        {formatMessage(t.otelCountersTemplate, {
          exported: traces.exported_spans,
          dropped: traces.dropped_spans
        })}
      </span>
    </div>

    {#if normalizedSpans.length === 0}
      <p class="text-[0.8125rem] text-base-500 m-0">{t.emptySpans}</p>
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
                  {item.ok ? t.spanOk : t.spanError}
                </Badge>
              </div>
              <span class="font-mono text-[0.75rem] text-base-500">
                {formatMessage(t.traceIdTemplate, { id: item.span.trace_id })}
              </span>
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
