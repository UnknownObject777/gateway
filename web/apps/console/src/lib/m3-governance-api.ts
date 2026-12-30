import type { ProjectClassification, WorkflowScene } from '@gateway/ui';

export class ApiHttpError extends Error {
  readonly status: number;

  constructor(label: string, status: number, detail: string) {
    super(`${label} failed: ${detail}`);
    this.name = 'ApiHttpError';
    this.status = status;
  }
}

export async function readJsonOrThrow<T>(res: Response, label: string): Promise<T> {
  if (!res.ok) {
    let detail = `HTTP ${res.status}`;
    try {
      const text = await res.text();
      if (text) detail = text;
    } catch {
      // ignore body read error
    }
    throw new ApiHttpError(label, res.status, detail);
  }
  return (await res.json()) as T;
}

export function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export interface QuotaUsageStatus {
  role: string;
  classification: ProjectClassification;
  workflow_scene?: WorkflowScene | null;
  scene?: WorkflowScene | null;
  window_seconds: number;
  max_tokens?: number | null;
  max_cost_usd?: number | null;
  used_tokens: number;
  used_cost_usd: number;
}

export interface GovernanceStatusResponse {
  enterprise_enabled: boolean;
  oidc_enabled: boolean;
  casbin_enabled: boolean;
  pseudonymization_enabled: boolean;
  otel_enabled: boolean;
  default_role?: string;
  pseudonym_pattern_count: number;
  approved_dynamic_rules_count: number;
  quotas: QuotaUsageStatus[];
}

export interface GatewaySpanAttributeItem {
  key: string;
  value: unknown;
}

export interface GatewaySpanDto {
  trace_id: string;
  span_id: string;
  parent_span_id?: string | null;
  name: string;
  start_time_unix_nano?: number;
  end_time_unix_nano?: number;
  status_ok?: boolean;
  status_code?: number;
  attributes?: Record<string, string | number | boolean> | GatewaySpanAttributeItem[];
}

export interface GovernanceTracesResponse {
  spans: GatewaySpanDto[];
  exported_spans: number;
  dropped_spans: number;
}

export type BenchSuiteId = 'all' | 'triage' | 'exp-a' | 'exp-b' | 'exp-c';

export interface TriageSampleRecord {
  id?: string;
  signal_type: string;
  classification: string;
  workflow_scene: string;
  harness_lock: string;
  recommended_tier: string;
  guard_signals: string[];
}

export interface BenchReportSummary {
  suite?: string;
  passed?: boolean;
  generated_at_ms?: number;
  headline?: string;
  triage_replay?: Record<string, unknown> | null;
  experiment_a?: Record<string, unknown> | null;
  experiment_b?: Record<string, unknown> | null;
  experiment_c?: Record<string, unknown> | null;
  metrics?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface BenchLatestResponse {
  available?: boolean;
  report?: BenchReportSummary | null;
}

export function normalizeSpanAttributes(
  attributes: GatewaySpanDto['attributes']
): Array<[string, string]> {
  if (!attributes) return [];
  if (Array.isArray(attributes)) {
    return attributes.map((entry) => [
      String(entry.key),
      typeof entry.value === 'object' && entry.value !== null
        ? JSON.stringify(entry.value)
        : String(entry.value ?? '')
    ]);
  }
  return Object.entries(attributes).map(([k, v]) => [k, String(v)]);
}

export async function fetchGovernanceStatus(): Promise<GovernanceStatusResponse> {
  const res = await fetch('/api/governance/status');
  return readJsonOrThrow<GovernanceStatusResponse>(res, 'GET /api/governance/status');
}

export async function fetchGovernanceTraces(): Promise<GovernanceTracesResponse> {
  const res = await fetch('/api/governance/traces');
  return readJsonOrThrow<GovernanceTracesResponse>(res, 'GET /api/governance/traces');
}

export async function fetchBenchLatest(): Promise<BenchLatestResponse> {
  const res = await fetch('/api/bench/latest');
  if (res.status === 503 || res.status === 404) {
    return { available: false, report: null };
  }
  return readJsonOrThrow<BenchLatestResponse>(res, 'GET /api/bench/latest');
}

export async function triggerBenchRun(
  suite: BenchSuiteId = 'all'
): Promise<{ report: BenchReportSummary }> {
  const res = await fetch('/api/bench/run', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ suite })
  });
  const data = await readJsonOrThrow<Record<string, unknown>>(res, 'POST /api/bench/run');
  if (isPlainRecord(data.report)) {
    return { report: data.report };
  }
  return { report: data };
}
