import type { TranslationCatalog } from './types.js';

export const zhCN: TranslationCatalog = {
  meta: {
    pageTitle: 'Agentic AI Gateway — 控制台'
  },
  shell: {
    appTitle: 'Agentic AI Gateway',
    consoleTitle: '网关控制台',
    statusPrefix: '状态',
    offline: '离线',
    probing: '探测中…',
    archivedLogs: '归档日志',
    themeAriaLabel: '主题',
    highContrastShort: '高对比',
    highContrastAriaLabel: '高对比度模式',
    refresh: '刷新',
    languageAriaLabel: '语言'
  },
  nav: {
    sectionAriaLabel: '控制台导航',
    kanban: 'Thin Kanban 看板',
    tracks: 'Compute Track 算力轨道',
    models: '模型与 MCP'
  },
  themes: {
    light: '浅色',
    dark: '深色',
    oledDark: 'OLED 纯黑',
    highContrast: '高对比度'
  },
  telemetry: {
    sectionAriaLabel: '遥测指标',
    totalRequests: '总请求数',
    droppedTemplate: '丢弃: {count}',
    tokensHeading: 'Tokens（输入 / 输出）',
    cachedTemplate: '缓存命中: {count}',
    costHeading: '预估成本 / 节省',
    savedTemplate: '已节省: ${amount}',
    secretRedactions: '密钥脱敏次数',
    tierTemplate: '算力档位: {tier}'
  },
  toasts: {
    cardCreated: '卡片已创建',
    createCardFailed: '创建卡片失败',
    movedCardTemplate: '已将卡片移至 {target}',
    transitionFailed: '状态流转失败',
    approvedDone: '已批准 -> 完成（Card Lease 已撤销）',
    approvalFailed: '审批失败',
    returnedInProgress: '卡片已退回进行中',
    returnFailed: '退回失败',
    askResolved: 'Ask 阻塞已解决',
    askResolveFailed: '解决 Ask 阻塞失败'
  },
  kanban: {
    sectionAriaLabel: 'Thin Kanban 看板',
    workspaceTitle: 'Thin Kanban 工作区',
    workspaceSubtitle: '五列执行态流转状态机，支持 Card Lease 与 Ask 阻塞协调',
    showDone: '显示已完成',
    showDoneAriaLabel: '显示已完成列',
    endpointUnavailableTemplate: '看板接口不可用: {error}',
    summaryTemplate: '当前显示 {cols} 列（共 {total} 张卡片）',
    newCardButton: '+ 新建卡片',
    emptyColumn: '暂无卡片',
    columns: {
      backlog_ask: {
        label: '待办 / 阻塞提问',
        subtitle: '等待决策或排队中'
      },
      ready: {
        label: '就绪',
        subtitle: '无阻塞待认领任务'
      },
      in_progress: {
        label: '进行中',
        subtitle: '持有活跃 Card Lease'
      },
      ai_review: {
        label: 'AI 异构审查',
        subtitle: '异构模型交叉评审'
      },
      human_gate: {
        label: '人工审批门',
        subtitle: '等待人工放行'
      },
      done: {
        label: '已完成',
        subtitle: '终态且租约已撤销'
      }
    },
    card: {
      leasePrefix: '租约',
      worktreeFallback: '工作区',
      leaseActive: '生效中',
      leaseRemainingMinSecTemplate: '{minutes}分 {seconds}秒',
      leaseRemainingSecTemplate: '{seconds}秒',
      originPrefix: '来源',
      rejectsTemplate: '驳回 {count}/{max}',
      blockedByDeps: '被前置依赖阻塞',
      depsPrefix: '依赖:',
      askBlockerTitle: 'Ask 阻塞提问',
      resolveAsk: '处理提问',
      logButtonTemplate: '日志 {id}',
      approveDone: '批准 -> 完成',
      returnCard: '退回',
      moveToReady: '移至就绪',
      startCard: '开始执行',
      sendToAiReview: '提交 AI 审查',
      sendToHumanGate: '提交人工审批'
    }
  },
  dialogs: {
    createModalTitle: '新建 Thin Kanban 卡片',
    titleLabel: '标题',
    titlePlaceholder: '实现跨平台 Tool Lowering',
    descriptionLabel: '描述',
    descriptionPlaceholder: '作用域、不变式与验收说明',
    sceneLabel: 'Workflow Scene',
    classificationLabel: '数据密级（Classification Sluice）',
    dependsOnLabel: '前置依赖（逗号分隔 ID）',
    dependsOnPlaceholder: 'card-1, card-2',
    originFamilyLabel: '来源模型族',
    originFamilyPlaceholder: 'deepseek / qwen',
    cancel: '取消',
    createSubmit: '创建卡片',
    resolveAskTitleTemplate: '处理 Ask 阻塞: {title}',
    resolveAskFallbackTitle: '处理 Ask 阻塞',
    selectDecision: '选择决策',
    freeformLabel: '补充人工指导',
    freeformPlaceholder: '可选的操作员指导或覆盖说明',
    targetColumnLabel: '目标列',
    submitResolution: '提交裁决',
    logDrawerTitle: '归档日志检视器',
    logDrawerDefaultSubtitle: 'Tool Output Folding 分页检视',
    blobIdLabel: 'Blob ID',
    blobIdPlaceholder: 'blob_12345678',
    fetchBlob: '读取 Blob',
    closeModalAriaLabel: '关闭弹窗',
    closeDrawerAriaLabel: '关闭抽屉',
    logViewer: {
      rangeTemplate: '第 {start}–{end} 行 / 共 {total} 行',
      bytesTemplate: '({bytes} 字节)',
      prevTemplate: '上一页 {count}',
      nextTemplate: '下一页 {count}',
      startLineLabel: '起始行',
      endLineLabel: '结束行',
      loadRangeButton: '加载区间',
      loadingText: '正在加载归档日志片段…',
      emptyHintBeforeBlobId: '请选择或输入 ',
      emptyHintAfterBlobId: ' 以检视归档工具输出。'
    }
  },
  tracks: {
    heading: 'Compute Track 算力轨道与熔断器',
    colTrackId: '轨道 ID',
    colCircuit: '熔断状态',
    colConfigured: '已配置',
    colRequests: '请求数（总计 / 失败）',
    colLastError: '最近错误码',
    empty: '暂无已注册的 Compute Track。',
    yes: '是',
    no: '否',
    healthzHeading: '实时 /healthz 载荷',
    loading: '加载中…',
    failsTemplate: '({count} 次失败)'
  },
  models: {
    catalogHeading: '模型目录与计价 (/v1/models)',
    reloadModels: '重载模型',
    colModelId: '模型 ID',
    colTrackOwner: '所属轨道 / 归属',
    colContextMaxOut: '上下文 / 最大输出',
    colPricing: '输入 / 输出 ($/tok)',
    colCapabilities: '能力特性',
    empty: '暂未加载模型。',
    capReasoning: '推理',
    capTools: '工具调用',
    capCache: '提示词缓存',
    mcpHeading: 'Control Plane MCP 探测 (/mcp)',
    probeInitialize: '探测 MCP initialize',
    probeToolsList: '探测 tools/list',
    mcpInitialOutput: '点击“探测 MCP initialize”或“探测 tools/list”以检视 /mcp JSON-RPC 响应。',
    mcpResponseHeaderTemplate: 'POST /mcp ({method}) -> HTTP {status}',
    mcpErrorTemplate: 'POST /mcp 请求失败: {error}'
  },
  enums: {
    workflowScene: {
      ask: 'ask（只读）',
      tutor: 'tutor（教学）',
      refactor: 'refactor（受限写）',
      review: 'review（异构审查）',
      migration: 'migration（受限迁移）'
    },
    workflowSceneOption: {
      ask: 'ask（只读）',
      tutor: 'tutor（教学引导）',
      refactor: 'refactor（受限写入）',
      review: 'review（异构审查）',
      migration: 'migration（受限写入）'
    },
    projectClassification: {
      public_L1: 'public_L1（公开）',
      internal_L2: 'internal_L2（内部）',
      secret_L3: 'secret_L3（机密）'
    },
    kanbanColumn: {
      backlog_ask: '待办 / 阻塞提问',
      ready: '就绪',
      in_progress: '进行中',
      ai_review: 'AI 异构审查',
      human_gate: '人工审批门',
      done: '已完成'
    },
    routeTrustLevel: {
      untrusted_relay: '非信任中继 (untrusted_relay)',
      verified_3rd: '可信三方 (verified_3rd)',
      intranet_private: '内网私有 (intranet_private)'
    },
    trackCircuitState: {
      healthy: '健康',
      degraded: '降级',
      open: '熔断',
      unconfigured: '未配置'
    },
    activeTier: {
      flagship_minimal: '旗舰精简 (flagship_minimal)',
      flash_guided: '轻量引导 (flash_guided)'
    },
    harnessPolicy: {
      lock_file_edit: '锁定文件写入 (lock_file_edit)',
      allow_scoped_write: '允许受限写入 (allow_scoped_write)',
      suspend_thrashing: '抑制空转振荡 (suspend_thrashing)'
    }
  },
  uiShell: {
    primaryNavAriaLabel: '主导航',
    expandSidebarAriaLabel: '展开侧边栏',
    collapseSidebarAriaLabel: '折叠侧边栏',
    dismissNotificationAriaLabel: '关闭通知'
  }
};
