import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import {
  AppSidebarShell,
  ArchivedLogViewer,
  ConfirmDialog,
  DEFAULT_APP_SIDEBAR_SHELL_LABELS,
  DEFAULT_ARCHIVED_LOG_VIEWER_LABELS,
  DEFAULT_CONFIRM_DIALOG_LABELS,
  DEFAULT_DRAWER_LABELS,
  DEFAULT_DROPDOWN_MENU_LABELS,
  DEFAULT_KANBAN_BOARD_LABELS,
  DEFAULT_KANBAN_CARD_LABELS,
  DEFAULT_MODAL_LABELS,
  DEFAULT_PROPOSAL_APPROVAL_CARD_LABELS,
  DEFAULT_REASONING_COLLAPSIBLE_LABELS,
  DEFAULT_RESIZABLE_SIDE_PANEL_LABELS,
  DEFAULT_SENSITIVE_INPUT_LABELS,
  DEFAULT_TOASTER_LABELS,
  DEFAULT_TOOL_CALL_TRACE_LABELS,
  DEFAULT_TRACK_STATUS_BADGE_LABELS,
  Drawer,
  DropdownMenu,
  KanbanBoard,
  KanbanCard,
  Modal,
  ProposalApprovalCard,
  ReasoningCollapsible,
  ResizableSidePanel,
  SensitiveInput,
  Toaster,
  ToolCallTrace,
  TrackStatusBadge,
  type AppSidebarShellLabels,
  type ArchivedLogSlice,
  type ArchivedLogViewerLabels,
  type ConfirmDialogLabels,
  type DrawerLabels,
  type DropdownMenuLabels,
  type KanbanBoardLabels,
  type KanbanCardData,
  type KanbanCardLabels,
  type KanbanColumnLabel,
  type ModalLabels,
  type ProposalApprovalCardLabels,
  type ProposalItem,
  type ReasoningCollapsibleLabels,
  type ResizableSidePanelLabels,
  type SensitiveInputLabels,
  type ToastMessage,
  type ToasterLabels,
  type ToolCallTraceEntry,
  type ToolCallTraceLabels,
  type TrackStatusBadgeLabels,
  type TrackStatusItem
} from '../src/index.js';

function textSnippet(text: string) {
  return createRawSnippet(() => ({
    render: () => `<div>${text}</div>`
  }));
}

const baseCard: KanbanCardData = {
  id: 'card-abcd1234',
  title: 'Harden lease renewal',
  description: 'Ensure atomic CAS transition',
  column_state: 'in_progress',
  scene: 'refactor',
  classification: 'internal_L2',
  depends_on: ['dep-11223344'],
  review_rejections: 1,
  max_review_rejections: 3,
  origin_model_family: 'deepseek',
  has_active_lease: true,
  is_unblocked: true,
  lease_worktree_id: 'wt-pr1',
  lease_expires_at_ms: 1_000_000 + 185_000,
  archived_blob_ids: ['blob_abcdef123456'],
  created_at_ms: 900_000,
  updated_at_ms: 950_000
};

describe('@gateway/ui *Labels defaults, overrides, precedence & live reactivity', () => {
  it('exports all DEFAULT_*_LABELS constants with expected English defaults', () => {
    expect(DEFAULT_KANBAN_CARD_LABELS.leasePrefix).toBe('Lease');
    expect(DEFAULT_KANBAN_CARD_LABELS.worktreeFallback).toBe('worktree');
    expect(DEFAULT_KANBAN_CARD_LABELS.leaseActive).toBe('active');
    expect(DEFAULT_KANBAN_CARD_LABELS.formatLeaseRemaining(3, 5)).toBe('3m 5s');
    expect(DEFAULT_KANBAN_CARD_LABELS.formatLeaseRemaining(0, 42)).toBe('42s');
    expect(DEFAULT_KANBAN_CARD_LABELS.formatRejections(1, 3)).toBe('rejects 1/3');
    expect(DEFAULT_KANBAN_CARD_LABELS.formatLogButton('blob_1234')).toBe('Log blob_1234');

    expect(DEFAULT_KANBAN_BOARD_LABELS.formatSummary(5, 2)).toBe('Showing 5 columns (2 total cards)');
    expect(DEFAULT_KANBAN_BOARD_LABELS.newCardButton).toBe('+ New Card');
    expect(DEFAULT_KANBAN_BOARD_LABELS.emptyColumn).toBe('Empty');

    expect(DEFAULT_ARCHIVED_LOG_VIEWER_LABELS.formatRange(1, 200, 450)).toBe('lines 1–200 / 450');
    expect(DEFAULT_ARCHIVED_LOG_VIEWER_LABELS.formatBytes(2048)).toContain('bytes)');
    expect(DEFAULT_ARCHIVED_LOG_VIEWER_LABELS.formatPrev(200)).toBe('Prev 200');
    expect(DEFAULT_ARCHIVED_LOG_VIEWER_LABELS.formatNext(200)).toBe('Next 200');
    expect(DEFAULT_PROPOSAL_APPROVAL_CARD_LABELS).toEqual({ approve: 'Approve', reject: 'Reject' });
    expect(DEFAULT_REASONING_COLLAPSIBLE_LABELS.formatThoughtDuration(2.34)).toBe('Thought for 2.3s');
    expect(DEFAULT_TOOL_CALL_TRACE_LABELS.formatToolLoweringHeading('pwsh')).toBe('Tool Lowering (pwsh)');
    expect(DEFAULT_TOOL_CALL_TRACE_LABELS.formatInspectArchivedLog('b1')).toBe('Inspect Archived Log (b1)');
    expect(DEFAULT_TRACK_STATUS_BADGE_LABELS.formatFailures(2)).toBe('(2 fails)');

    expect(DEFAULT_SENSITIVE_INPUT_LABELS.placeholder).toBe('vault://secret-ref or token');
    expect(DEFAULT_SENSITIVE_INPUT_LABELS.ariaLabel).toBe('Sensitive input');
    expect(DEFAULT_MODAL_LABELS.closeAriaLabel).toBe('Close modal');
    expect(DEFAULT_DRAWER_LABELS.closeAriaLabel).toBe('Close drawer');
    expect(DEFAULT_CONFIRM_DIALOG_LABELS).toEqual({
      confirm: 'Confirm',
      cancel: 'Cancel',
      closeAriaLabel: 'Close modal'
    });
    expect(DEFAULT_APP_SIDEBAR_SHELL_LABELS).toEqual({
      primaryNavAriaLabel: 'Primary navigation',
      expandSidebarAriaLabel: 'Expand sidebar',
      collapseSidebarAriaLabel: 'Collapse sidebar'
    });
    expect(DEFAULT_TOASTER_LABELS.dismissAriaLabel).toBe('Dismiss notification');
    expect(DEFAULT_RESIZABLE_SIDE_PANEL_LABELS.resizeHandleAriaLabel).toBe('Resize side panel');
    expect(DEFAULT_DROPDOWN_MENU_LABELS.defaultTriggerLabel).toBe('Actions');
  });

  it('supports SensitiveInput partial labels, live reactivity, vault:// invariance, and top-level prop precedence', async () => {
    const zhLabels: Partial<SensitiveInputLabels> = {
      placeholder: '请输入密钥或 vault:// 引用',
      ariaLabel: '敏感输入',
      showSecretText: '显示',
      hideSecretText: '隐藏',
      showSecretAriaLabel: '显示密钥',
      hideSecretAriaLabel: '隐藏密钥'
    };

    const { rerender } = render(SensitiveInput, { props: { value: 'secret-val' } });
    const input = screen.getByLabelText('Sensitive input') as HTMLInputElement;
    expect(input.placeholder).toBe('vault://secret-ref or token');
    expect(screen.getByRole('button', { name: 'Show secret' })).toHaveTextContent('Show');

    // Live switch to zh-CN without remount
    await rerender({ value: 'secret-val', labels: zhLabels });
    expect(screen.getByLabelText('敏感输入')).toBeInTheDocument();
    expect(input.placeholder).toBe('请输入密钥或 vault:// 引用');
    const showBtn = screen.getByRole('button', { name: '显示密钥' });
    expect(showBtn).toHaveTextContent('显示');

    await fireEvent.click(showBtn);
    expect(screen.getByRole('button', { name: '隐藏密钥' })).toHaveTextContent('隐藏');

    // Top-level placeholder & ariaLabel take precedence over labels
    await rerender({
      value: 'vault://nim-key',
      placeholder: 'Top-level placeholder',
      ariaLabel: 'Top-level token',
      labels: zhLabels
    });
    expect(screen.getByLabelText('Top-level token')).toBeInTheDocument();
    expect((screen.getByLabelText('Top-level token') as HTMLInputElement).placeholder).toBe(
      'Top-level placeholder'
    );
    expect(screen.getByTestId('vault-ref-badge')).toHaveTextContent('vault://');
  });

  it('supports Modal, Drawer, and ConfirmDialog labels, ARIA overrides, forwarding, and prop precedence', async () => {
    const zhModal: ModalLabels = { closeAriaLabel: '关闭弹窗' };
    const { rerender: rerenderModal, unmount: unmountModal } = render(Modal, {
      props: { open: true, title: 'Settings', children: textSnippet('Body') }
    });
    expect(screen.getByRole('button', { name: 'Close modal' })).toBeInTheDocument();
    await rerenderModal({ open: true, title: '设置', labels: zhModal, children: textSnippet('Body') });
    expect(screen.getByRole('button', { name: '关闭弹窗' })).toBeInTheDocument();
    unmountModal();

    const zhDrawer: DrawerLabels = { closeAriaLabel: '关闭抽屉' };
    const { rerender: rerenderDrawer, unmount: unmountDrawer } = render(Drawer, {
      props: { open: true, title: 'Logs', children: textSnippet('Log body') }
    });
    expect(screen.getByRole('button', { name: 'Close drawer' })).toBeInTheDocument();
    await rerenderDrawer({ open: true, title: '日志', labels: zhDrawer, children: textSnippet('Log body') });
    expect(screen.getByRole('button', { name: '关闭抽屉' })).toBeInTheDocument();
    unmountDrawer();

    const zhConfirm: Partial<ConfirmDialogLabels> = {
      confirm: '确认',
      cancel: '取消',
      closeAriaLabel: '关闭确认框'
    };
    const { rerender: rerenderConfirm } = render(ConfirmDialog, {
      props: { open: true, title: 'Approve', message: 'Proceed?' }
    });
    expect(screen.getByRole('button', { name: 'Confirm' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Close modal' })).toBeInTheDocument();

    await rerenderConfirm({
      open: true,
      title: '审批',
      message: '确认继续？',
      labels: zhConfirm
    });
    expect(screen.getByRole('button', { name: '确认' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '取消' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭确认框' })).toBeInTheDocument();

    // Explicit confirmLabel / cancelLabel override labels while closeAriaLabel stays active
    await rerenderConfirm({
      open: true,
      title: '审批',
      message: '确认继续？',
      confirmLabel: 'Explicit Confirm',
      cancelLabel: 'Explicit Cancel',
      labels: zhConfirm
    });
    expect(screen.getByRole('button', { name: 'Explicit Confirm' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Explicit Cancel' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭确认框' })).toBeInTheDocument();
  });

  it('supports AppSidebarShell, Toaster, ResizableSidePanel, and DropdownMenu labels and precedence', async () => {
    const zhShell: Partial<AppSidebarShellLabels> = {
      primaryNavAriaLabel: '主导航',
      collapseSidebarAriaLabel: '收起侧边栏',
      expandSidebarAriaLabel: '展开侧边栏'
    };
    const { rerender: rerenderShell } = render(AppSidebarShell, {
      props: { title: 'Gateway', children: textSnippet('Main') }
    });
    expect(screen.getByRole('complementary', { name: 'Primary navigation' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Collapse sidebar' })).toBeInTheDocument();

    await rerenderShell({ title: '网关', labels: zhShell, children: textSnippet('Main') });
    expect(screen.getByRole('complementary', { name: '主导航' })).toBeInTheDocument();
    const collapseBtn = screen.getByRole('button', { name: '收起侧边栏' });
    await fireEvent.click(collapseBtn);
    expect(screen.getByRole('button', { name: '展开侧边栏' })).toBeInTheDocument();

    const toast: ToastMessage = { id: 't1', title: 'Saved', variant: 'success' };
    const zhToaster: ToasterLabels = { dismissAriaLabel: '关闭通知' };
    const { rerender: rerenderToaster } = render(Toaster, {
      props: { toasts: [toast], ondismiss: vi.fn() }
    });
    expect(screen.getByRole('button', { name: 'Dismiss notification' })).toBeInTheDocument();
    await rerenderToaster({ toasts: [toast], ondismiss: vi.fn(), labels: zhToaster });
    expect(screen.getByRole('button', { name: '关闭通知' })).toBeInTheDocument();

    const zhPanel: ResizableSidePanelLabels = { resizeHandleAriaLabel: '调整侧边栏宽度' };
    const { rerender: rerenderPanel } = render(ResizableSidePanel, {
      props: { children: textSnippet('Content') }
    });
    expect(screen.getByRole('separator', { name: 'Resize side panel' })).toBeInTheDocument();
    await rerenderPanel({ labels: zhPanel, children: textSnippet('Content') });
    expect(screen.getByRole('separator', { name: '调整侧边栏宽度' })).toBeInTheDocument();

    const zhMenu: DropdownMenuLabels = { defaultTriggerLabel: '操作' };
    const items = [{ id: 'a', label: 'Alpha' }];
    const { rerender: rerenderMenu } = render(DropdownMenu, { props: { items } });
    expect(screen.getByRole('button', { name: /Actions/ })).toBeInTheDocument();
    await rerenderMenu({ items, labels: zhMenu });
    expect(screen.getByRole('button', { name: /操作/ })).toBeInTheDocument();
    // Top-level label overrides labels.defaultTriggerLabel
    await rerenderMenu({ items, label: '主题', labels: zhMenu });
    expect(screen.getByRole('button', { name: /主题/ })).toBeInTheDocument();
  });

  it('supports KanbanBoard and KanbanCard partial zh-CN overrides, live reactivity, and all card states', async () => {
    const readyColumnOverride: KanbanColumnLabel = { label: '就绪', subtitle: '无阻塞任务' };
    const zhBoardLabels: Partial<KanbanBoardLabels> = {
      formatSummary: (cols, total) => `当前显示 ${cols} 列（共 ${total} 张卡片）`,
      newCardButton: '+ 新建卡片',
      emptyColumn: '暂无卡片',
      columns: {
        ready: readyColumnOverride
      },
      card: {
        leasePrefix: '租约',
        worktreeFallback: '默认工作树',
        leaseActive: '生效中',
        formatLeaseRemaining: (m, s) => (m > 0 ? `${m}分 ${s}秒` : `${s}秒`),
        originPrefix: '来源',
        formatRejections: (c, m) => `退回 ${c}/${m}`,
        blockedByDeps: '等待前置依赖',
        depsPrefix: '依赖:',
        askBlockerTitle: '阻塞提问',
        resolveAsk: '处理提问',
        formatLogButton: (id) => `日志 ${id}`,
        approveDone: '批准 -> 完成',
        returnCard: '退回',
        moveToReady: '移至就绪',
        startCard: '开始执行',
        sendToAiReview: '送审 AI',
        sendToHumanGate: '送审人工闸门',
        sceneLabels: { refactor: '重构' },
        classificationLabels: { internal_L2: '内部 L2' }
      }
    };

    const { rerender } = render(KanbanBoard, {
      props: {
        cards: [baseCard],
        showDone: true,
        nowMs: 1_000_000,
        oncreatecard: vi.fn(),
        onmove: vi.fn(),
        oninspectblob: vi.fn()
      }
    });

    expect(screen.getByText('Showing 6 columns (1 total cards)')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '+ New Card' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Ready' })).toBeInTheDocument();
    expect(screen.getAllByText('Empty').length).toBeGreaterThan(0);
    expect(screen.getByText('refactor')).toBeInTheDocument();
    expect(screen.getByText('internal_L2')).toBeInTheDocument();
    expect(screen.getByText('origin:deepseek')).toBeInTheDocument();
    expect(screen.getByText('rejects 1/3')).toBeInTheDocument();
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('Lease: wt-pr1');
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('3m 5s');
    expect(screen.getByRole('button', { name: 'Send to AI Review' })).toBeInTheDocument();

    // Live switch to zh-CN partial overrides (unspecified columns stay English)
    await rerender({
      cards: [baseCard],
      showDone: true,
      nowMs: 1_000_000,
      oncreatecard: vi.fn(),
      onmove: vi.fn(),
      oninspectblob: vi.fn(),
      labels: zhBoardLabels
    });

    expect(screen.getByText('当前显示 6 列（共 1 张卡片）')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '+ 新建卡片' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: '就绪' })).toBeInTheDocument();
    expect(screen.getByText('无阻塞任务')).toBeInTheDocument();
    // Unspecified column falls back to English default
    expect(screen.getByRole('region', { name: 'Human Gate' })).toBeInTheDocument();
    expect(screen.getAllByText('暂无卡片').length).toBeGreaterThan(0);
    expect(screen.getByText('重构')).toBeInTheDocument();
    expect(screen.getByText('内部 L2')).toBeInTheDocument();
    expect(screen.getByText('来源:deepseek')).toBeInTheDocument();
    expect(screen.getByText('退回 1/3')).toBeInTheDocument();
    expect(screen.getByText('依赖:')).toBeInTheDocument();
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('租约: wt-pr1');
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('3分 5秒');
    expect(screen.getByRole('button', { name: '日志 blob_abcdef1' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '送审 AI' })).toBeInTheDocument();

    // Live switch back to undefined restores defaults
    await rerender({
      cards: [baseCard],
      showDone: true,
      nowMs: 1_000_000,
      oncreatecard: vi.fn(),
      onmove: vi.fn(),
      oninspectblob: vi.fn(),
      labels: undefined
    });
    expect(screen.getByText('Showing 6 columns (1 total cards)')).toBeInTheDocument();

    // Standalone KanbanCard state coverage for remaining action/lease branches
    const zhCardLabels: Partial<KanbanCardLabels> = zhBoardLabels.card ?? {};
    const cardsByState: Array<{ card: KanbanCardData; expectedTexts: string[] }> = [
      {
        card: {
          ...baseCard,
          id: 'c-ask',
          column_state: 'backlog_ask',
          has_active_lease: false,
          depends_on: [],
          review_rejections: 0,
          ask_blocker: { question: 'Pick target', choices: [] }
        },
        expectedTexts: ['阻塞提问', '处理提问']
      },
      {
        card: {
          ...baseCard,
          id: 'c-backlog-clear',
          column_state: 'backlog_ask',
          has_active_lease: false,
          depends_on: [],
          review_rejections: 0,
          ask_blocker: null
        },
        expectedTexts: ['移至就绪']
      },
      {
        card: {
          ...baseCard,
          id: 'c-ready-blocked',
          column_state: 'ready',
          has_active_lease: true,
          lease_worktree_id: null,
          lease_expires_at_ms: null,
          is_unblocked: false,
          depends_on: [],
          review_rejections: 0
        },
        expectedTexts: ['等待前置依赖', '租约: 默认工作树', '生效中', '开始执行']
      },
      {
        card: {
          ...baseCard,
          id: 'c-review-sec',
          column_state: 'ai_review',
          has_active_lease: true,
          lease_expires_at_ms: 1_000_000 + 42_000,
          depends_on: [],
          review_rejections: 0
        },
        expectedTexts: ['42秒', '送审人工闸门']
      },
      {
        card: {
          ...baseCard,
          id: 'c-gate',
          column_state: 'human_gate',
          has_active_lease: false,
          depends_on: [],
          review_rejections: 0
        },
        expectedTexts: ['批准 -> 完成', '退回']
      }
    ];

    for (const item of cardsByState) {
      const { unmount } = render(KanbanCard, {
        props: {
          card: item.card,
          nowMs: 1_000_000,
          labels: zhCardLabels,
          onmove: vi.fn(),
          onresolveask: vi.fn(),
          onapprove: vi.fn(),
          onreject: vi.fn()
        }
      });
      for (const expectedText of item.expectedTexts) {
        expect(screen.getByText(expectedText)).toBeInTheDocument();
      }
      unmount();
    }
  });

  it('supports ArchivedLogViewer, ProposalApprovalCard, ReasoningCollapsible, ToolCallTrace, and TrackStatusBadge labels', async () => {
    const zhViewer: Partial<ArchivedLogViewerLabels> = {
      formatRange: (s, e, t) => `第 ${s}–${e} 行 / 共 ${t} 行`,
      formatBytes: (b) => `(${b} 字节)`,
      formatPrev: (n) => `上一页 ${n}`,
      formatNext: (n) => `下一页 ${n}`,
      startLineLabel: '起始行',
      endLineLabel: '结束行',
      loadRangeButton: '加载范围',
      loadingText: '正在加载归档日志分片…',
      emptyHintBeforeBlobId: '请选择或输入 ',
      emptyHintAfterBlobId: ' 以查看归档输出。'
    };

    const slice: ArchivedLogSlice = {
      blob_id: 'blob_001',
      total_lines: 400,
      total_bytes: 1024,
      start_line: 1,
      end_line: 200,
      lines: ['ok']
    };

    const { rerender: rerenderViewer } = render(ArchivedLogViewer, {
      props: { slice: null, loading: false, onpage: vi.fn() }
    });
    expect(screen.getByText(/Select or enter a/)).toBeInTheDocument();

    await rerenderViewer({ slice: null, loading: false, onpage: vi.fn(), labels: zhViewer });
    expect(screen.getByText(/请选择或输入/)).toBeInTheDocument();
    expect(screen.getByText(/以查看归档输出。/)).toBeInTheDocument();

    await rerenderViewer({ slice: null, loading: true, onpage: vi.fn(), labels: zhViewer });
    expect(screen.getByText('正在加载归档日志分片…')).toBeInTheDocument();

    await rerenderViewer({ slice, loading: false, onpage: vi.fn(), labels: zhViewer });
    expect(screen.getByText('第 1–200 行 / 共 400 行')).toBeInTheDocument();
    expect(screen.getByText('(1024 字节)')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '上一页 200' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '下一页 200' })).toBeInTheDocument();
    expect(screen.getByLabelText('起始行')).toBeInTheDocument();
    expect(screen.getByLabelText('结束行')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '加载范围' })).toBeInTheDocument();

    // ProposalApprovalCard
    const proposal: ProposalItem = {
      id: 'p1',
      title: 'Tune prompt',
      summary: 'Trim noise',
      category: 'routing',
      classification: 'public_L1',
      diff: '-a\n+b',
      status: 'pending'
    };
    const zhProposal: Partial<ProposalApprovalCardLabels> = {
      approve: '批准',
      reject: '拒绝',
      statusLabels: { pending: '待审批' },
      classificationLabels: { public_L1: '公开 L1' }
    };
    const { rerender: rerenderProposal } = render(ProposalApprovalCard, {
      props: { proposal, onapprove: vi.fn(), onreject: vi.fn() }
    });
    expect(screen.getByRole('button', { name: 'Approve' })).toBeInTheDocument();
    await rerenderProposal({ proposal, onapprove: vi.fn(), onreject: vi.fn(), labels: zhProposal });
    expect(screen.getByRole('button', { name: '批准' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '拒绝' })).toBeInTheDocument();
    expect(screen.getByText('待审批')).toBeInTheDocument();
    expect(screen.getByText('公开 L1')).toBeInTheDocument();

    // ReasoningCollapsible
    const zhReasoning: Partial<ReasoningCollapsibleLabels> = {
      thinkingTitle: '思考中…',
      formatThoughtDuration: (s) => `已思考 ${s.toFixed(1)} 秒`,
      reasoningTraceTitle: '推理轨迹',
      waitingText: '正在等待推理输出…',
      emptyText: '暂无推理内容。'
    };
    const { rerender: rerenderReasoning } = render(ReasoningCollapsible, {
      props: { content: '', streaming: true, open: true }
    });
    expect(screen.getByText('Thinking…')).toBeInTheDocument();
    expect(screen.getByText('Waiting for reasoning tokens…')).toBeInTheDocument();

    await rerenderReasoning({ content: '', streaming: true, open: true, labels: zhReasoning });
    expect(screen.getByText('思考中…')).toBeInTheDocument();
    expect(screen.getByText('正在等待推理输出…')).toBeInTheDocument();

    await rerenderReasoning({
      content: 'Done',
      streaming: false,
      durationSec: 1.5,
      open: true,
      labels: zhReasoning
    });
    expect(screen.getByText('已思考 1.5 秒')).toBeInTheDocument();

    await rerenderReasoning({
      content: '',
      streaming: false,
      durationSec: undefined,
      open: true,
      labels: zhReasoning
    });
    expect(screen.getByText('推理轨迹')).toBeInTheDocument();
    expect(screen.getByText('暂无推理内容。')).toBeInTheDocument();

    // ToolCallTrace
    const entry: ToolCallTraceEntry = {
      id: 'tc-9',
      name: 'safe_read',
      lowered_to: null,
      arguments_raw: '{}',
      lowered_command: 'Get-Content README.md',
      status: 'folded',
      output_preview: 'truncated',
      archived_blob_id: 'blob_xyz'
    };
    const zhTrace: Partial<ToolCallTraceLabels> = {
      argumentsHeading: '参数',
      formatToolLoweringHeading: (t) => `工具降级 (${t})`,
      shellFallback: '终端',
      outputHeading: '输出',
      formatInspectArchivedLog: (id) => `查看归档日志 (${id})`,
      statusLabels: { folded: '已折叠' }
    };
    const { rerender: rerenderTrace } = render(ToolCallTrace, {
      props: { entry, open: true, oninspectblob: vi.fn() }
    });
    expect(screen.getByText('Tool Lowering (shell)')).toBeInTheDocument();
    await rerenderTrace({ entry, open: true, oninspectblob: vi.fn(), labels: zhTrace });
    expect(screen.getByText('已折叠')).toBeInTheDocument();
    expect(screen.getByText('参数')).toBeInTheDocument();
    expect(screen.getByText('工具降级 (终端)')).toBeInTheDocument();
    expect(screen.getByText('输出')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '查看归档日志 (blob_xyz)' })).toBeInTheDocument();

    // TrackStatusBadge
    const track: TrackStatusItem = {
      track_id: 'nvidia_nim',
      state: 'degraded',
      configured: true,
      consecutive_failures: 2,
      total_requests: 10,
      failed_requests: 2
    };
    const zhTrack: Partial<TrackStatusBadgeLabels> = {
      stateLabels: { degraded: '降级' },
      formatFailures: (n) => `(失败 ${n} 次)`
    };
    const { rerender: rerenderTrack } = render(TrackStatusBadge, { props: { track } });
    expect(screen.getByText('degraded')).toBeInTheDocument();
    expect(screen.getByText('(2 fails)')).toBeInTheDocument();

    await rerenderTrack({ track, labels: zhTrack });
    expect(screen.getByText('降级')).toBeInTheDocument();
    expect(screen.getByText('(失败 2 次)')).toBeInTheDocument();

    // Unmapped runtime state falls back cleanly
    await rerenderTrack({
      track: { ...track, state: 'custom_state' },
      labels: zhTrack
    });
    expect(screen.getByText('custom_state')).toBeInTheDocument();
  });

  it('falls back cleanly to English defaults when partial labels omit nested fields', async () => {
    // KanbanBoard with only columns.ready provided
    const { unmount: unmountBoard } = render(KanbanBoard, {
      props: {
        cards: [baseCard],
        showDone: true,
        nowMs: 1_000_000,
        labels: {
          columns: {
            ready: { label: '就绪', subtitle: '等待执行' }
          }
        }
      }
    });
    expect(screen.getByRole('region', { name: '就绪' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'In Progress' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Done' })).toBeInTheDocument();
    expect(screen.getByText('Showing 6 columns (1 total cards)')).toBeInTheDocument();
    expect(screen.queryByText(/undefined/i)).not.toBeInTheDocument();
    unmountBoard();

    // KanbanBoard with only card.sceneLabels.ask provided
    const { unmount: unmountBoardCard } = render(KanbanBoard, {
      props: {
        cards: [baseCard],
        nowMs: 1_000_000,
        labels: {
          card: {
            sceneLabels: { ask: '提问' }
          }
        }
      }
    });
    expect(screen.getByText('refactor')).toBeInTheDocument();
    expect(screen.getByText('internal_L2')).toBeInTheDocument();
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('Lease: wt-pr1');
    expect(screen.queryByText(/undefined/i)).not.toBeInTheDocument();
    unmountBoardCard();

    // ProposalApprovalCard, ToolCallTrace, TrackStatusBadge with partial nested maps
    const { unmount: unmountProp } = render(ProposalApprovalCard, {
      props: {
        proposal: {
          id: 'p2',
          title: 'T',
          summary: 'S',
          category: 'c',
          classification: 'secret_L3',
          diff: '+a',
          status: 'approved'
        },
        labels: {
          statusLabels: { pending: '待审批' },
          classificationLabels: { public_L1: '公开 L1' }
        }
      }
    });
    expect(screen.getByText('approved')).toBeInTheDocument();
    expect(screen.getByText('secret_L3')).toBeInTheDocument();
    unmountProp();

    const { unmount: unmountTrace } = render(ToolCallTrace, {
      props: {
        entry: {
          id: 'tc-p',
          name: 'safe_read',
          arguments_raw: '{}',
          status: 'error'
        },
        open: true,
        labels: { statusLabels: { running: '运行中' } }
      }
    });
    expect(screen.getByText('error')).toBeInTheDocument();
    expect(screen.getByText('Arguments')).toBeInTheDocument();
    unmountTrace();

    const { unmount: unmountTrack } = render(TrackStatusBadge, {
      props: {
        track: {
          track_id: 't1',
          state: 'open',
          configured: true,
          consecutive_failures: 3,
          total_requests: 5,
          failed_requests: 3
        },
        labels: { stateLabels: { healthy: '健康' } }
      }
    });
    expect(screen.getByText('open')).toBeInTheDocument();
    expect(screen.getByText('(3 fails)')).toBeInTheDocument();
    unmountTrack();
  });

  it('handles KanbanCard lease timing boundaries (0s, 59s, 60s, 125s), deps, rejections, and ask_blocker', () => {
    const nowMs = 1_000_000;
    const timings = [
      { deltaMs: 0, expected: '0s' },
      { deltaMs: 59_000, expected: '59s' },
      { deltaMs: 60_000, expected: '1m 0s' },
      { deltaMs: 125_000, expected: '2m 5s' }
    ];
    for (const { deltaMs, expected } of timings) {
      const { unmount } = render(KanbanCard, {
        props: {
          nowMs,
          card: {
            ...baseCard,
            id: `c-${deltaMs}`,
            lease_expires_at_ms: nowMs + deltaMs,
            has_active_lease: true
          }
        }
      });
      expect(screen.getByTestId('card-lease-badge')).toHaveTextContent(expected);
      unmount();
    }

    const { unmount } = render(KanbanCard, {
      props: {
        nowMs,
        card: {
          ...baseCard,
          id: 'c-meta',
          depends_on: ['dep-aaaabbbb', 'dep-ccccdddd'],
          review_rejections: 2,
          max_review_rejections: 3,
          ask_blocker: { question: 'Need input?', choices: [] }
        }
      }
    });
    expect(screen.getByText('deps:')).toBeInTheDocument();
    expect(screen.getByText('dep-aaaa')).toBeInTheDocument();
    expect(screen.getByText('rejects 2/3')).toBeInTheDocument();
    expect(screen.getByText('Ask Blocker')).toBeInTheDocument();
    expect(screen.getByText('Need input?')).toBeInTheDocument();
    unmount();
  });

  it('handles ArchivedLogViewer boundaries (blobId === null, totalLines === 0, startLine > endLine)', async () => {
    const { rerender, unmount } = render(ArchivedLogViewer, {
      props: { slice: null, loading: false, onpage: vi.fn() }
    });
    expect(screen.getByText(/Select or enter a/)).toBeInTheDocument();

    await rerender({
      slice: {
        blob_id: 'blob_empty',
        total_lines: 0,
        total_bytes: 0,
        start_line: 1,
        end_line: 0,
        lines: []
      },
      loading: false,
      onpage: vi.fn()
    });
    expect(screen.getByText('lines 1–0 / 0')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Prev 200' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Next 200' })).toBeDisabled();

    await rerender({
      slice: {
        blob_id: 'blob_rev',
        total_lines: 100,
        total_bytes: 512,
        start_line: 50,
        end_line: 10,
        lines: []
      },
      loading: false,
      onpage: vi.fn()
    });
    expect(screen.getByText('lines 50–10 / 100')).toBeInTheDocument();
    unmount();
  });

  it('forwards partial ConfirmDialog closeAriaLabel to Modal and respects confirmLabel/cancelLabel precedence', async () => {
    const { rerender, unmount } = render(ConfirmDialog, {
      props: {
        open: true,
        title: 'T',
        message: 'M',
        labels: { closeAriaLabel: '关闭对话框' }
      }
    });
    expect(screen.getByRole('button', { name: 'Confirm' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeInTheDocument();

    await rerender({
      open: true,
      title: 'T',
      message: 'M',
      confirmLabel: 'Proceed',
      labels: { confirm: '确认', cancel: '取消', closeAriaLabel: '关闭对话框' }
    });
    expect(screen.getByRole('button', { name: 'Proceed' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '取消' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeInTheDocument();
    unmount();
  });

  it('regression: KanbanCard falls back to worktreeFallback when lease_worktree_id is empty string', () => {
    render(KanbanCard, {
      props: {
        nowMs: 1_000_000,
        card: {
          ...baseCard,
          id: 'c-empty-wt',
          lease_worktree_id: '',
          has_active_lease: true
        }
      }
    });
    expect(screen.getByTestId('card-lease-badge')).toHaveTextContent('Lease: worktree');
  });

  it('regression: explicit undefined keys in Partial<*Labels> do not clobber English defaults', () => {
    render(ConfirmDialog, {
      props: {
        open: true,
        title: 'Confirm title',
        message: 'Confirm msg',
        labels: { confirm: undefined, cancel: undefined, closeAriaLabel: undefined }
      }
    });
    expect(screen.getByRole('button', { name: 'Confirm' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Close modal' })).toBeInTheDocument();
  });
});
