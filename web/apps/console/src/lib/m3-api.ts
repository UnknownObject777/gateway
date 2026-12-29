import type {
  ProjectClassification,
  ProposalItem,
  WorkflowScene
} from '@gateway/ui';
import { readJsonOrThrow } from './m3-governance-api.js';
import type { ProposalFilterStatus } from './m3-ui-helpers.js';

export * from './m3-governance-api.js';

// ---------------------------------------------------------------------------
// 1. Memory & Blackboard
// ---------------------------------------------------------------------------

export type MemoryKind = 'pitfall' | 'dicl_exemplar' | 'tutor_profile';

export interface MemoryRecord {
  id: string;
  project_id: string;
  classification: ProjectClassification;
  kind: MemoryKind;
  scene?: WorkflowScene | null;
  title: string;
  trigger_condition: string;
  error_pattern: string;
  recommended_fix: string;
  negative_snippet?: string | null;
  positive_snippet?: string | null;
  anchor_paths: string[];
  stale: boolean;
  embedding_dim: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ScoredMemoryEntry {
  record: MemoryRecord;
  score: number;
  lexical_score?: number;
  vector_score?: number;
}

export interface MemoryStats {
  total_memories: number;
  active_memories: number;
  stale_memories: number;
  active_blackboard_entries: number;
  archived_blackboard_entries: number;
}

export interface MemoryEntriesQuery {
  q?: string;
  classification?: ProjectClassification | '';
  kind?: MemoryKind | '';
  limit?: number;
}

export interface MemoryEntriesResponse {
  entries: ScoredMemoryEntry[];
  stats: MemoryStats;
}

export interface CreateMemoryPayload {
  title: string;
  trigger_condition: string;
  recommended_fix: string;
  classification?: ProjectClassification;
  kind?: MemoryKind;
  scene?: WorkflowScene;
  error_pattern?: string;
  anchor_paths?: string[];
}

export interface BlackboardEntry {
  id: string;
  batch_id: string;
  worktree_id: string;
  branch_name?: string | null;
  classification: ProjectClassification;
  summary: string;
  affected_paths: string[];
  archived: boolean;
  expires_at_ms: number;
  created_at_ms: number;
}

export interface BlackboardEntriesQuery {
  classification?: ProjectClassification | '';
  batch_id?: string;
  include_archived?: boolean;
}

export interface CreateBlackboardPayload {
  worktree_id: string;
  summary: string;
  classification?: ProjectClassification;
  batch_id?: string;
  branch_name?: string;
  affected_paths?: string[];
  ttl_ms?: number;
}

export async function fetchMemoryEntries(
  query: MemoryEntriesQuery = {}
): Promise<MemoryEntriesResponse> {
  const params = new URLSearchParams();
  if (query.q?.trim()) params.set('q', query.q.trim());
  if (query.classification) params.set('classification', query.classification);
  if (query.kind) params.set('kind', query.kind);
  if (query.limit != null) params.set('limit', String(query.limit));
  const qs = params.toString();
  const res = await fetch(qs ? `/api/memory/entries?${qs}` : '/api/memory/entries');
  return readJsonOrThrow<MemoryEntriesResponse>(res, 'GET /api/memory/entries');
}

export async function createMemoryEntry(payload: CreateMemoryPayload): Promise<MemoryRecord> {
  const res = await fetch('/api/memory/entries', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  const data = await readJsonOrThrow<MemoryRecord | { record: MemoryRecord }>(
    res,
    'POST /api/memory/entries'
  );
  return 'record' in data ? data.record : data;
}

export async function fetchBlackboardEntries(
  query: BlackboardEntriesQuery = {}
): Promise<{ entries: BlackboardEntry[] }> {
  const params = new URLSearchParams();
  if (query.classification) params.set('classification', query.classification);
  if (query.batch_id?.trim()) params.set('batch_id', query.batch_id.trim());
  if (query.include_archived != null) {
    params.set('include_archived', String(query.include_archived));
  }
  const qs = params.toString();
  const res = await fetch(qs ? `/api/blackboard/entries?${qs}` : '/api/blackboard/entries');
  return readJsonOrThrow<{ entries: BlackboardEntry[] }>(res, 'GET /api/blackboard/entries');
}

export async function postBlackboardEntry(
  payload: CreateBlackboardPayload
): Promise<BlackboardEntry> {
  const res = await fetch('/api/blackboard/entries', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  const data = await readJsonOrThrow<BlackboardEntry | { entry: BlackboardEntry }>(
    res,
    'POST /api/blackboard/entries'
  );
  return 'entry' in data ? data.entry : data;
}

// ---------------------------------------------------------------------------
// 2. Scavenger Bots & Proposal Ack
// ---------------------------------------------------------------------------

export type BotKind =
  | 'flywheel_eval'
  | 'sre_finops'
  | 'skill_smith'
  | 'secops_auditor'
  | 'memory_gardener';

export interface BotRunRecord {
  id: string;
  bot_kind: BotKind | string;
  started_at_ms: number;
  completed_at_ms: number;
  deferred_by_load: boolean;
  events_processed: number;
  proposals_created: number;
  alerts_raised: number;
  morning_brief_json?: string | null;
  summary: string;
}

export interface MorningBrief {
  generated_at_ms: number;
  pruned_blackboard_entries: number;
  stale_memories_marked: number;
  broken_anchor_paths: string[];
  completed_cards_processed: number;
  pending_proposals_count: number;
  total_alerts_last_24h: number;
  headline: string;
}

export interface BotsStatusResponse {
  enabled?: boolean;
  queued_events?: number;
  dropped_events: number;
  inflight_requests: number;
  last_active_ms?: number;
  can_scavenge: boolean;
  pending_proposals?: number;
  recent_runs: BotRunRecord[];
  latest_morning_brief?: MorningBrief | null;
}

export interface BotProposalDto extends ProposalItem {
  bot_kind?: BotKind | string;
  target_path?: string | null;
  decision_reason?: string | null;
  created_at_ms?: number;
  decided_at_ms?: number | null;
}

export interface BotCycleReport {
  deferred_by_load: boolean;
  runs: BotRunRecord[];
  morning_brief?: MorningBrief | null;
}

function isWrappedProposal(
  raw: BotProposalDto | { proposal: BotProposalDto }
): raw is { proposal: BotProposalDto } {
  return (
    typeof raw === 'object' &&
    raw !== null &&
    'proposal' in raw &&
    typeof raw.proposal === 'object' &&
    raw.proposal !== null
  );
}

function unwrapProposal(raw: BotProposalDto | { proposal: BotProposalDto }): BotProposalDto {
  return isWrappedProposal(raw) ? raw.proposal : raw;
}

export async function fetchBotsStatus(): Promise<BotsStatusResponse> {
  const res = await fetch('/api/bots/status');
  return readJsonOrThrow<BotsStatusResponse>(res, 'GET /api/bots/status');
}

export async function fetchBotProposals(
  status?: ProposalFilterStatus
): Promise<{ proposals: BotProposalDto[] }> {
  const qs = status ? `?status=${encodeURIComponent(status)}` : '';
  const res = await fetch(`/api/bots/proposals${qs}`);
  const data = await readJsonOrThrow<BotProposalDto[] | { proposals: BotProposalDto[] }>(
    res,
    'GET /api/bots/proposals'
  );
  if (Array.isArray(data)) {
    return { proposals: data };
  }
  return { proposals: Array.isArray(data.proposals) ? data.proposals : [] };
}

export async function approveBotProposal(id: string): Promise<BotProposalDto> {
  const res = await fetch(`/api/bots/proposals/${encodeURIComponent(id)}/approve`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({})
  });
  const data = await readJsonOrThrow<BotProposalDto | { proposal: BotProposalDto }>(
    res,
    'POST /api/bots/proposals/approve'
  );
  return unwrapProposal(data);
}

export async function rejectBotProposal(
  id: string,
  payload: { reason?: string } = {}
): Promise<BotProposalDto> {
  const res = await fetch(`/api/bots/proposals/${encodeURIComponent(id)}/reject`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  const data = await readJsonOrThrow<BotProposalDto | { proposal: BotProposalDto }>(
    res,
    'POST /api/bots/proposals/reject'
  );
  return unwrapProposal(data);
}

export async function runScavengerCycle(
  payload: { bot?: string; force?: boolean } = {}
): Promise<BotCycleReport> {
  const res = await fetch('/api/bots/run', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  return readJsonOrThrow<BotCycleReport>(res, 'POST /api/bots/run');
}
