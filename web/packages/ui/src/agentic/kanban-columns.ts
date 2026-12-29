import type { KanbanColumnLabel } from '../labels.js';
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

export function resolveKanbanColumns(
  showDone: boolean,
  overrides?: Partial<Record<KanbanColumnId, Partial<KanbanColumnLabel>>>
): KanbanColumnMeta[] {
  const base = showDone
    ? [...ACTIVE_KANBAN_COLUMNS, DONE_KANBAN_COLUMN]
    : ACTIVE_KANBAN_COLUMNS;
  if (!overrides) return base;
  return base.map((col) => {
    const override = overrides[col.id];
    return override
      ? {
          id: col.id,
          label: override.label ?? col.label,
          subtitle: override.subtitle ?? col.subtitle
        }
      : col;
  });
}
