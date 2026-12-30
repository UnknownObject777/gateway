import type { ProjectClassification } from '@gateway/ui';
import {
  formatProjectClassification,
  getCatalog,
  type ConsoleLocale
} from './i18n/index.js';
import {
  isPlainRecord,
  type BenchReportSummary,
  type GatewaySpanDto,
  type TriageSampleRecord
} from './m3-governance-api.js';

export const CLASSIFICATION_OPTIONS: Array<{ value: ProjectClassification; label: string }> = [
  { value: 'public_L1', label: 'public_L1' },
  { value: 'internal_L2', label: 'internal_L2' },
  { value: 'secret_L3', label: 'secret_L3' }
];

export const CLASSIFICATION_FILTER_OPTIONS: Array<{ value: string; label: string }> = [
  { value: '', label: 'All Classifications' },
  ...CLASSIFICATION_OPTIONS
];

export function buildClassificationOptions(
  locale: ConsoleLocale
): Array<{ value: ProjectClassification; label: string }> {
  return (['public_L1', 'internal_L2', 'secret_L3'] as const).map((cls) => ({
    value: cls,
    label: formatProjectClassification(locale, cls)
  }));
}

export function buildClassificationFilterOptions(
  locale: ConsoleLocale
): Array<{ value: string; label: string }> {
  return [
    { value: '', label: getCatalog(locale).m3.allClassifications },
    ...buildClassificationOptions(locale)
  ];
}

export function classificationVariant(
  cls: ProjectClassification | string
): 'info' | 'warning' | 'error' {
  if (cls === 'secret_L3') return 'error';
  if (cls === 'internal_L2') return 'warning';
  return 'info';
}

export type ProposalFilterStatus = 'pending' | 'approved' | 'rejected' | '';

export function parseProposalFilterStatus(raw: string): ProposalFilterStatus {
  if (raw === 'pending' || raw === 'approved' || raw === 'rejected') {
    return raw;
  }
  return '';
}

export function extractBenchMetricGroups(
  report: BenchReportSummary
): Array<{ group: string; entries: Array<[string, string]> }> {
  const groups: Array<{ group: string; entries: Array<[string, string]> }> = [];
  const scalarEntries: Array<[string, string]> = [];

  for (const [key, val] of Object.entries(report)) {
    if (val == null || key === 'samples' || key === 'triage_samples') continue;
    if (isPlainRecord(val)) {
      const sub = Object.entries(val)
        .filter(([, v]) => v != null && typeof v !== 'object')
        .map(([k, v]): [string, string] => [k, String(v)]);
      if (sub.length > 0) {
        groups.push({ group: key, entries: sub });
      }
    } else if (typeof val === 'string' || typeof val === 'number' || typeof val === 'boolean') {
      scalarEntries.push([key, String(val)]);
    }
  }

  if (scalarEntries.length > 0) {
    groups.unshift({ group: 'summary', entries: scalarEntries });
  }
  return groups;
}

export function extractTriageSamples(
  report: BenchReportSummary | null
): TriageSampleRecord[] {
  if (!report) return [];
  const tr = isPlainRecord(report.triage_replay) ? report.triage_replay : null;
  const rawSamples = Array.isArray(tr?.samples)
    ? tr.samples
    : Array.isArray(report.samples)
      ? report.samples
      : [];

  const out: TriageSampleRecord[] = [];
  for (const item of rawSamples) {
    if (!isPlainRecord(item)) continue;
    const guards = Array.isArray(item.guard_signals)
      ? item.guard_signals.map((g) => String(g))
      : [];
    out.push({
      id: typeof item.id === 'string' ? item.id : undefined,
      signal_type: String(item.signal_type ?? ''),
      classification: String(item.classification ?? ''),
      workflow_scene: String(item.workflow_scene ?? ''),
      harness_lock: String(item.harness_lock ?? ''),
      recommended_tier: String(item.recommended_tier ?? ''),
      guard_signals: guards
    });
  }
  return out;
}

export function isSpanOk(span: GatewaySpanDto): boolean {
  if (typeof span.status_ok === 'boolean') return span.status_ok;
  if (typeof span.status_code === 'number') return span.status_code < 400;
  return true;
}

export function ratioPct(used: number, max?: number | null): number {
  if (!max || max <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((used / max) * 100)));
}
