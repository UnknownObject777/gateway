import { vi } from 'vitest';
import type {
  BlackboardEntry,
  BotProposalDto,
  MemoryRecord,
  ScoredMemoryEntry
} from '../src/lib/api.js';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' }
  });
}

export interface M3MockController {
  fetchMock: ReturnType<typeof vi.fn>;
  setBenchUnavailable: (unavailable: boolean) => void;
  setBareProposalsArray: (bare: boolean) => void;
}

export function createM3FetchMock(): M3MockController {
  let benchUnavailable = false;
  let bareProposalsArray = false;

  let memoryEntries: ScoredMemoryEntry[] = [
    {
      record: {
        id: 'mem_01',
        project_id: 'gateway',
        classification: 'internal_L2',
        kind: 'pitfall',
        scene: 'refactor',
        title: 'SQLite WAL busy_timeout ordering',
        trigger_condition: 'Opening shared SQLite connection under concurrent writers',
        error_pattern: 'SQLITE_BUSY on PRAGMA journal_mode = WAL',
        recommended_fix: 'Set PRAGMA busy_timeout = 5000 before PRAGMA journal_mode = WAL',
        anchor_paths: ['crates/gw-memory/src/sqlite.rs'],
        stale: false,
        embedding_dim: 64,
        created_at_ms: 1000,
        updated_at_ms: 1500
      },
      score: 0.912,
      lexical_score: 0.88,
      vector_score: 0.95
    }
  ];

  let blackboardEntries: BlackboardEntry[] = [
    {
      id: 'bb_01',
      batch_id: 'm3-wave2',
      worktree_id: 'wt-m3-t4-rust',
      branch_name: 'feat/m3-t4-runtime',
      classification: 'internal_L2',
      summary: 'Mounted /api/memory/entries and /api/bots/proposals loopback routes',
      affected_paths: ['crates/gw-proxy/src/lib.rs'],
      archived: false,
      expires_at_ms: Date.now() + 3_600_000,
      created_at_ms: 1200
    }
  ];

  let proposals: BotProposalDto[] = [
    {
      id: 'prop_01',
      bot_kind: 'secops_auditor',
      category: 'pseudonym_rule',
      title: 'Add internal billing token pattern',
      summary: 'Detected repeated internal token prefix in scrubbed spans',
      classification: 'internal_L2',
      target_path: 'configs/enterprise.toml',
      diff: '--- a/configs/enterprise.toml\n+++ b/configs/enterprise.toml\n@@ -1,2 +1,3 @@\n+pattern = "BILL-[0-9]{6}"',
      status: 'pending',
      created_at: '2026-12-29T19:00:00.000Z',
      created_at_ms: 2000
    }
  ];

  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : input.toString();
    const method = init?.method ?? 'GET';

    if (url === '/healthz') {
      return jsonResponse({ status: 'ok', active_tier: 'flash_guided', tracks: [], telemetry: {} });
    }
    if (url === '/v1/models') return jsonResponse({ object: 'list', data: [] });
    if (url === '/api/kanban/cards' && method === 'GET') return jsonResponse({ cards: [] });

    if (url.startsWith('/api/memory/entries') && method === 'GET') {
      const parsed = new URL(url, 'http://127.0.0.1:8787');
      const q = parsed.searchParams.get('q')?.toLowerCase() ?? '';
      const cls = parsed.searchParams.get('classification') ?? '';
      const kind = parsed.searchParams.get('kind') ?? '';
      const filtered = memoryEntries.filter(
        (item) =>
          (!q || item.record.title.toLowerCase().includes(q)) &&
          (!cls || item.record.classification === cls) &&
          (!kind || item.record.kind === kind)
      );
      return jsonResponse({
        entries: filtered,
        stats: {
          total_memories: memoryEntries.length + 1,
          active_memories: memoryEntries.length,
          stale_memories: 1,
          active_blackboard_entries: blackboardEntries.length,
          archived_blackboard_entries: 2
        }
      });
    }

    if (url === '/api/memory/entries' && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      const record: MemoryRecord = {
        id: 'mem_02',
        project_id: 'gateway',
        classification: body.classification ?? 'internal_L2',
        kind: body.kind ?? 'pitfall',
        scene: body.scene ?? null,
        title: body.title,
        trigger_condition: body.trigger_condition,
        error_pattern: body.error_pattern ?? '',
        recommended_fix: body.recommended_fix,
        anchor_paths: body.anchor_paths ?? [],
        stale: false,
        embedding_dim: 64,
        created_at_ms: 3000,
        updated_at_ms: 3000
      };
      memoryEntries = [{ record, score: 1.0, lexical_score: 1.0, vector_score: 1.0 }, ...memoryEntries];
      return jsonResponse(record, 201);
    }

    if (url.startsWith('/api/blackboard/entries') && method === 'GET') {
      return jsonResponse({ entries: blackboardEntries });
    }

    if (url === '/api/blackboard/entries' && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      const created: BlackboardEntry = {
        id: 'bb_02',
        batch_id: body.batch_id ?? 'default',
        worktree_id: body.worktree_id,
        branch_name: body.branch_name ?? null,
        classification: body.classification ?? 'internal_L2',
        summary: body.summary,
        affected_paths: body.affected_paths ?? [],
        archived: false,
        expires_at_ms: Date.now() + 3_600_000,
        created_at_ms: 3500
      };
      blackboardEntries = [created, ...blackboardEntries];
      return jsonResponse(created, 201);
    }

    if (url === '/api/bots/status' && method === 'GET') {
      return jsonResponse({
        enabled: true,
        queued_events: 2,
        dropped_events: 0,
        inflight_requests: 0,
        can_scavenge: true,
        pending_proposals: proposals.filter((p) => p.status === 'pending').length,
        recent_runs: [
          {
            id: 'run_01',
            bot_kind: 'memory_gardener',
            started_at_ms: 1000,
            completed_at_ms: 1050,
            deferred_by_load: false,
            events_processed: 5,
            proposals_created: 1,
            alerts_raised: 0,
            summary: 'Pruned 2 expired blackboard broadcasts'
          }
        ],
        latest_morning_brief: {
          generated_at_ms: 1050,
          pruned_blackboard_entries: 2,
          stale_memories_marked: 1,
          broken_anchor_paths: ['crates/old/mod.rs'],
          completed_cards_processed: 4,
          pending_proposals_count: 1,
          total_alerts_last_24h: 0,
          headline: 'Overnight Memory Gardener sweep clean'
        }
      });
    }

    if (url.startsWith('/api/bots/proposals') && method === 'GET') {
      const parsed = new URL(url, 'http://127.0.0.1:8787');
      const status = parsed.searchParams.get('status') ?? '';
      const filtered = status ? proposals.filter((p) => p.status === status) : proposals;
      return jsonResponse(bareProposalsArray ? filtered : { proposals: filtered });
    }

    if (url === '/api/bots/proposals/prop_01/approve' && method === 'POST') {
      proposals = proposals.map((p) => (p.id === 'prop_01' ? { ...p, status: 'approved' } : p));
      return jsonResponse({ proposal: proposals[0] });
    }

    if (url === '/api/bots/proposals/prop_01/reject' && method === 'POST') {
      proposals = proposals.map((p) => (p.id === 'prop_01' ? { ...p, status: 'rejected' } : p));
      return jsonResponse(proposals[0]);
    }

    if (url === '/api/bots/run' && method === 'POST') {
      return jsonResponse({
        deferred_by_load: false,
        runs: [
          {
            id: 'run_02',
            bot_kind: 'secops_auditor',
            started_at_ms: 4000,
            completed_at_ms: 4020,
            deferred_by_load: false,
            events_processed: 3,
            proposals_created: 0,
            alerts_raised: 0,
            summary: 'SecOps sweep completed with zero leaks'
          }
        ],
        morning_brief: null
      });
    }

    if (url === '/api/governance/status' && method === 'GET') {
      return jsonResponse({
        enterprise_enabled: true,
        oidc_enabled: true,
        casbin_enabled: true,
        pseudonymization_enabled: true,
        otel_enabled: true,
        default_role: 'developer',
        pseudonym_pattern_count: 6,
        approved_dynamic_rules_count: 2,
        quotas: [
          {
            role: 'developer',
            classification: 'internal_L2',
            workflow_scene: 'refactor',
            window_seconds: 3600,
            max_tokens: 100000,
            max_cost_usd: 2.5,
            used_tokens: 24500,
            used_cost_usd: 0.42
          }
        ]
      });
    }

    if (url === '/api/governance/traces' && method === 'GET') {
      return jsonResponse({
        exported_spans: 18,
        dropped_spans: 0,
        spans: [
          {
            trace_id: '4bf92f3577b34da6a3ce929d0e0e4736',
            span_id: '00f067aa0ba902b7',
            name: 'gw.proxy.chat_completions',
            status_ok: true,
            attributes: {
              'gw.scene': 'refactor',
              'gw.classification': 'internal_L2',
              'gw.egress_mode': 'pseudonymized_allow',
              'gw.casbin_verdict': 'allow',
              'gw.pseudonym_replacements': 3
            }
          },
          {
            trace_id: '7aa12f3577b34da6a3ce929d0e0e9999',
            span_id: '11f067aa0ba902b8',
            name: 'gw.enterprise.sluice_gate',
            status_ok: false,
            attributes: [
              { key: 'gw.classification', value: 'secret_L3' },
              { key: 'gw.casbin_verdict', value: 'deny' }
            ]
          }
        ]
      });
    }

    if (url === '/api/bench/latest' && method === 'GET') {
      if (benchUnavailable) {
        return jsonResponse({ error: 'Bench runner not attached' }, 503);
      }
      return jsonResponse({
        available: true,
        report: {
          suite: 'all',
          passed: true,
          generated_at_ms: 5000,
          triage_replay: {
            total_samples: 100,
            scene_agreement_rate: 0.94,
            samples: [
              {
                id: 'syn_golden_001',
                signal_type: 'human_turn',
                classification: 'public_L1',
                workflow_scene: 'tutor',
                harness_lock: 'lock_file_edit',
                recommended_tier: 'flash_guided',
                guard_signals: ['skill_candidate']
              },
              {
                id: 'syn_golden_002',
                signal_type: 'subagent_turn',
                classification: 'secret_L3',
                workflow_scene: 'migration',
                harness_lock: 'allow_scoped_write',
                recommended_tier: 'private_elastic',
                guard_signals: ['foldable_log', 'secret_hit']
              }
            ]
          },
          experiment_c: { untrusted_relay_block_rate: 1.0, p95_overhead_ms: 1.8 }
        }
      });
    }

    if (url === '/api/bench/run' && method === 'POST') {
      if (benchUnavailable) {
        return jsonResponse({ error: 'Bench runner not attached' }, 503);
      }
      const body = JSON.parse(String(init?.body ?? '{}'));
      return jsonResponse({
        report: {
          suite: body.suite ?? 'all',
          passed: true,
          generated_at_ms: 6000,
          metrics: { scene_agreement_rate: 0.96, hir_per_10_tasks: 0.4, dlp_block_accuracy: 1.0 }
        }
      });
    }

    return new Response('Not Found', { status: 404 });
  });

  return {
    fetchMock,
    setBenchUnavailable: (unavailable: boolean) => {
      benchUnavailable = unavailable;
    },
    setBareProposalsArray: (bare: boolean) => {
      bareProposalsArray = bare;
    }
  };
}
