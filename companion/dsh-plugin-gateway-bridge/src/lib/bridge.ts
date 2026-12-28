export type WorkflowScene = 'ask' | 'tutor' | 'refactor' | 'review' | 'migration';

export type ProjectClassification = 'public_L1' | 'internal_L2' | 'secret_L3';

export type HarnessPolicy = 'lock_file_edit' | 'allow_scoped_write' | 'suspend_thrashing';

export interface LocalDiagnostics {
  lspErrors: number;
  gitDirty: boolean;
}

export interface BridgeConfig {
  gatewayUrl: string;
  scene: WorkflowScene;
  classification: ProjectClassification;
  worktreeId?: string;
  runId?: string;
}

export interface ToolGuardDecision {
  allowed: boolean;
  reason?: string;
}

export interface GatewayBridge {
  readonly name: string;
  readonly gatewayUrl: string;
  buildRequestHeaders(diagnostics?: LocalDiagnostics): Record<string, string>;
  evaluateToolGuard(toolName: string, policy: HarnessPolicy): ToolGuardDecision;
}

const MUTATING_FILE_TOOLS = new Set(['edit', 'write', 'apply_patch']);

export function createGatewayBridgeImpl(config: BridgeConfig): GatewayBridge {
  const normalizedUrl = config.gatewayUrl.replace(/\/+$/, '');

  return {
    name: 'gateway-bridge',
    gatewayUrl: normalizedUrl,
    buildRequestHeaders(diagnostics: LocalDiagnostics = { lspErrors: 0, gitDirty: false }): Record<string, string> {
      const headers: Record<string, string> = {
        'X-Workflow-Scene': config.scene,
        'X-Project-Classification': config.classification,
        'X-Local-Diagnostics': `lsp_errors=${diagnostics.lspErrors};git_dirty=${diagnostics.gitDirty}`,
      };
      if (config.runId) {
        headers['X-Workflow-Run-Id'] = config.runId;
      }
      if (config.worktreeId) {
        headers['X-Worktree-Id'] = config.worktreeId;
      }
      return headers;
    },
    evaluateToolGuard(toolName: string, policy: HarnessPolicy): ToolGuardDecision {
      if (policy === 'lock_file_edit' && MUTATING_FILE_TOOLS.has(toolName)) {
        return {
          allowed: false,
          reason: `Gateway Bridge blocked '${toolName}' under X-Harness-Policy: lock_file_edit`,
        };
      }
      return { allowed: true };
    },
  };
}
