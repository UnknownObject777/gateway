import type { KanbanColumnId } from '../types.js';

export interface KanbanColumnMeta {
  id: KanbanColumnId;
  label: string;
  subtitle: string;
}

export const ACTIVE_KANBAN_COLUMNS: KanbanColumnMeta[] = [
  { id: 'backlog_ask', label: 'Backlog / Ask', subtitle: 'Blocked or queued' },
  { id: 'ready', label: 'Ready', subtitle: 'Unblocked work' },
  { id: 'in_progress', label: 'In Progress', subtitle: 'Active Card Lease' },
  { id: 'ai_review', label: 'AI Review', subtitle: 'Heterogeneous review' },
  { id: 'human_gate', label: 'Human Gate', subtitle: 'Awaiting sign-off' }
];

export const DONE_KANBAN_COLUMN: KanbanColumnMeta = {
  id: 'done',
  label: 'Done',
  subtitle: 'Terminal & lease revoked'
};
