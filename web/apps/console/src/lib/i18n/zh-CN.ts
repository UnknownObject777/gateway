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
    models: '模型与 MCP',
    memory: '记忆与黑板',
    bots: 'Scavenger Bot 拾荒飞轮',
    governance: '企业治理与基准评测'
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
    },
    proposalStatus: {
      pending: '待审批 (pending)',
      approved: '已批准 (approved)',
      rejected: '已驳回 (rejected)'
    },
    memoryKind: {
      pitfall: '避坑经验 (pitfall)',
      dicl_exemplar: '动态范例 (dicl_exemplar)',
      tutor_profile: '教学画像 (tutor_profile)'
    },
    botKind: {
      flywheel_eval: '飞轮评测 (flywheel_eval)',
      sre_finops: '算力与成本巡检 (sre_finops)',
      skill_smith: '技能锻造 (skill_smith)',
      secops_auditor: '安全审计 (secops_auditor)',
      memory_gardener: '记忆园丁 (memory_gardener)'
    }
  },
  m3: {
    allClassifications: '全部密级',
    memory: {
      sectionAriaLabel: '双层记忆与黑板',
      activeMemories: '活跃记忆条目',
      totalTemplate: '总计: {count}',
      staleMemories: '待复核陈旧记忆',
      staleSubtitle: '代码锚点漂移候选',
      activeBlackboard: '活跃黑板广播',
      activeBlackboardSubtitle: '跨 Worktree 契约广播',
      archivedBlackboard: '已归档黑板广播',
      archivedBlackboardSubtitle: '经 TTL / 分支合并清理',
      recordCollapsibleTitle: '写入认知记忆（Cognitive Memory）',
      titleAriaLabel: '记忆标题',
      titlePlaceholder: '记忆标题（例如：SQLite WAL busy_timeout 顺序）',
      triggerAriaLabel: '触发条件',
      triggerPlaceholder: '触发场景或条件',
      fixAriaLabel: '推荐修复方案',
      fixPlaceholder: '推荐修复方法或 DICL 范例指导',
      kindAriaLabel: '记忆类别',
      classificationAriaLabel: '记忆密级',
      recordButton: '写入记忆',
      entriesHeading: 'Classification Sluice 密级水闸记忆库',
      searchAriaLabel: '搜索记忆',
      searchPlaceholder: '输入关键词搜索…',
      filterClassificationAriaLabel: '筛选密级',
      filterKindAriaLabel: '筛选记忆类别',
      allKinds: '全部类别',
      searchButton: '搜索',
      resetButton: '重置',
      emptyEntries: '当前 Classification Sluice 筛选条件下暂无匹配记忆条目。',
      scoreTemplate: '相关度: {score}',
      staleBadge: '陈旧',
      triggerPrefix: '触发条件:',
      fixPrefix: '修复建议:',
      recordedToast: '已通过 Classification Sluice 写入记忆',
      recordFailedToast: '写入记忆失败',
      broadcastPostedToast: '已发布 Blackboard 黑板广播',
      broadcastFailedToast: '发布 Blackboard 黑板广播失败'
    },
    blackboard: {
      postCollapsibleTitle: '发布 Blackboard 跨区广播',
      worktreeAriaLabel: 'Worktree ID',
      worktreePlaceholder: 'Worktree ID（例如：wt-m3-t4）',
      classificationAriaLabel: '广播密级',
      summaryAriaLabel: '广播摘要',
      summaryPlaceholder: '面向并行 Worktree 的接口契约变更摘要',
      pathsAriaLabel: '受影响路径',
      pathsPlaceholder: '受影响文件路径（逗号分隔）',
      postButton: '发布广播',
      activeHeading: '活跃 Blackboard 广播列表',
      emptyEntries: '暂无活跃的 Blackboard 广播。',
      batchTemplate: '批次: {id}',
      pathsTemplate: '路径: {paths}'
    },
    bots: {
      sectionAriaLabel: 'Scavenger Bot 常驻拾荒数字员工',
      policyHeading: 'Scavenger Policy 退避策略与事件总线',
      canScavengeReady: 'can_scavenge: 空闲可执行',
      canScavengeDeferred: 'can_scavenge: 负载退避中',
      disabledBadge: '已禁用',
      inflightRequestsTemplate: '在途请求: {count}',
      droppedEventsTemplate: '丢弃事件: {count}',
      queuedEventsTemplate: '排队事件: {count}',
      pendingProposalsTemplate: '待审提案: {count}',
      allBots: '全部 Bot',
      selectBotAriaLabel: '选择 Scavenger Bot',
      runCycleButton: '执行拾荒周期',
      morningBriefBadge: '晨间简报',
      briefPrunedBlackboardTemplate: '清理黑板广播: {count}',
      briefStaleMemoriesTemplate: '标记陈旧记忆: {count}',
      briefCompletedCardsTemplate: '处理完结卡片: {count}',
      briefPendingProposalsTemplate: '待审提案数: {count}',
      briefAlerts24hTemplate: '24h 告警数: {count}',
      briefBrokenAnchorsTemplate: '失效代码锚点: {paths}',
      queueHeadingTemplate: '提案人工审批队列 ({count})',
      filterStatusAriaLabel: '筛选提案状态',
      allProposals: '全部提案',
      loadingProposals: '正在加载 Scavenger Bot 提案…',
      emptyProposals: '当前筛选条件下暂无提案。',
      approveButton: '批准',
      rejectButton: '驳回',
      recentRunsHeading: '近期 Bot 运行记录',
      colBot: 'Bot 岗位',
      colState: '执行状态',
      colCounts: '事件 / 提案 / 告警',
      colSummary: '执行摘要',
      emptyRuns: '暂无 Scavenger Bot 运行记录。',
      stateDeferred: '负载退避',
      stateCompleted: '已完成',
      filterFailedToast: '筛选提案失败',
      cycleDeferredToast: '当前前台负载活跃，拾荒周期已退避延后',
      cycleCompletedTemplate: '拾荒周期执行完成（共 {count} 次运行）',
      cycleFailedToast: '拾荒周期执行失败',
      approvedToastTemplate: '提案 {id} 已批准生效',
      approveFailedToast: '批准提案失败',
      rejectedToastTemplate: '提案 {id} 已驳回',
      rejectFailedToast: '驳回提案失败'
    },
    governance: {
      sectionAriaLabel: '企业级合规治理与基准评测',
      switchesHeading: '企业级治理与可逆脱敏开关',
      defaultRoleTemplate: '默认角色: {role}',
      switchEnterprise: '企业治理总开关',
      switchOidc: 'OIDC 鉴权',
      switchCasbin: 'Casbin 五元组水闸',
      switchPseudonymization: 'Reversible Pseudonymization 可逆假名化',
      switchOtel: 'OTLP 追踪器',
      badgeEnabled: '已启用',
      badgeDisabled: '已关闭',
      badgeEnforcing: '强制拦截中',
      badgeActive: '运行中',
      badgeExporting: '导出中',
      badgeRingOnly: '仅内存环形缓冲',
      patternsMetaTemplate: '规则数: {base} (+{dynamic})',
      quotasHeading: '三维配额账本（角色 × 密级 × 场景）',
      emptyQuotas: '暂未配置三维配额规则。',
      quotaProgressAriaTemplate: '{role} {classification} {scene} Token 配额使用率',
      benchHeading: 'Agentic-Gateway-Bench 基准评测',
      benchSummaryGroup: '评测总览',
      benchUnavailableBadge: '评测执行器未挂载',
      benchPassed: '通过',
      benchFailed: '未通过',
      selectSuiteAriaLabel: '选择基准评测套件',
      suiteAll: '全量套件 (all)',
      suiteTriage: 'L3 Shadow Replay 分流回放 (triage)',
      suiteExpA: '实验 A — 外骨骼编译增益 (exp-a)',
      suiteExpB: '实验 B — 混沌上游抗压 HIR (exp-b)',
      suiteExpC: '实验 C — 64 路并发 SSE 可逆脱敏 (exp-c)',
      runBenchButton: '运行基准评测',
      emptyBench: '尚未加载基准报告，请选择评测套件并点击“运行基准评测”。',
      benchCompletedToastTemplate: "基准套件 '{suite}' 执行完成",
      benchUnavailableAlertTemplate:
        '评测执行器不可用（HTTP {status}）：请挂载内置评测器启动网关或直接运行 gw bench。',
      benchUnavailableToastTemplate: '评测执行器不可用 ({status})',
      benchUnavailableToastDesc: '请通过 CLI 运行 `gw bench` 或在网关挂载内置评测执行器。',
      benchFailedToast: '基准评测执行失败',
      otelHeading: '已脱敏 OpenTelemetry 审计 Span',
      otelCountersTemplate: '已导出: {exported} · 丢弃: {dropped}',
      emptySpans: '暂无近期 OpenTelemetry 审计 Span。',
      spanOk: '正常',
      spanError: '异常',
      traceIdTemplate: '追踪 ID: {id}'
    },
    triageSamples: {
      heading: 'L3 TriageRecordOutput 分流样本（六字段 Schema）',
      countTemplate: '共展示 {count} 条样本',
      tableAriaLabel: 'L3 TriageRecordOutput 分流样本'
    }
  },
  uiShell: {
    primaryNavAriaLabel: '主导航',
    expandSidebarAriaLabel: '展开侧边栏',
    collapseSidebarAriaLabel: '折叠侧边栏',
    dismissNotificationAriaLabel: '关闭通知'
  }
};
