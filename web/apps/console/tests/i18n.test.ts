import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  KanbanColumnId,
  ProjectClassification,
  TrackHealthState,
  WorkflowScene
} from '@gateway/ui';
import { en } from '../src/lib/i18n/en.js';
import { zhCN } from '../src/lib/i18n/zh-CN.js';
import {
  LOCALE_STORAGE_KEY,
  buildKanbanBoardLabels,
  buildLogViewerLabels,
  buildProposalApprovalCardLabels,
  buildSidebarShellLabels,
  buildToasterLabels,
  buildTrackBadgeLabels,
  detectInitialLocale,
  formatActiveTier,
  formatBotKind,
  formatHarnessPolicy,
  formatKanbanColumn,
  formatMemoryKind,
  formatMessage,
  formatProjectClassification,
  formatRouteTrustLevel,
  formatTrackCircuitState,
  formatWorkflowScene,
  getCatalog,
  normalizeLocale,
  selectLocale,
  syncLocaleToDom,
  validateCatalogParity,
  type ConsoleLocale
} from '../src/lib/i18n/index.js';

describe('@gateway/console i18n core', () => {
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.lang = 'en';
    document.title = '';
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('normalizes valid locale strings and rejects unsupported inputs', () => {
    const cases: Array<[string | null | undefined, ConsoleLocale | null]> = [
      ['zh', 'zh-CN'],
      ['ZH', 'zh-CN'],
      ['zh-CN', 'zh-CN'],
      ['zh-cn', 'zh-CN'],
      ['zh_TW', 'zh-CN'],
      ['zh-HK', 'zh-CN'],
      ['en', 'en'],
      ['EN', 'en'],
      ['en-US', 'en'],
      ['en_GB', 'en'],
      ['', null],
      ['   ', null],
      ['fr', null],
      ['de-DE', null],
      ['zhx', null],
      ['enx', null],
      [null, null],
      [undefined, null]
    ];

    for (const [raw, expected] of cases) {
      expect(normalizeLocale(raw)).toBe(expected);
    }
  });

  it('detects initial locale with localStorage precedence, restricted-storage fallback, and navigator.language fallback', () => {
    const navSpy = vi.spyOn(window.navigator, 'language', 'get');
    const langsSpy = vi.spyOn(window.navigator, 'languages', 'get');

    // localStorage overrides navigator.language
    navSpy.mockReturnValue('en-US');
    langsSpy.mockReturnValue(['en-US']);
    localStorage.setItem(LOCALE_STORAGE_KEY, 'zh-CN');
    expect(detectInitialLocale()).toBe('zh-CN');

    navSpy.mockReturnValue('zh-CN');
    langsSpy.mockReturnValue(['zh-CN']);
    localStorage.setItem(LOCALE_STORAGE_KEY, 'en');
    expect(detectInitialLocale()).toBe('en');

    // Invalid stored value falls back to navigator.language
    localStorage.setItem(LOCALE_STORAGE_KEY, 'fr');
    navSpy.mockReturnValue('zh-TW');
    expect(detectInitialLocale()).toBe('zh-CN');

    localStorage.removeItem(LOCALE_STORAGE_KEY);
    for (const zhLang of ['zh-CN', 'zh-TW', 'zh']) {
      navSpy.mockReturnValue(zhLang);
      expect(detectInitialLocale()).toBe('zh-CN');
    }

    for (const nonZhLang of ['en-US', 'fr']) {
      navSpy.mockReturnValue(nonZhLang);
      langsSpy.mockReturnValue([nonZhLang]);
      expect(detectInitialLocale()).toBe('en');
    }

    // Restricted localStorage throwing SecurityError falls back cleanly to navigator.language
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('SecurityError');
    });
    navSpy.mockReturnValue('zh-CN');
    expect(detectInitialLocale()).toBe('zh-CN');

    navSpy.mockReturnValue('en-US');
    expect(detectInitialLocale()).toBe('en');
  });

  it('syncs locale to document.documentElement.lang, document.title, and localStorage via syncLocaleToDom & selectLocale', () => {
    syncLocaleToDom('zh-CN', false);
    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBeNull();

    syncLocaleToDom('zh-CN', true);
    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('zh-CN');

    expect(selectLocale('en-US')).toBe('en');
    expect(document.documentElement.lang).toBe('en');
    expect(document.title).toBe(en.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('en');

    expect(selectLocale('zh_TW')).toBe('zh-CN');
    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('zh-CN');

    // Invalid value falls back to 'en'
    expect(selectLocale('invalid-locale')).toBe('en');
    expect(document.documentElement.lang).toBe('en');
    expect(document.title).toBe(en.meta.pageTitle);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('en');

    // Restricted localStorage.setItem does not throw
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('QuotaExceededError');
    });
    expect(() => syncLocaleToDom('zh-CN', true)).not.toThrow();
    expect(document.documentElement.lang).toBe('zh-CN');
    expect(document.title).toBe(zhCN.meta.pageTitle);
  });

  it('performs single-pass placeholder interpolation in formatMessage without recursive expansion', () => {
    expect(formatMessage('Moved {id} to {target}', { id: 'card-1', target: 'done' })).toBe(
      'Moved card-1 to done'
    );
    expect(formatMessage('Count: {count}', { count: 0 })).toBe('Count: 0');
    expect(formatMessage('Missing {unknown} stays', { known: 'val' })).toBe(
      'Missing {unknown} stays'
    );
    // Single-pass invariant: param value containing {other} MUST NOT be recursively expanded
    expect(formatMessage('First={first}, Second={second}', { first: '{second}', second: 'REAL' })).toBe(
      'First={second}, Second=REAL'
    );
    expect(
      formatMessage('Nested={a}', {
        a: '{a}',
        b: 'unused'
      })
    ).toBe('Nested={a}');
  });

  it('formats all 7 domain enums in en and zh-CN and falls back verbatim on unknown values', () => {
    const scenes: WorkflowScene[] = ['ask', 'tutor', 'refactor', 'review', 'migration'];
    for (const s of scenes) {
      expect(formatWorkflowScene('en', s)).toBe(en.enums.workflowScene[s]);
      expect(formatWorkflowScene('zh-CN', s)).toBe(zhCN.enums.workflowScene[s]);
    }
    expect(formatWorkflowScene('zh-CN', 'custom_scene')).toBe('custom_scene');

    const classifications: ProjectClassification[] = ['public_L1', 'internal_L2', 'secret_L3'];
    for (const c of classifications) {
      expect(formatProjectClassification('en', c)).toBe(en.enums.projectClassification[c]);
      expect(formatProjectClassification('zh-CN', c)).toBe(zhCN.enums.projectClassification[c]);
    }
    expect(formatProjectClassification('zh-CN', 'custom_L4')).toBe('custom_L4');

    const columns: KanbanColumnId[] = [
      'backlog_ask',
      'ready',
      'in_progress',
      'ai_review',
      'human_gate',
      'done'
    ];
    for (const col of columns) {
      expect(formatKanbanColumn('en', col)).toBe(en.enums.kanbanColumn[col]);
      expect(formatKanbanColumn('zh-CN', col)).toBe(zhCN.enums.kanbanColumn[col]);
    }
    expect(formatKanbanColumn('en', 'unknown_col')).toBe('unknown_col');

    const trusts = ['untrusted_relay', 'verified_3rd', 'intranet_private'] as const;
    for (const t of trusts) {
      expect(formatRouteTrustLevel('en', t)).toBe(en.enums.routeTrustLevel[t]);
      expect(formatRouteTrustLevel('zh-CN', t)).toBe(zhCN.enums.routeTrustLevel[t]);
    }
    expect(formatRouteTrustLevel('zh-CN', 'custom_relay')).toBe('custom_relay');

    const states: TrackHealthState[] = ['healthy', 'degraded', 'open', 'unconfigured'];
    for (const st of states) {
      expect(formatTrackCircuitState('en', st)).toBe(en.enums.trackCircuitState[st]);
      expect(formatTrackCircuitState('zh-CN', st)).toBe(zhCN.enums.trackCircuitState[st]);
    }
    expect(formatTrackCircuitState('en', 'healthy')).toBe('healthy');
    expect(formatTrackCircuitState('zh-CN', 'custom_circuit')).toBe('custom_circuit');

    const tiers = ['flagship_minimal', 'flash_guided'] as const;
    for (const tier of tiers) {
      expect(formatActiveTier('en', tier)).toBe(en.enums.activeTier[tier]);
      expect(formatActiveTier('zh-CN', tier)).toBe(zhCN.enums.activeTier[tier]);
    }
    expect(formatActiveTier('zh-CN', 'custom_tier')).toBe('custom_tier');

    const policies = ['lock_file_edit', 'allow_scoped_write', 'suspend_thrashing'] as const;
    for (const p of policies) {
      expect(formatHarnessPolicy('en', p)).toBe(en.enums.harnessPolicy[p]);
      expect(formatHarnessPolicy('zh-CN', p)).toBe(zhCN.enums.harnessPolicy[p]);
    }
    expect(formatHarnessPolicy('en', 'custom_policy')).toBe('custom_policy');

    const memoryKinds = ['pitfall', 'dicl_exemplar', 'tutor_profile'] as const;
    for (const mk of memoryKinds) {
      expect(formatMemoryKind('en', mk)).toBe(mk);
      expect(formatMemoryKind('zh-CN', mk)).toBe(zhCN.enums.memoryKind[mk]);
    }
    expect(formatMemoryKind('zh-CN', 'custom_kind')).toBe('custom_kind');

    const botKinds = [
      'flywheel_eval',
      'sre_finops',
      'skill_smith',
      'secops_auditor',
      'memory_gardener'
    ] as const;
    for (const bk of botKinds) {
      expect(formatBotKind('en', bk)).toBe(bk);
      expect(formatBotKind('zh-CN', bk)).toBe(zhCN.enums.botKind[bk]);
    }
    expect(formatBotKind('zh-CN', 'custom_bot')).toBe('custom_bot');
  });

  it('builds @gateway/ui label objects for both locales including KanbanCard sceneLabels & classificationLabels', () => {
    for (const locale of ['en', 'zh-CN'] as const) {
      const catalog = getCatalog(locale);

      const boardLabels = buildKanbanBoardLabels(locale);
      const summary = boardLabels.formatSummary(5, 3);
      expect(summary).toContain('5');
      expect(summary).toContain('3');
      expect(summary).not.toMatch(/\{[a-zA-Z0-9_]+\}/);
      expect(boardLabels.newCardButton).toBe(catalog.kanban.newCardButton);
      expect(boardLabels.emptyColumn).toBe(catalog.kanban.emptyColumn);
      expect(boardLabels.columns?.ready).toEqual(catalog.kanban.columns.ready);
      expect(boardLabels.columns?.done).toEqual(catalog.kanban.columns.done);

      expect(boardLabels.card?.leasePrefix).toBe(catalog.kanban.card.leasePrefix);
      expect(boardLabels.card?.formatLeaseRemaining?.(2, 15)).toContain('2');
      expect(boardLabels.card?.formatLeaseRemaining?.(2, 15)).toContain('15');
      expect(boardLabels.card?.formatLeaseRemaining?.(0, 42)).toContain('42');
      expect(boardLabels.card?.formatRejections?.(1, 3)).toContain('1');
      expect(boardLabels.card?.formatRejections?.(1, 3)).toContain('3');
      expect(boardLabels.card?.formatLogButton?.('blob_abc')).toContain('blob_abc');
      expect(boardLabels.card?.sceneLabels).toEqual(catalog.enums.workflowScene);
      expect(boardLabels.card?.classificationLabels).toEqual(catalog.enums.projectClassification);

      const logLabels = buildLogViewerLabels(locale);
      expect(logLabels.formatRange(1, 200, 450)).toContain('1');
      expect(logLabels.formatRange(1, 200, 450)).toContain('200');
      expect(logLabels.formatRange(1, 200, 450)).toContain('450');
      expect(logLabels.formatBytes(1024)).toMatch(/1,?024/);
      expect(logLabels.formatPrev(200)).toContain('200');
      expect(logLabels.formatNext(200)).toContain('200');
      expect(logLabels.loadRangeButton).toBe(catalog.dialogs.logViewer.loadRangeButton);

      const trackLabels = buildTrackBadgeLabels(locale);
      expect(trackLabels.stateLabels).toEqual(catalog.enums.trackCircuitState);
      expect(trackLabels.formatFailures(4)).toContain('4');
      expect(trackLabels.formatFailures(4)).not.toMatch(/\{[a-zA-Z0-9_]+\}/);

      const sidebarLabels = buildSidebarShellLabels(locale);
      expect(sidebarLabels).toEqual({
        primaryNavAriaLabel: catalog.uiShell.primaryNavAriaLabel,
        expandSidebarAriaLabel: catalog.uiShell.expandSidebarAriaLabel,
        collapseSidebarAriaLabel: catalog.uiShell.collapseSidebarAriaLabel
      });

      const toasterLabels = buildToasterLabels(locale);
      expect(toasterLabels).toEqual({
        dismissAriaLabel: catalog.uiShell.dismissNotificationAriaLabel
      });

      const proposalLabels = buildProposalApprovalCardLabels(locale);
      expect(proposalLabels).toEqual({
        approve: catalog.m3.bots.approveButton,
        reject: catalog.m3.bots.rejectButton,
        statusLabels: catalog.enums.proposalStatus,
        classificationLabels: catalog.enums.projectClassification
      });
    }
  });

  it('validates catalog parity cleanly on real catalogs and catches missing, extra, empty, and placeholder mismatches', () => {
    expect(validateCatalogParity(en, zhCN)).toEqual([]);

    const missingKeyZh = structuredClone(zhCN) as Record<string, unknown>;
    delete (missingKeyZh.meta as Record<string, unknown>).pageTitle;
    expect(validateCatalogParity(en, missingKeyZh).some((err) => err.includes('meta.pageTitle'))).toBe(
      true
    );

    const extraKeyZh = structuredClone(zhCN) as Record<string, unknown>;
    (extraKeyZh.meta as Record<string, unknown>).unexpectedExtra = '多余';
    expect(
      validateCatalogParity(en, extraKeyZh).some((err) => err.includes('meta.unexpectedExtra'))
    ).toBe(true);

    const emptyStringZh = structuredClone(zhCN) as Record<string, unknown>;
    (emptyStringZh.shell as Record<string, unknown>).refresh = '   ';
    expect(
      validateCatalogParity(en, emptyStringZh).some((err) => err.includes('shell.refresh'))
    ).toBe(true);

    const mismatchPlaceholderZh = structuredClone(zhCN) as Record<string, unknown>;
    (mismatchPlaceholderZh.toasts as Record<string, unknown>).movedCardTemplate =
      '已移动卡片 {wrong_token}';
    expect(
      validateCatalogParity(en, mismatchPlaceholderZh).some((err) =>
        err.includes('toasts.movedCardTemplate')
      )
    ).toBe(true);
  });
});
