export const en = {
  meta: {
    pageTitle: 'Agentic AI Gateway — Console'
  },
  shell: {
    appTitle: 'Agentic AI Gateway',
    consoleTitle: 'Gateway Console',
    statusPrefix: 'status',
    offline: 'offline',
    probing: 'probing…',
    archivedLogs: 'Archived Logs',
    themeAriaLabel: 'Theme',
    highContrastShort: 'HC',
    highContrastAriaLabel: 'High Contrast Mode',
    refresh: 'Refresh',
    languageAriaLabel: 'Language'
  },
  nav: {
    sectionAriaLabel: 'Console sections',
    kanban: 'Thin Kanban',
    tracks: 'Compute Tracks',
    models: 'Models & MCP'
  },
  themes: {
    light: 'Light',
    dark: 'Dark',
    oledDark: 'OLED Dark',
    highContrast: 'High Contrast'
  },
  telemetry: {
    sectionAriaLabel: 'Telemetry Metrics',
    totalRequests: 'Total Requests',
    droppedTemplate: 'dropped: {count}',
    tokensHeading: 'Tokens (Prompt / Completion)',
    cachedTemplate: 'cached: {count}',
    costHeading: 'Estimated Cost / Savings',
    savedTemplate: 'saved: ${amount}',
    secretRedactions: 'Secret Redactions',
    tierTemplate: 'tier: {tier}'
  },
  toasts: {
    cardCreated: 'Card created',
    createCardFailed: 'Failed to create card',
    movedCardTemplate: 'Moved card to {target}',
    transitionFailed: 'Transition failed',
    approvedDone: 'Card approved -> Done (lease revoked)',
    approvalFailed: 'Approval failed',
    returnedInProgress: 'Card returned to In Progress',
    returnFailed: 'Return failed',
    askResolved: 'Ask blocker resolved',
    askResolveFailed: 'Failed to resolve Ask blocker'
  },
  kanban: {
    sectionAriaLabel: 'Thin Kanban Board',
    workspaceTitle: 'Thin Kanban Workspace',
    workspaceSubtitle: '5-column active execution state machine with Card Lease & Ask blockers',
    showDone: 'Show Done',
    showDoneAriaLabel: 'Show Done Column',
    endpointUnavailableTemplate: 'Kanban endpoint unavailable: {error}',
    summaryTemplate: 'Showing {cols} columns ({total} total cards)',
    newCardButton: '+ New Card',
    emptyColumn: 'Empty',
    columns: {
      backlog_ask: {
        label: 'Backlog / Ask',
        subtitle: 'Blocked or queued'
      },
      ready: {
        label: 'Ready',
        subtitle: 'Unblocked work'
      },
      in_progress: {
        label: 'In Progress',
        subtitle: 'Active Card Lease'
      },
      ai_review: {
        label: 'AI Review',
        subtitle: 'Heterogeneous review'
      },
      human_gate: {
        label: 'Human Gate',
        subtitle: 'Awaiting sign-off'
      },
      done: {
        label: 'Done',
        subtitle: 'Terminal & lease revoked'
      }
    },
    card: {
      leasePrefix: 'Lease',
      worktreeFallback: 'worktree',
      leaseActive: 'active',
      leaseRemainingMinSecTemplate: '{minutes}m {seconds}s',
      leaseRemainingSecTemplate: '{seconds}s',
      originPrefix: 'origin',
      rejectsTemplate: 'rejects {count}/{max}',
      blockedByDeps: 'blocked by deps',
      depsPrefix: 'deps:',
      askBlockerTitle: 'Ask Blocker',
      resolveAsk: 'Resolve Ask',
      logButtonTemplate: 'Log {id}',
      approveDone: 'Approve -> Done',
      returnCard: 'Return',
      moveToReady: 'Move to Ready',
      startCard: 'Start',
      sendToAiReview: 'Send to AI Review',
      sendToHumanGate: 'Send to Human Gate'
    }
  },
  dialogs: {
    createModalTitle: 'Create Thin Kanban Card',
    titleLabel: 'Title',
    titlePlaceholder: 'Implement cross-platform tool lowering',
    descriptionLabel: 'Description',
    descriptionPlaceholder: 'Scope, invariants, and acceptance notes',
    sceneLabel: 'Workflow Scene',
    classificationLabel: 'Classification',
    dependsOnLabel: 'Depends On (comma IDs)',
    dependsOnPlaceholder: 'card-1, card-2',
    originFamilyLabel: 'Origin Model Family',
    originFamilyPlaceholder: 'deepseek / qwen',
    cancel: 'Cancel',
    createSubmit: 'Create Card',
    resolveAskTitleTemplate: 'Resolve Ask: {title}',
    resolveAskFallbackTitle: 'Resolve Ask Blocker',
    selectDecision: 'Select Decision',
    freeformLabel: 'Freeform Guidance',
    freeformPlaceholder: 'Optional operator guidance or override notes',
    targetColumnLabel: 'Target Column',
    submitResolution: 'Submit Resolution',
    logDrawerTitle: 'Archived Log Viewer',
    logDrawerDefaultSubtitle: 'Tool Output Folding inspection',
    blobIdLabel: 'Blob ID',
    blobIdPlaceholder: 'blob_12345678',
    fetchBlob: 'Fetch Blob',
    closeModalAriaLabel: 'Close modal',
    closeDrawerAriaLabel: 'Close drawer',
    logViewer: {
      rangeTemplate: 'lines {start}–{end} / {total}',
      bytesTemplate: '({bytes} bytes)',
      prevTemplate: 'Prev {count}',
      nextTemplate: 'Next {count}',
      startLineLabel: 'Start line',
      endLineLabel: 'End line',
      loadRangeButton: 'Load Range',
      loadingText: 'Loading archived log slice…',
      emptyHintBeforeBlobId: 'Select or enter a ',
      emptyHintAfterBlobId: ' to inspect archived tool output.'
    }
  },
  tracks: {
    heading: 'Compute Tracks & Circuit Breakers',
    colTrackId: 'Track ID',
    colCircuit: 'Circuit',
    colConfigured: 'Configured',
    colRequests: 'Requests (Total / Failed)',
    colLastError: 'Last Error',
    empty: 'No compute tracks registered.',
    yes: 'yes',
    no: 'no',
    healthzHeading: 'Live /healthz Payload',
    loading: 'Loading…',
    failsTemplate: '({count} fails)'
  },
  models: {
    catalogHeading: 'Model Catalog & Pricing (/v1/models)',
    reloadModels: 'Reload Models',
    colModelId: 'Model ID',
    colTrackOwner: 'Track / Owner',
    colContextMaxOut: 'Context / Max Out',
    colPricing: 'Input / Output ($/tok)',
    colCapabilities: 'Capabilities',
    empty: 'No models loaded.',
    capReasoning: 'reasoning',
    capTools: 'tools',
    capCache: 'cache',
    mcpHeading: 'Control Plane MCP Probe (/mcp)',
    probeInitialize: 'Probe MCP initialize',
    probeToolsList: 'Probe tools/list',
    mcpInitialOutput: 'Click "Probe initialize" or "Probe tools/list" to inspect /mcp JSON-RPC.',
    mcpResponseHeaderTemplate: 'POST /mcp ({method}) -> HTTP {status}',
    mcpErrorTemplate: 'POST /mcp error: {error}'
  },
  enums: {
    workflowScene: {
      ask: 'ask',
      tutor: 'tutor',
      refactor: 'refactor',
      review: 'review',
      migration: 'migration'
    },
    workflowSceneOption: {
      ask: 'ask (read-only)',
      tutor: 'tutor (Socratic)',
      refactor: 'refactor (scoped write)',
      review: 'review (heterogeneous)',
      migration: 'migration (scoped write)'
    },
    projectClassification: {
      public_L1: 'public_L1',
      internal_L2: 'internal_L2',
      secret_L3: 'secret_L3'
    },
    kanbanColumn: {
      backlog_ask: 'backlog_ask',
      ready: 'ready',
      in_progress: 'in_progress',
      ai_review: 'ai_review',
      human_gate: 'human_gate',
      done: 'done'
    },
    routeTrustLevel: {
      untrusted_relay: 'untrusted_relay',
      verified_3rd: 'verified_3rd',
      intranet_private: 'intranet_private'
    },
    trackCircuitState: {
      healthy: 'healthy',
      degraded: 'degraded',
      open: 'open',
      unconfigured: 'unconfigured'
    },
    activeTier: {
      flagship_minimal: 'flagship_minimal',
      flash_guided: 'flash_guided'
    },
    harnessPolicy: {
      lock_file_edit: 'lock_file_edit',
      allow_scoped_write: 'allow_scoped_write',
      suspend_thrashing: 'suspend_thrashing'
    }
  },
  uiShell: {
    primaryNavAriaLabel: 'Primary navigation',
    expandSidebarAriaLabel: 'Expand sidebar',
    collapseSidebarAriaLabel: 'Collapse sidebar',
    dismissNotificationAriaLabel: 'Dismiss notification'
  }
} as const;
