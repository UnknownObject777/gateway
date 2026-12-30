import type {
  KanbanColumnId,
  ProjectClassification,
  ToolCallTraceEntry,
  TrackHealthState,
  WorkflowScene
} from './types.js';

export interface KanbanColumnLabel {
  label: string;
  subtitle: string;
}

export interface KanbanCardLabels {
  leasePrefix: string;
  worktreeFallback: string;
  leaseActive: string;
  formatLeaseRemaining: (minutes: number, seconds: number) => string;
  originPrefix: string;
  formatRejections: (count: number, max: number) => string;
  blockedByDeps: string;
  depsPrefix: string;
  askBlockerTitle: string;
  resolveAsk: string;
  formatLogButton: (shortBlobId: string) => string;
  approveDone: string;
  returnCard: string;
  moveToReady: string;
  startCard: string;
  sendToAiReview: string;
  sendToHumanGate: string;
  sceneLabels?: Partial<Record<WorkflowScene, string>>;
  classificationLabels?: Partial<Record<ProjectClassification, string>>;
}

export interface KanbanBoardLabels {
  formatSummary: (columnCount: number, cardCount: number) => string;
  newCardButton: string;
  emptyColumn: string;
  columns?: Partial<Record<KanbanColumnId, KanbanColumnLabel>>;
  card?: Partial<KanbanCardLabels>;
}

export interface ArchivedLogViewerLabels {
  formatRange: (startLine: number, endLine: number, totalLines: number) => string;
  formatBytes: (totalBytes: number) => string;
  formatPrev: (pageSize: number) => string;
  formatNext: (pageSize: number) => string;
  startLineLabel: string;
  endLineLabel: string;
  loadRangeButton: string;
  loadingText: string;
  emptyHintBeforeBlobId: string;
  emptyHintAfterBlobId: string;
}

export interface ProposalApprovalCardLabels {
  approve: string;
  reject: string;
  statusLabels?: Partial<Record<'pending' | 'approved' | 'rejected', string>>;
  classificationLabels?: Partial<Record<ProjectClassification, string>>;
}

export interface ReasoningCollapsibleLabels {
  thinkingTitle: string;
  formatThoughtDuration: (durationSec: number) => string;
  reasoningTraceTitle: string;
  waitingText: string;
  emptyText: string;
}

export interface ToolCallTraceLabels {
  argumentsHeading: string;
  formatToolLoweringHeading: (loweredTo: string) => string;
  shellFallback: string;
  outputHeading: string;
  formatInspectArchivedLog: (blobId: string) => string;
  statusLabels?: Partial<Record<ToolCallTraceEntry['status'], string>>;
}

export interface TrackStatusBadgeLabels {
  stateLabels?: Partial<Record<TrackHealthState, string>>;
  formatFailures: (count: number) => string;
}

export interface SensitiveInputLabels {
  placeholder: string;
  ariaLabel: string;
  showSecretText: string;
  hideSecretText: string;
  showSecretAriaLabel: string;
  hideSecretAriaLabel: string;
}

export interface ModalLabels {
  closeAriaLabel: string;
}

export interface DrawerLabels {
  closeAriaLabel: string;
}

export interface ConfirmDialogLabels {
  confirm: string;
  cancel: string;
  closeAriaLabel: string;
}

export interface AppSidebarShellLabels {
  primaryNavAriaLabel: string;
  expandSidebarAriaLabel: string;
  collapseSidebarAriaLabel: string;
}

export interface ToasterLabels {
  dismissAriaLabel: string;
}

export interface ResizableSidePanelLabels {
  resizeHandleAriaLabel: string;
}

export interface DropdownMenuLabels {
  defaultTriggerLabel: string;
}

export const DEFAULT_KANBAN_CARD_LABELS: KanbanCardLabels = {
  leasePrefix: 'Lease',
  worktreeFallback: 'worktree',
  leaseActive: 'active',
  formatLeaseRemaining: (minutes, seconds) =>
    minutes > 0 ? `${minutes}m ${seconds}s` : `${seconds}s`,
  originPrefix: 'origin',
  formatRejections: (count, max) => `rejects ${count}/${max}`,
  blockedByDeps: 'blocked by deps',
  depsPrefix: 'deps:',
  askBlockerTitle: 'Ask Blocker',
  resolveAsk: 'Resolve Ask',
  formatLogButton: (shortBlobId) => `Log ${shortBlobId}`,
  approveDone: 'Approve -> Done',
  returnCard: 'Return',
  moveToReady: 'Move to Ready',
  startCard: 'Start',
  sendToAiReview: 'Send to AI Review',
  sendToHumanGate: 'Send to Human Gate'
};

export const DEFAULT_KANBAN_BOARD_LABELS: KanbanBoardLabels = {
  formatSummary: (columnCount, cardCount) =>
    `Showing ${columnCount} columns (${cardCount} total cards)`,
  newCardButton: '+ New Card',
  emptyColumn: 'Empty'
};

export const DEFAULT_ARCHIVED_LOG_VIEWER_LABELS: ArchivedLogViewerLabels = {
  formatRange: (startLine, endLine, totalLines) =>
    `lines ${startLine}–${endLine} / ${totalLines}`,
  formatBytes: (totalBytes) => `(${totalBytes.toLocaleString()} bytes)`,
  formatPrev: (pageSize) => `Prev ${pageSize}`,
  formatNext: (pageSize) => `Next ${pageSize}`,
  startLineLabel: 'Start line',
  endLineLabel: 'End line',
  loadRangeButton: 'Load Range',
  loadingText: 'Loading archived log slice…',
  emptyHintBeforeBlobId: 'Select or enter a ',
  emptyHintAfterBlobId: ' to inspect archived tool output.'
};

export const DEFAULT_PROPOSAL_APPROVAL_CARD_LABELS: ProposalApprovalCardLabels = {
  approve: 'Approve',
  reject: 'Reject'
};

export const DEFAULT_REASONING_COLLAPSIBLE_LABELS: ReasoningCollapsibleLabels = {
  thinkingTitle: 'Thinking…',
  formatThoughtDuration: (durationSec) => `Thought for ${durationSec.toFixed(1)}s`,
  reasoningTraceTitle: 'Reasoning trace',
  waitingText: 'Waiting for reasoning tokens…',
  emptyText: 'No reasoning output.'
};

export const DEFAULT_TOOL_CALL_TRACE_LABELS: ToolCallTraceLabels = {
  argumentsHeading: 'Arguments',
  formatToolLoweringHeading: (loweredTo) => `Tool Lowering (${loweredTo})`,
  shellFallback: 'shell',
  outputHeading: 'Output',
  formatInspectArchivedLog: (blobId) => `Inspect Archived Log (${blobId})`
};

export const DEFAULT_TRACK_STATUS_BADGE_LABELS: TrackStatusBadgeLabels = {
  formatFailures: (count) => `(${count} fails)`
};

export const DEFAULT_SENSITIVE_INPUT_LABELS: SensitiveInputLabels = {
  placeholder: 'vault://secret-ref or token',
  ariaLabel: 'Sensitive input',
  showSecretText: 'Show',
  hideSecretText: 'Hide',
  showSecretAriaLabel: 'Show secret',
  hideSecretAriaLabel: 'Hide secret'
};

export const DEFAULT_MODAL_LABELS: ModalLabels = {
  closeAriaLabel: 'Close modal'
};

export const DEFAULT_DRAWER_LABELS: DrawerLabels = {
  closeAriaLabel: 'Close drawer'
};

export const DEFAULT_CONFIRM_DIALOG_LABELS: ConfirmDialogLabels = {
  confirm: 'Confirm',
  cancel: 'Cancel',
  closeAriaLabel: 'Close modal'
};

export const DEFAULT_APP_SIDEBAR_SHELL_LABELS: AppSidebarShellLabels = {
  primaryNavAriaLabel: 'Primary navigation',
  expandSidebarAriaLabel: 'Expand sidebar',
  collapseSidebarAriaLabel: 'Collapse sidebar'
};

export const DEFAULT_TOASTER_LABELS: ToasterLabels = {
  dismissAriaLabel: 'Dismiss notification'
};

export const DEFAULT_RESIZABLE_SIDE_PANEL_LABELS: ResizableSidePanelLabels = {
  resizeHandleAriaLabel: 'Resize side panel'
};

export const DEFAULT_DROPDOWN_MENU_LABELS: DropdownMenuLabels = {
  defaultTriggerLabel: 'Actions'
};
