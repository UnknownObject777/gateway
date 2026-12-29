import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import {
  applyTheme,
  NO_FOUC_THEME_INIT_SCRIPT,
  type ArchivedLogSlice,
  type KanbanCardData,
  type ProposalItem
} from '../src/index.js';
import {
  ArchivedLogViewer,
  DiffBlock,
  KanbanBoard,
  KanbanCard,
  ProposalApprovalCard,
  ReasoningCollapsible,
  ToolCallTrace,
  TrackStatusBadge
} from '../src/agentic/index.js';

const sampleCard: KanbanCardData = {
  id: 'card-12345678',
  title: 'Lower flash virtual tools',
  description: 'Implement strict single-quote escaping',
  column_state: 'in_progress',
  scene: 'refactor',
  classification: 'internal_L2',
  depends_on: ['dep-99998888'],
  review_rejections: 1,
  max_review_rejections: 3,
  origin_model_family: 'deepseek',
  has_active_lease: true,
  is_unblocked: true,
  lease_worktree_id: 'wt-m2-t2',
  lease_expires_at_ms: 1_000_000 + 185_000,
  archived_blob_ids: ['blob_abc12345'],
  created_at_ms: 900_000,
  updated_at_ms: 950_000
};

describe('@gateway/ui agentic & theme engine', () => {
  it('applies light, dark, oled-dark, high-contrast, and text scale cleanly', () => {
    const root = document.createElement('html');

    applyTheme(root, { preference: 'light', textScale: 1.1 });
    expect(root.classList.contains('light')).toBe(true);
    expect(root.classList.contains('dark')).toBe(false);
    expect(root.style.getPropertyValue('--app-text-scale')).toBe('1.1');

    applyTheme(root, { preference: 'oled-dark', highContrast: true });
    expect(root.classList.contains('dark')).toBe(true);
    expect(root.classList.contains('oled-dark')).toBe(true);
    expect(root.classList.contains('high-contrast')).toBe(true);
    expect(root.classList.contains('light')).toBe(false);

    expect(NO_FOUC_THEME_INIT_SCRIPT).toContain("classList.toggle('light',!isDark)");
  });

  it('renders ReasoningCollapsible with shimmer when streaming', () => {
    const { container } = render(ReasoningCollapsible, {
      props: { content: 'Analyzing AST...', streaming: true }
    });
    expect(container.querySelector('.shimmer')).toHaveTextContent('Thinking…');
  });

  it('renders ToolCallTrace with lowered command and blob inspect action', async () => {
    const onInspect = vi.fn();
    render(ToolCallTrace, {
      props: {
        open: true,
        entry: {
          id: 'tc-1',
          name: 'safe_code_search',
          lowered_to: 'pwsh',
          arguments_raw: '{"pattern":"CardLease"}',
          lowered_command: "rg -n --fixed-strings -- 'CardLease' '.'",
          status: 'folded',
          archived_blob_id: 'blob_11223344',
          duration_ms: 42
        },
        oninspectblob: onInspect
      }
    });

    expect(screen.getByText(/safe_code_search -> pwsh/)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: /Inspect Archived Log/ }));
    expect(onInspect).toHaveBeenCalledWith('blob_11223344');
  });

  it('renders ArchivedLogViewer and supports paging and jump form', async () => {
    const onPage = vi.fn();
    const slice: ArchivedLogSlice = {
      blob_id: 'blob_11223344',
      total_lines: 450,
      total_bytes: 20480,
      start_line: 1,
      end_line: 200,
      lines: ['line one', 'error: simulated failure']
    };
    render(ArchivedLogViewer, { props: { slice, onpage: onPage } });

    expect(screen.getByText('blob_11223344')).toBeInTheDocument();
    expect(screen.getByText('error: simulated failure')).toBeInTheDocument();

    const nextBtn = screen.getByRole('button', { name: /Next 200/ });
    await fireEvent.click(nextBtn);
    expect(onPage).toHaveBeenCalledWith(201, 400);
  });

  it('renders 5 active columns by default and 6 columns when showDone is true', async () => {
    const { container, rerender } = render(KanbanBoard, {
      props: { cards: [sampleCard], showDone: false, nowMs: 1_000_000 }
    });
    expect(container.querySelectorAll('[data-kanban-column]')).toHaveLength(5);
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('Lease: wt-m2-t2');
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('3m 5s');

    await rerender({ cards: [sampleCard], showDone: true, nowMs: 1_000_000 });
    expect(container.querySelectorAll('[data-kanban-column]')).toHaveLength(6);
  });

  it('triggers Ask resolution and Human Gate -> Done callbacks on KanbanCard', async () => {
    const onResolveAsk = vi.fn();
    const blockedCard: KanbanCardData = {
      ...sampleCard,
      id: 'card-ask',
      column_state: 'backlog_ask',
      lease_active: false,
      ask_blocker: {
        question: 'Select target shell',
        choices: [{ id: 'pwsh', label: 'PowerShell' }]
      }
    };
    render(KanbanCard, { props: { card: blockedCard, onresolveask: onResolveAsk } });
    await fireEvent.click(screen.getByRole('button', { name: 'Resolve Ask' }));
    expect(onResolveAsk).toHaveBeenCalledWith(blockedCard);

    const onApprove = vi.fn();
    const gateCard: KanbanCardData = {
      ...sampleCard,
      id: 'card-gate',
      column_state: 'human_gate',
      lease_active: false
    };
    render(KanbanCard, { props: { card: gateCard, onapprove: onApprove } });
    await fireEvent.click(screen.getByRole('button', { name: /Approve -> Done/ }));
    expect(onApprove).toHaveBeenCalledWith('card-gate');

    const blockedReadyCard: KanbanCardData = {
      ...sampleCard,
      id: 'card-blocked-ready',
      column_state: 'ready',
      has_active_lease: false,
      is_unblocked: false
    };
    render(KanbanCard, { props: { card: blockedReadyCard } });
    expect(screen.getByText('blocked by deps')).toBeInTheDocument();
  });

  it('renders TrackStatusBadge, DiffBlock, and ProposalApprovalCard', async () => {
    render(TrackStatusBadge, {
      props: {
        track: {
          track_id: 'nvidia_nim',
          state: 'degraded',
          configured: true,
          consecutive_failures: 1,
          total_requests: 12,
          failed_requests: 1,
          last_error_code: 429
        }
      }
    });
    expect(screen.getByText('degraded')).toBeInTheDocument();

    render(DiffBlock, {
      props: { filename: 'src/lib.rs', diff: '@@ -1,2 +1,2 @@\n-old line\n+new line' }
    });
    expect(screen.getByText('src/lib.rs')).toBeInTheDocument();

    const onApprove = vi.fn();
    const proposal: ProposalItem = {
      id: 'prop-1',
      title: 'Prune stale prompt snippet',
      summary: 'Reduces token overhead by 12%',
      category: 'prompt-tuning',
      classification: 'internal_L2',
      diff: '-old\n+new',
      status: 'pending'
    };
    render(ProposalApprovalCard, { props: { proposal, onapprove: onApprove } });
    await fireEvent.click(screen.getByRole('button', { name: 'Approve' }));
    expect(onApprove).toHaveBeenCalledWith('prop-1');
  });
});
