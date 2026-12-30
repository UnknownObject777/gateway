import type {
  AppSidebarShellLabels,
  ArchivedLogViewerLabels,
  KanbanBoardLabels,
  ProposalApprovalCardLabels,
  ToasterLabels,
  TrackStatusBadgeLabels
} from '@gateway/ui';
import { en } from './en.js';
import { LOCALE_STORAGE_KEY, type ConsoleLocale, type TranslationCatalog } from './types.js';
import { zhCN } from './zh-CN.js';

export function normalizeLocale(raw: string | null | undefined): ConsoleLocale | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/^zh(?:[-_]|$)/i.test(trimmed)) return 'zh-CN';
  if (/^en(?:[-_]|$)/i.test(trimmed)) return 'en';
  return null;
}

export function detectInitialLocale(): ConsoleLocale {
  try {
    if (typeof localStorage !== 'undefined') {
      const saved = normalizeLocale(localStorage.getItem(LOCALE_STORAGE_KEY));
      if (saved) return saved;
    }
  } catch {
    // ignore storage errors in restricted contexts
  }

  if (typeof navigator !== 'undefined') {
    const navLocale = normalizeLocale(navigator.language || navigator.languages?.[0]);
    if (navLocale === 'zh-CN') return 'zh-CN';
  }

  return 'en';
}

export function getCatalog(locale: ConsoleLocale): TranslationCatalog {
  return locale === 'zh-CN' ? zhCN : en;
}

export function syncLocaleToDom(locale: ConsoleLocale, persist = false): void {
  if (typeof document !== 'undefined') {
    document.documentElement.lang = locale;
    document.title = getCatalog(locale).meta.pageTitle;
  }

  if (persist) {
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(LOCALE_STORAGE_KEY, locale);
      }
    } catch {
      // ignore storage errors in restricted contexts
    }
  }
}

export function selectLocale(next: string): ConsoleLocale {
  const locale = normalizeLocale(next) ?? 'en';
  syncLocaleToDom(locale, true);
  return locale;
}

export function formatMessage(
  template: string,
  params?: Record<string, string | number>
): string {
  if (!params) return template;
  return template.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
    Object.prototype.hasOwnProperty.call(params, key) ? String(params[key]) : match
  );
}

function lookupEnumLabel(map: Record<string, string>, value: string): string {
  return Object.prototype.hasOwnProperty.call(map, value) ? map[value]! : String(value);
}

export function formatWorkflowScene(locale: ConsoleLocale, scene: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.workflowScene, scene);
}

export function formatProjectClassification(
  locale: ConsoleLocale,
  classification: string
): string {
  return lookupEnumLabel(getCatalog(locale).enums.projectClassification, classification);
}

export function formatKanbanColumn(locale: ConsoleLocale, column: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.kanbanColumn, column);
}

export function formatRouteTrustLevel(locale: ConsoleLocale, trust: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.routeTrustLevel, trust);
}

export function formatTrackCircuitState(locale: ConsoleLocale, state: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.trackCircuitState, state);
}

export function formatActiveTier(locale: ConsoleLocale, tier: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.activeTier, tier);
}

export function formatHarnessPolicy(locale: ConsoleLocale, policy: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.harnessPolicy, policy);
}

export function formatMemoryKind(locale: ConsoleLocale, kind: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.memoryKind, kind);
}

export function formatBotKind(locale: ConsoleLocale, bot: string): string {
  return lookupEnumLabel(getCatalog(locale).enums.botKind, bot);
}

export function buildKanbanBoardLabels(locale: ConsoleLocale): KanbanBoardLabels {
  const c = getCatalog(locale);
  const { columns, card } = c.kanban;
  return {
    formatSummary: (columnCount, cardCount) =>
      formatMessage(c.kanban.summaryTemplate, { cols: columnCount, total: cardCount }),
    newCardButton: c.kanban.newCardButton,
    emptyColumn: c.kanban.emptyColumn,
    columns: {
      backlog_ask: { ...columns.backlog_ask },
      ready: { ...columns.ready },
      in_progress: { ...columns.in_progress },
      ai_review: { ...columns.ai_review },
      human_gate: { ...columns.human_gate },
      done: { ...columns.done }
    },
    card: {
      leasePrefix: card.leasePrefix,
      worktreeFallback: card.worktreeFallback,
      leaseActive: card.leaseActive,
      formatLeaseRemaining: (minutes, seconds) =>
        minutes > 0
          ? formatMessage(card.leaseRemainingMinSecTemplate, { minutes, seconds })
          : formatMessage(card.leaseRemainingSecTemplate, { seconds }),
      originPrefix: card.originPrefix,
      formatRejections: (count, max) =>
        formatMessage(card.rejectsTemplate, { count, max }),
      blockedByDeps: card.blockedByDeps,
      depsPrefix: card.depsPrefix,
      askBlockerTitle: card.askBlockerTitle,
      resolveAsk: card.resolveAsk,
      formatLogButton: (shortBlobId) =>
        formatMessage(card.logButtonTemplate, { id: shortBlobId }),
      approveDone: card.approveDone,
      returnCard: card.returnCard,
      moveToReady: card.moveToReady,
      startCard: card.startCard,
      sendToAiReview: card.sendToAiReview,
      sendToHumanGate: card.sendToHumanGate,
      sceneLabels: { ...c.enums.workflowScene },
      classificationLabels: { ...c.enums.projectClassification }
    }
  };
}

export function buildLogViewerLabels(locale: ConsoleLocale): ArchivedLogViewerLabels {
  const lv = getCatalog(locale).dialogs.logViewer;
  return {
    formatRange: (startLine, endLine, totalLines) =>
      formatMessage(lv.rangeTemplate, { start: startLine, end: endLine, total: totalLines }),
    formatBytes: (totalBytes) =>
      formatMessage(lv.bytesTemplate, { bytes: totalBytes.toLocaleString(locale) }),
    formatPrev: (pageSize) => formatMessage(lv.prevTemplate, { count: pageSize }),
    formatNext: (pageSize) => formatMessage(lv.nextTemplate, { count: pageSize }),
    startLineLabel: lv.startLineLabel,
    endLineLabel: lv.endLineLabel,
    loadRangeButton: lv.loadRangeButton,
    loadingText: lv.loadingText,
    emptyHintBeforeBlobId: lv.emptyHintBeforeBlobId,
    emptyHintAfterBlobId: lv.emptyHintAfterBlobId
  };
}

export function buildTrackBadgeLabels(locale: ConsoleLocale): TrackStatusBadgeLabels {
  const c = getCatalog(locale);
  return {
    stateLabels: { ...c.enums.trackCircuitState },
    formatFailures: (count) => formatMessage(c.tracks.failsTemplate, { count })
  };
}

export function buildSidebarShellLabels(locale: ConsoleLocale): AppSidebarShellLabels {
  const { uiShell } = getCatalog(locale);
  return {
    primaryNavAriaLabel: uiShell.primaryNavAriaLabel,
    expandSidebarAriaLabel: uiShell.expandSidebarAriaLabel,
    collapseSidebarAriaLabel: uiShell.collapseSidebarAriaLabel
  };
}

export function buildToasterLabels(locale: ConsoleLocale): ToasterLabels {
  const { uiShell } = getCatalog(locale);
  return {
    dismissAriaLabel: uiShell.dismissNotificationAriaLabel
  };
}

export function buildProposalApprovalCardLabels(
  locale: ConsoleLocale
): ProposalApprovalCardLabels {
  const c = getCatalog(locale);
  return {
    approve: c.m3.bots.approveButton,
    reject: c.m3.bots.rejectButton,
    statusLabels: { ...c.enums.proposalStatus },
    classificationLabels: { ...c.enums.projectClassification }
  };
}
