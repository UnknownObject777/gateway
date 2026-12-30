import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import App from '../src/App.svelte';
import { en } from '../src/lib/i18n/en.js';
import { zhCN } from '../src/lib/i18n/zh-CN.js';
import { createM3FetchMock, type M3MockController } from './m3-fixtures.js';

describe('@gateway/console M3 Governance Tabs', () => {
  let controller: M3MockController;

  beforeEach(() => {
    localStorage.clear();
    document.documentElement.className = 'light';
    document.documentElement.lang = 'en';
    document.title = '';
    vi.spyOn(window.navigator, 'language', 'get').mockReturnValue('en-US');
    vi.spyOn(window.navigator, 'languages', 'get').mockReturnValue(['en-US']);
    controller = createM3FetchMock();
    vi.stubGlobal('fetch', controller.fetchMock);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('switches across all 6 sidebar tabs with accessible aria-current states', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    const tabNames = [
      'Thin Kanban',
      'Compute Tracks',
      'Models & MCP',
      'Memory & Blackboard',
      'Scavenger Bots',
      'Governance & Bench'
    ];

    for (const name of tabNames) {
      const btn = screen.getByRole('button', { name });
      await fireEvent.click(btn);
      expect(btn).toHaveAttribute('aria-current', 'page');
    }
  });

  it('renders Memory & Blackboard stats, filters entries, and submits memory + blackboard broadcasts', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Memory & Blackboard' }));

    await waitFor(() => {
      expect(screen.getByText('SQLite WAL busy_timeout ordering')).toBeInTheDocument();
    });
    expect(screen.getByText('Active Memories')).toBeInTheDocument();
    expect(screen.getByText('Stale Memories')).toBeInTheDocument();
    expect(screen.getByText('Active Blackboard')).toBeInTheDocument();
    expect(screen.getByText('Archived Blackboard')).toBeInTheDocument();
    expect(
      screen.getByText('Mounted /api/memory/entries and /api/bots/proposals loopback routes')
    ).toBeInTheDocument();

    await fireEvent.input(screen.getByLabelText('Search memories'), {
      target: { value: 'WAL' }
    });
    await fireEvent.change(screen.getByLabelText('Filter classification'), {
      target: { value: 'internal_L2' }
    });
    await fireEvent.change(screen.getByLabelText('Filter memory kind'), {
      target: { value: 'pitfall' }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Search' }));

    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        expect.stringContaining('/api/memory/entries?q=WAL&classification=internal_L2&kind=pitfall')
      );
    });

    await fireEvent.click(screen.getByRole('button', { name: 'Reset' }));

    await fireEvent.input(screen.getByLabelText('Memory Title'), {
      target: { value: 'Avoid raw hex in Svelte views' }
    });
    await fireEvent.input(screen.getByLabelText('Trigger Condition'), {
      target: { value: 'Authoring @gateway/console tabs' }
    });
    await fireEvent.input(screen.getByLabelText('Recommended Fix'), {
      target: { value: 'Use base-0..1000 semantic tokens exclusively' }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Record Memory' }));

    await waitFor(() => {
      expect(screen.getByText('Avoid raw hex in Svelte views')).toBeInTheDocument();
    });

    await fireEvent.input(screen.getByLabelText('Worktree ID'), {
      target: { value: 'wt-m3-t4-console' }
    });
    await fireEvent.input(screen.getByLabelText('Broadcast Summary'), {
      target: { value: 'Added 3 M3 governance tabs in App.svelte' }
    });
    await fireEvent.input(screen.getByLabelText('Affected Paths'), {
      target: { value: 'web/apps/console/src/App.svelte' }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Post Broadcast' }));

    await waitFor(() => {
      expect(screen.getByText('Added 3 M3 governance tabs in App.svelte')).toBeInTheDocument();
    });
  });

  it('renders Scavenger Bots ProposalApprovalCard items and triggers approve/reject and Run Scavenger Cycle', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Scavenger Bots' }));

    await waitFor(() => {
      expect(screen.getByText('Add internal billing token pattern')).toBeInTheDocument();
    });
    expect(screen.getByText('Overnight Memory Gardener sweep clean')).toBeInTheDocument();
    expect(screen.getByText('Pruned 2 expired blackboard broadcasts')).toBeInTheDocument();

    await fireEvent.change(screen.getByLabelText('Select Scavenger Bot'), {
      target: { value: 'secops_auditor' }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Run Scavenger Cycle' }));

    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        '/api/bots/run',
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ bot: 'secops_auditor' })
        })
      );
    });

    await fireEvent.click(screen.getByRole('button', { name: 'Approve' }));
    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        '/api/bots/proposals/prop_01/approve',
        expect.objectContaining({ method: 'POST' })
      );
    });
    await waitFor(() => {
      expect(screen.getByText('approved')).toBeInTheDocument();
    });
  });

  it('accepts bare ProposalItem[] arrays from GET /api/bots/proposals, filters by status, and rejects proposals', async () => {
    controller.setBareProposalsArray(true);
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Scavenger Bots' }));
    await waitFor(() => {
      expect(screen.getByText('Add internal billing token pattern')).toBeInTheDocument();
    });

    await fireEvent.change(screen.getByLabelText('Filter proposal status'), {
      target: { value: 'pending' }
    });
    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith('/api/bots/proposals?status=pending');
    });

    await fireEvent.click(screen.getByRole('button', { name: 'Reject' }));
    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        '/api/bots/proposals/prop_01/reject',
        expect.objectContaining({ method: 'POST' })
      );
    });
  });

  it('renders Governance & Bench switches, ARIA quota progressbar, OTel spans, and canonical exp-c benchmark trigger', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Governance & Bench' }));

    await waitFor(() => {
      expect(screen.getByText('24500 / 100000')).toBeInTheDocument();
    });
    expect(screen.getByText('Enterprise Master Switch')).toBeInTheDocument();
    expect(screen.getByText('Casbin 5-Tuple')).toBeInTheDocument();
    expect(screen.getByText(/Reversible Pseudonymization/)).toBeInTheDocument();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '25');
    expect(screen.getByText('gw.proxy.chat_completions')).toBeInTheDocument();
    expect(screen.getByText(/pseudonymized_allow/)).toBeInTheDocument();
    expect(screen.getByText('gw.enterprise.sluice_gate')).toBeInTheDocument();

    // 6-field TriageRecordOutput sample table renders when triage_replay.samples is non-empty
    const sampleTable = screen.getByRole('table', { name: 'L3 TriageRecordOutput samples' });
    expect(sampleTable).toBeInTheDocument();
    expect(sampleTable).toHaveTextContent('signal_type');
    expect(sampleTable).toHaveTextContent('classification');
    expect(sampleTable).toHaveTextContent('workflow_scene');
    expect(sampleTable).toHaveTextContent('harness_lock');
    expect(sampleTable).toHaveTextContent('recommended_tier');
    expect(sampleTable).toHaveTextContent('guard_signals');
    expect(sampleTable).toHaveTextContent('subagent_turn');
    expect(sampleTable).toHaveTextContent('lock_file_edit');
    expect(sampleTable).toHaveTextContent('private_elastic');
    expect(sampleTable).toHaveTextContent('foldable_log');

    await fireEvent.change(screen.getByLabelText('Select benchmark suite'), {
      target: { value: 'exp-c' }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Run Benchmark' }));

    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        '/api/bench/run',
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ suite: 'exp-c' })
        })
      );
    });
    await waitFor(() => {
      expect(screen.getByText(/hir_per_10_tasks/)).toBeInTheDocument();
    });
  });

  it('isolates GET /api/bench/latest HTTP 503 so governance status and OTel traces still render cleanly', async () => {
    controller.setBenchUnavailable(true);
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    await fireEvent.click(screen.getByRole('button', { name: 'Governance & Bench' }));

    await waitFor(() => {
      expect(screen.getByText('24500 / 100000')).toBeInTheDocument();
    });
    expect(screen.getByText('Enterprise Master Switch')).toBeInTheDocument();
    expect(screen.getByText('gw.proxy.chat_completions')).toBeInTheDocument();
    expect(screen.getByText('Bench runner unavailable')).toBeInTheDocument();

    await fireEvent.click(screen.getByRole('button', { name: 'Run Benchmark' }));
    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent(/Bench runner unavailable \(HTTP 503\)/);
      expect(screen.getByText('Bench runner unavailable (503)')).toBeInTheDocument();
    });
  });

  it('switches M3 Memory, Scavenger Bots (ProposalApprovalCard), and Governance & Bench tabs live between en and zh-CN while preserving canonical wire values', async () => {
    render(App);
    await waitFor(() => expect(screen.getByText('status: ok')).toBeInTheDocument());

    const localeSelect = screen.getByRole('combobox', {
      name: en.shell.languageAriaLabel
    }) as HTMLSelectElement;
    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });

    // 1. Memory & Blackboard in zh-CN (including localized MemoryKind badge & filter options)
    await fireEvent.click(screen.getByRole('button', { name: zhCN.nav.memory }));
    await waitFor(() => {
      expect(screen.getByText('SQLite WAL busy_timeout ordering')).toBeInTheDocument();
    });
    expect(screen.getByText(zhCN.m3.memory.activeMemories)).toBeInTheDocument();
    expect(screen.getByText(zhCN.m3.memory.entriesHeading)).toBeInTheDocument();
    expect(screen.getByText(zhCN.m3.blackboard.activeHeading)).toBeInTheDocument();
    expect(screen.getAllByText('避坑经验 (pitfall)').length).toBeGreaterThan(0);

    await fireEvent.change(screen.getByLabelText(zhCN.m3.memory.filterClassificationAriaLabel), {
      target: { value: 'internal_L2' }
    });
    await fireEvent.change(screen.getByLabelText(zhCN.m3.memory.filterKindAriaLabel), {
      target: { value: 'pitfall' }
    });
    await fireEvent.click(screen.getByRole('button', { name: zhCN.m3.memory.searchButton }));
    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        expect.stringContaining('classification=internal_L2&kind=pitfall')
      );
    });

    // 2. Scavenger Bots + ProposalApprovalCard + Policy/MorningBrief counters + BotKind in zh-CN
    await fireEvent.click(screen.getByRole('button', { name: zhCN.nav.bots }));
    await waitFor(() => {
      expect(screen.getByText('Add internal billing token pattern')).toBeInTheDocument();
    });
    expect(screen.getByText(zhCN.m3.bots.policyHeading)).toBeInTheDocument();
    expect(screen.getByText('在途请求: 0')).toBeInTheDocument();
    expect(screen.getByText('丢弃事件: 0')).toBeInTheDocument();
    expect(screen.getByText('排队事件: 2')).toBeInTheDocument();
    expect(screen.getByText('待审提案: 1')).toBeInTheDocument();
    expect(screen.getByText('清理黑板广播: 2')).toBeInTheDocument();
    expect(screen.getByText('标记陈旧记忆: 1')).toBeInTheDocument();
    expect(screen.getByText('处理完结卡片: 4')).toBeInTheDocument();
    expect(screen.getByText('待审提案数: 1')).toBeInTheDocument();
    expect(screen.getByText('24h 告警数: 0')).toBeInTheDocument();
    expect(screen.getByText('失效代码锚点: crates/old/mod.rs')).toBeInTheDocument();
    expect(screen.getAllByText('记忆园丁 (memory_gardener)').length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: zhCN.m3.bots.approveButton })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: zhCN.m3.bots.rejectButton })).toBeInTheDocument();

    // 3. Governance & Bench + WorkflowScene quota badge + localized summary group + BenchTriageSamplesTable in zh-CN
    await fireEvent.click(screen.getByRole('button', { name: zhCN.nav.governance }));
    await waitFor(() => {
      expect(screen.getByText('24500 / 100000')).toBeInTheDocument();
    });
    expect(screen.getByText(zhCN.m3.governance.switchesHeading)).toBeInTheDocument();
    expect(screen.getByText(zhCN.m3.governance.switchEnterprise)).toBeInTheDocument();
    expect(screen.getByText(zhCN.m3.governance.quotasHeading)).toBeInTheDocument();
    expect(screen.getByText('refactor（受限写）')).toBeInTheDocument();
    expect(screen.getByRole('progressbar')).toHaveAttribute(
      'aria-label',
      'developer internal_L2（内部） refactor（受限写） Token 配额使用率'
    );
    expect(screen.getByText('评测总览')).toBeInTheDocument();
    expect(screen.getByText('triage_replay')).toBeInTheDocument();
    expect(screen.getByText('experiment_c')).toBeInTheDocument();
    const zhTable = screen.getByRole('table', { name: zhCN.m3.triageSamples.tableAriaLabel });
    expect(zhTable).toHaveTextContent('signal_type');
    expect(zhTable).toHaveTextContent('guard_signals');

    // Switch back to English live while triage samples are displayed, then back to zh-CN for POST /api/bench/run
    await fireEvent.change(localeSelect, { target: { value: 'en' } });
    expect(screen.getByText(en.m3.governance.switchesHeading)).toBeInTheDocument();
    expect(
      screen.getByRole('table', { name: en.m3.triageSamples.tableAriaLabel })
    ).toBeInTheDocument();

    await fireEvent.change(localeSelect, { target: { value: 'zh-CN' } });
    await fireEvent.change(screen.getByLabelText(zhCN.m3.governance.selectSuiteAriaLabel), {
      target: { value: 'exp-c' }
    });
    await fireEvent.click(screen.getByRole('button', { name: zhCN.m3.governance.runBenchButton }));
    await waitFor(() => {
      expect(controller.fetchMock).toHaveBeenCalledWith(
        '/api/bench/run',
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ suite: 'exp-c' })
        })
      );
    });
  });
});
