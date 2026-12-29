import type {
  ArchivedLogSlice,
  KanbanCardData,
  KanbanColumnId,
  ProjectClassification,
  TrackStatusItem,
  WorkflowScene
} from '@gateway/ui';

export interface TelemetrySnapshot {
  total_requests?: number;
  dropped_telemetry_events?: number;
  prompt_tokens?: number;
  completion_tokens?: number;
  cached_tokens?: number;
  estimated_cost_usd?: number;
  estimated_savings_usd?: number;
  redactions_count?: number;
  tracks?: TrackStatusItem[];
}

export interface HealthzResponse {
  status: string;
  bind?: string;
  active_tier?: string;
  route_trust_level?: string;
  harness_policy?: string;
  tracks?: TrackStatusItem[];
  telemetry?: TelemetrySnapshot;
}

export interface ModelCatalogEntry {
  id: string;
  owned_by?: string;
  track_id?: string | null;
  upstream_model?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_reasoning?: boolean;
  supports_function_calling?: boolean;
  supports_prompt_caching?: boolean;
  pricing?: {
    input_cost_per_token?: number | null;
    output_cost_per_token?: number | null;
    unpriced?: boolean;
  };
}

export interface ModelsListResponse {
  object: string;
  data: ModelCatalogEntry[];
}

export interface KanbanCardsResponse {
  cards: KanbanCardData[];
  counts?: Partial<Record<KanbanColumnId, number>>;
}

export interface CreateKanbanCardPayload {
  title: string;
  description?: string;
  column_state?: KanbanColumnId;
  scene?: WorkflowScene;
  classification?: ProjectClassification;
  depends_on?: string[];
  max_review_rejections?: number;
  origin_model_family?: string;
}

export interface TransitionCardPayload {
  target_column: KanbanColumnId;
  review_rejected?: boolean;
  origin_model_family?: string;
  reason?: string;
}

export interface ResolveBlockPayload {
  selected_choice_id?: string | null;
  freeform_answer?: string | null;
  target_column?: KanbanColumnId;
}

async function readJsonOrThrow<T>(res: Response, label: string): Promise<T> {
  if (!res.ok) {
    let detail = `HTTP ${res.status}`;
    try {
      const text = await res.text();
      if (text) detail = text;
    } catch {
      // ignore body read error
    }
    throw new Error(`${label} failed: ${detail}`);
  }
  return (await res.json()) as T;
}

export async function fetchHealthz(): Promise<HealthzResponse> {
  const res = await fetch('/healthz');
  return readJsonOrThrow<HealthzResponse>(res, 'GET /healthz');
}

export async function fetchModels(): Promise<ModelsListResponse> {
  const res = await fetch('/v1/models');
  return readJsonOrThrow<ModelsListResponse>(res, 'GET /v1/models');
}

export async function probeMcp(
  method: 'initialize' | 'tools/list' = 'initialize'
): Promise<{ status: number; body: string }> {
  const params =
    method === 'initialize'
      ? {
          protocolVersion: '2025-03-26',
          capabilities: {},
          clientInfo: { name: 'gateway-console', version: '0.1.0' }
        }
      : {};
  const res = await fetch('/mcp', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream'
    },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 1,
      method,
      params
    })
  });
  const body = await res.text();
  return { status: res.status, body };
}

export async function fetchKanbanCards(): Promise<KanbanCardsResponse> {
  const res = await fetch('/api/kanban/cards');
  return readJsonOrThrow<KanbanCardsResponse>(res, 'GET /api/kanban/cards');
}

export async function createKanbanCard(
  payload: CreateKanbanCardPayload
): Promise<KanbanCardData> {
  const res = await fetch('/api/kanban/cards', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  return readJsonOrThrow<KanbanCardData>(res, 'POST /api/kanban/cards');
}

export async function transitionKanbanCard(
  cardId: string,
  payload: TransitionCardPayload
): Promise<KanbanCardData> {
  const res = await fetch(`/api/kanban/cards/${encodeURIComponent(cardId)}/transition`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  return readJsonOrThrow<KanbanCardData>(res, 'POST /api/kanban/cards/transition');
}

export async function resolveKanbanBlock(
  cardId: string,
  payload: ResolveBlockPayload
): Promise<KanbanCardData> {
  const res = await fetch(`/api/kanban/cards/${encodeURIComponent(cardId)}/resolve-block`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  });
  return readJsonOrThrow<KanbanCardData>(res, 'POST /api/kanban/cards/resolve-block');
}

export async function fetchArchivedBlob(
  blobId: string,
  startLine = 1,
  endLine = 200
): Promise<ArchivedLogSlice> {
  const params = new URLSearchParams({
    start_line: String(startLine),
    end_line: String(endLine)
  });
  const res = await fetch(
    `/api/blobs/${encodeURIComponent(blobId)}?${params.toString()}`
  );
  return readJsonOrThrow<ArchivedLogSlice>(res, 'GET /api/blobs');
}
