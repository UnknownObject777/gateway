<script lang="ts">
  import type { ToastMessage } from '@gateway/ui';
  import { Badge, Button, Select } from '@gateway/ui/primitives';
  import { ProposalApprovalCard } from '@gateway/ui/agentic';
  import {
    approveBotProposal,
    fetchBotProposals,
    fetchBotsStatus,
    rejectBotProposal,
    runScavengerCycle,
    type BotProposalDto,
    type BotsStatusResponse
  } from '../lib/api.js';
  import {
    buildProposalApprovalCardLabels,
    formatBotKind,
    formatMessage,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';
  import { parseProposalFilterStatus, type ProposalFilterStatus } from '../lib/m3-ui-helpers.js';

  interface Props {
    refreshTick?: number;
    locale?: ConsoleLocale;
    ontoast?: (toast: Omit<ToastMessage, 'id'>) => void;
  }

  let { refreshTick = 0, locale = 'en', ontoast }: Props = $props();
  const catalog = $derived(getCatalog(locale));
  const t = $derived(catalog.m3.bots);
  const proposalLabels = $derived(buildProposalApprovalCardLabels(locale));

  let status = $state<BotsStatusResponse | null>(null);
  let proposals = $state<BotProposalDto[]>([]);
  let selectedBot = $state('');
  let statusFilter = $state<ProposalFilterStatus>('');
  let loading = $state(false);
  let runningCycle = $state(false);
  let loadError = $state<string | null>(null);

  const botOptions = $derived([
    { value: '', label: t.allBots },
    ...(
      [
        'flywheel_eval',
        'sre_finops',
        'skill_smith',
        'secops_auditor',
        'memory_gardener'
      ] as const
    ).map((bot) => ({
      value: bot,
      label: formatBotKind(locale, bot)
    }))
  ]);

  const statusFilterOptions = $derived([
    { value: '', label: t.allProposals },
    { value: 'pending', label: catalog.enums.proposalStatus.pending },
    { value: 'approved', label: catalog.enums.proposalStatus.approved },
    { value: 'rejected', label: catalog.enums.proposalStatus.rejected }
  ]);

  async function loadProposals(): Promise<void> {
    const res = await fetchBotProposals(statusFilter);
    proposals = Array.isArray(res.proposals) ? res.proposals : [];
  }

  async function loadBotsTab(): Promise<void> {
    loading = true;
    loadError = null;
    try {
      const [statusRes] = await Promise.all([fetchBotsStatus(), loadProposals()]);
      status = statusRes;
    } catch (err) {
      loadError = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  let lastTick = -1;
  $effect(() => {
    const tick = refreshTick;
    if (tick !== lastTick) {
      lastTick = tick;
      void loadBotsTab();
    }
  });

  async function handleStatusFilterChange(next: string): Promise<void> {
    statusFilter = parseProposalFilterStatus(next);
    try {
      await loadProposals();
    } catch (err) {
      ontoast?.({
        title: t.filterFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }

  async function handleRunCycle(): Promise<void> {
    runningCycle = true;
    try {
      const payload = selectedBot ? { bot: selectedBot } : {};
      const report = await runScavengerCycle(payload);
      ontoast?.({
        title: report.deferred_by_load
          ? t.cycleDeferredToast
          : formatMessage(t.cycleCompletedTemplate, { count: report.runs.length }),
        variant: report.deferred_by_load ? 'warning' : 'success'
      });
      await loadBotsTab();
    } catch (err) {
      ontoast?.({
        title: t.cycleFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    } finally {
      runningCycle = false;
    }
  }

  async function handleApprove(id: string): Promise<void> {
    try {
      const updated = await approveBotProposal(id);
      proposals = proposals.map((p) => (p.id === id ? updated : p));
      ontoast?.({ title: formatMessage(t.approvedToastTemplate, { id }), variant: 'success' });
      await loadBotsTab();
    } catch (err) {
      ontoast?.({
        title: t.approveFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }

  async function handleReject(id: string): Promise<void> {
    try {
      const updated = await rejectBotProposal(id, { reason: 'Rejected in Gateway Console' });
      proposals = proposals.map((p) => (p.id === id ? updated : p));
      ontoast?.({ title: formatMessage(t.rejectedToastTemplate, { id }), variant: 'warning' });
      await loadBotsTab();
    } catch (err) {
      ontoast?.({
        title: t.rejectFailedToast,
        description: err instanceof Error ? err.message : String(err),
        variant: 'error'
      });
    }
  }
</script>

<section class="space-y-4" aria-label={t.sectionAriaLabel}>
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 space-y-3 dark:border-base-850 dark:bg-base-900">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <div class="space-y-1">
        <div class="flex flex-wrap items-center gap-2">
          <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
            {t.policyHeading}
          </h2>
          {#if status}
            <Badge variant={status.can_scavenge ? 'success' : 'warning'}>
              {status.can_scavenge ? t.canScavengeReady : t.canScavengeDeferred}
            </Badge>
            {#if status.enabled === false}
              <Badge variant="neutral">{t.disabledBadge}</Badge>
            {/if}
          {/if}
        </div>
        <div class="flex flex-wrap items-center gap-4 text-[0.75rem] font-mono text-base-500">
          <span>
            {formatMessage(t.inflightRequestsTemplate, { count: status?.inflight_requests ?? 0 })}
          </span>
          <span>
            {formatMessage(t.droppedEventsTemplate, { count: status?.dropped_events ?? 0 })}
          </span>
          {#if status?.queued_events != null}
            <span>{formatMessage(t.queuedEventsTemplate, { count: status.queued_events })}</span>
          {/if}
          {#if status?.pending_proposals != null}
            <span>
              {formatMessage(t.pendingProposalsTemplate, { count: status.pending_proposals })}
            </span>
          {/if}
        </div>
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <Select
          compact
          ariaLabel={t.selectBotAriaLabel}
          bind:value={selectedBot}
          options={botOptions}
        />
        <Button size="sm" variant="primary" loading={runningCycle} onclick={handleRunCycle}>
          {t.runCycleButton}
        </Button>
      </div>
    </div>

    {#if status?.latest_morning_brief}
      <div class="rounded-2xl border border-blue-500/25 bg-blue-500/10 p-3.5 space-y-1.5">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <span class="text-[0.8125rem] font-medium text-base-950 dark:text-base-0">
            {status.latest_morning_brief.headline}
          </span>
          <Badge variant="info" pill={false}>{t.morningBriefBadge}</Badge>
        </div>
        <div class="flex flex-wrap items-center gap-4 font-mono text-[0.75rem] text-base-700 dark:text-base-200">
          <span>
            {formatMessage(t.briefPrunedBlackboardTemplate, {
              count: status.latest_morning_brief.pruned_blackboard_entries
            })}
          </span>
          <span>
            {formatMessage(t.briefStaleMemoriesTemplate, {
              count: status.latest_morning_brief.stale_memories_marked
            })}
          </span>
          <span>
            {formatMessage(t.briefCompletedCardsTemplate, {
              count: status.latest_morning_brief.completed_cards_processed
            })}
          </span>
          <span>
            {formatMessage(t.briefPendingProposalsTemplate, {
              count: status.latest_morning_brief.pending_proposals_count
            })}
          </span>
          <span>
            {formatMessage(t.briefAlerts24hTemplate, {
              count: status.latest_morning_brief.total_alerts_last_24h
            })}
          </span>
        </div>
        {#if status.latest_morning_brief.broken_anchor_paths.length > 0}
          <div class="font-mono text-[0.75rem] text-base-600 dark:text-base-300">
            {formatMessage(t.briefBrokenAnchorsTemplate, {
              paths: status.latest_morning_brief.broken_anchor_paths.join(', ')
            })}
          </div>
        {/if}
      </div>
    {/if}
  </div>

  {#if loadError}
    <div
      role="alert"
      class="rounded-2xl border border-red-500/30 bg-red-500/10 p-3 text-[0.8125rem] text-red-700 dark:text-red-200"
    >
      {loadError}
    </div>
  {/if}

  <div class="space-y-3">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0">
        {formatMessage(t.queueHeadingTemplate, { count: proposals.length })}
      </h2>
      <div class="flex items-center gap-2">
        <Select
          compact
          ariaLabel={t.filterStatusAriaLabel}
          value={statusFilter}
          onchange={(val) => void handleStatusFilterChange(val)}
          options={statusFilterOptions}
        />
      </div>
    </div>

    {#if proposals.length === 0}
      <div class="rounded-2xl border border-base-100 bg-base-0 p-4 text-[0.8125rem] text-base-500 dark:border-base-850 dark:bg-base-900">
        {loading ? t.loadingProposals : t.emptyProposals}
      </div>
    {:else}
      <div class="space-y-3">
        {#each proposals as proposal (proposal.id)}
          <ProposalApprovalCard
            {proposal}
            labels={proposalLabels}
            onapprove={(id) => void handleApprove(id)}
            onreject={(id) => void handleReject(id)}
          />
        {/each}
      </div>
    {/if}
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-3">
      {t.recentRunsHeading}
    </h2>
    <div class="overflow-x-auto">
      <table class="w-full border-collapse text-[0.8125rem]">
        <thead>
          <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
            <th class="py-2 pr-3 font-medium">{t.colBot}</th>
            <th class="py-2 pr-3 font-medium">{t.colState}</th>
            <th class="py-2 pr-3 font-medium">{t.colCounts}</th>
            <th class="py-2 font-medium">{t.colSummary}</th>
          </tr>
        </thead>
        <tbody>
          {#if !status || status.recent_runs.length === 0}
            <tr>
              <td colspan="4" class="py-3 text-base-500">{t.emptyRuns}</td>
            </tr>
          {:else}
            {#each status.recent_runs as run (run.id)}
              <tr class="border-b border-base-100/70 dark:border-base-850/70">
                <td class="py-2 pr-3 font-mono text-[0.75rem]">
                  {formatBotKind(locale, run.bot_kind)}
                </td>
                <td class="py-2 pr-3">
                  <Badge variant={run.deferred_by_load ? 'warning' : 'success'}>
                    {run.deferred_by_load ? t.stateDeferred : t.stateCompleted}
                  </Badge>
                </td>
                <td class="py-2 pr-3 font-mono text-[0.75rem]">
                  {run.events_processed} / {run.proposals_created} / {run.alerts_raised}
                </td>
                <td class="py-2 text-base-700 dark:text-base-200">{run.summary}</td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>
</section>
