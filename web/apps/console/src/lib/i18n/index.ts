export { en } from './en.js';
export { zhCN } from './zh-CN.js';
export { validateCatalogParity } from './parity.js';
export {
  LOCALE_STORAGE_KEY,
  type ConsoleLocale,
  type TranslationCatalog,
  type WidenStrings
} from './types.js';
export {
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
  syncLocaleToDom
} from './locale-state.js';
