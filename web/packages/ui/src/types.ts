export type KanbanColumnId =
  | 'backlog_ask'
  | 'ready'
  | 'in_progress'
  | 'ai_review'
  | 'human_gate'
  | 'done';

export type WorkflowScene = 'ask' | 'tutor' | 'refactor' | 'review' | 'migration';
export type ProjectClassification = 'public_L1' | 'internal_L2' | 'secret_L3';
export type TrackHealthState = 'healthy' | 'degraded' | 'open' | 'unconfigured';

export interface AskChoice {
  id: string;
  label: string;
  description?: string;
}

export interface AskBlocker {
  question: string;
  choices: AskChoice[];
  allow_freeform?: boolean;
  reason?: string;
}

export interface AskResolution {
  selected_choice_id?: string | null;
  freeform_answer?: string | null;
  resolved_at_ms?: number;
}

export interface KanbanCardData {
  id: string;
  title: string;
  description: string;
  column_state: KanbanColumnId;
  scene: WorkflowScene;
  classification: ProjectClassification;
  depends_on: string[];
  review_rejections: number;
  max_review_rejections: number;
  ask_blocker?: AskBlocker | null;
  ask_resolution?: AskResolution | null;
  origin_model_family?: string | null;
  has_active_lease?: boolean;
  lease_active?: boolean;
  is_unblocked?: boolean;
  lease_worktree_id?: string | null;
  lease_expires_at_ms?: number | null;
  lease_revoked_at_ms?: number | null;
  archived_blob_ids?: string[];
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ToolCallTraceEntry {
  id: string;
  name: string;
  lowered_to?: string | null;
  arguments_raw: string;
  lowered_command?: string | null;
  status: 'running' | 'success' | 'error' | 'folded';
  output_preview?: string;
  archived_blob_id?: string | null;
  duration_ms?: number;
}

export interface ArchivedLogSlice {
  blob_id: string;
  workflow_run_id?: string | null;
  total_lines: number;
  total_bytes: number;
  start_line: number;
  end_line: number;
  lines: string[];
}

export interface TrackStatusItem {
  track_id: string;
  state: TrackHealthState | string;
  configured: boolean;
  consecutive_failures: number;
  total_requests: number;
  failed_requests: number;
  last_error_code?: number | string | null;
}

export interface ProposalItem {
  id: string;
  title: string;
  summary: string;
  category: string;
  classification: ProjectClassification;
  diff: string;
  status: 'pending' | 'approved' | 'rejected';
  created_at?: string;
}

export interface ToastMessage {
  id: string;
  title: string;
  description?: string;
  variant?: 'neutral' | 'info' | 'success' | 'warning' | 'error';
  durationMs?: number;
}
