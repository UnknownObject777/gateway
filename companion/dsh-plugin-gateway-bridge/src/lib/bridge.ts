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

export interface ToolCallInput {
  command?: string;
}

export interface ToolGuardDecision {
  allowed: boolean;
  reason?: string;
}

export interface GatewayBridge {
  readonly name: string;
  readonly gatewayUrl: string;
  buildRequestHeaders(diagnostics?: LocalDiagnostics): Record<string, string>;
  evaluateToolGuard(toolName: string, policy: HarnessPolicy, input?: ToolCallInput): ToolGuardDecision;
}

const READ_ONLY_SCENES = new Set<WorkflowScene>(['ask', 'tutor', 'review']);

const MUTATING_FILE_TOOLS = new Set(['edit', 'write', 'apply_patch']);

const POSIX_MUTATING_PATTERN =
  /(?:^|[;&|]\s*|\$\(|\s)(?:rm|mv|cp|mkdir|rmdir|touch|chmod|chown|ln|tee|dd|truncate|install)\b|sed\s+-i|perl\s+-i|git\s+(?:commit|push|checkout|reset|rebase|merge|cherry-pick|clean|apply|add)|npm\s+(?:install|ci|uninstall)|(?:^|[^>])>{1,2}(?!&\d)/;

const PWSH_MUTATING_PATTERN =
  /(?:^|[;&|]\s*|\$\(|\s)(?:set-content|out-file|add-content|remove-item|move-item|copy-item|new-item|clear-content|tee-object|rename-item|set-item|mkdir|rmdir|rm|del|ri|mi|ci|ni|sc|ac|mv|cp)\b|(?:^|[^>])>{1,2}(?!&\d)/i;

function isMutatingShellCommand(toolName: 'bash' | 'pwsh', command?: string): boolean {
  const trimmed = command?.trim() ?? '';
  if (!trimmed) {
    return true;
  }
  return toolName === 'bash' ? POSIX_MUTATING_PATTERN.test(trimmed) : PWSH_MUTATING_PATTERN.test(trimmed);
}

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
    evaluateToolGuard(toolName: string, policy: HarnessPolicy, input?: ToolCallInput): ToolGuardDecision {
      const normalizedTool = toolName.trim().toLowerCase();
      const enforceReadOnly =
        READ_ONLY_SCENES.has(config.scene) || policy === 'lock_file_edit' || policy === 'suspend_thrashing';
      if (enforceReadOnly) {
        if (MUTATING_FILE_TOOLS.has(normalizedTool)) {
          return {
            allowed: false,
            reason: `Gateway Bridge blocked '${normalizedTool}' in scene '${config.scene}' under X-Harness-Policy: ${policy}`,
          };
        }
        if (
          (normalizedTool === 'bash' || normalizedTool === 'pwsh') &&
          isMutatingShellCommand(normalizedTool, input?.command)
        ) {
          return {
            allowed: false,
            reason: `Gateway Bridge blocked mutating '${normalizedTool}' command in scene '${config.scene}' under X-Harness-Policy: ${policy}`,
          };
        }
      }
      return { allowed: true };
    },
  };
}
