import {
  defaultPolicyForScene,
  normalizeGatewayBaseUrl,
  VALID_HARNESS_POLICIES,
  type BridgePolicyState,
  type BridgeStateSnapshot,
  type HarnessPolicy,
  type LocalDiagnostics,
  type PiAiRequestHeaderContext,
  type ProjectClassification,
  type ResolvedPluginConfig,
  type WorkflowScene,
} from './types.js';

export function isGatewayRequestUrl(targetUrl: string, normalizedGatewayUrl: string): boolean {
  const trimmed = targetUrl.trim();
  if (!trimmed || !normalizedGatewayUrl) {
    return false;
  }
  if (trimmed === normalizedGatewayUrl) {
    return true;
  }
  if (!trimmed.startsWith(normalizedGatewayUrl)) {
    return false;
  }
  const boundaryChar = trimmed.charAt(normalizedGatewayUrl.length);
  return boundaryChar === '/' || boundaryChar === '?' || boundaryChar === '#';
}

export function isGatewayHeaderTarget(
  request: PiAiRequestHeaderContext | undefined,
  normalizedGatewayUrl: string,
): boolean {
  if (!request) {
    return true;
  }
  if (request.provider === 'gateway') {
    return true;
  }
  return typeof request.baseURL === 'string' && isGatewayRequestUrl(request.baseURL, normalizedGatewayUrl);
}

function sanitizeHeaderValue(value: string): string {
  return value.replace(/[\r\n]+/g, ' ').trim();
}

export class BridgeStateStore {
  readonly gatewayUrl: string;
  private scene: WorkflowScene;
  private classification: ProjectClassification;
  private worktreeId?: string;
  private runId?: string;
  private readonly runIdBySession = new Map<string, string>();
  private diagnostics: LocalDiagnostics = { lspErrors: 0, gitDirty: false };
  private diagnosticsGeneration = 0;
  private activePolicy: HarnessPolicy;
  private activeTier?: string;
  private routeTrustLevel?: string;
  private readonly policyByRunId = new Map<string, BridgePolicyState>();

  constructor(config: ResolvedPluginConfig) {
    this.gatewayUrl = normalizeGatewayBaseUrl(config.gatewayUrl);
    this.scene = config.scene;
    this.classification = config.classification;
    this.worktreeId = config.worktreeId;
    this.runId = config.runId;
    this.activePolicy = defaultPolicyForScene(config.scene);
  }

  getScene(): WorkflowScene {
    return this.scene;
  }

  setScene(scene: WorkflowScene): void {
    this.scene = scene;
    this.activePolicy = defaultPolicyForScene(scene);
  }

  setClassification(classification: ProjectClassification): void {
    this.classification = classification;
  }

  setRunId(runId: string | undefined, sessionId?: string): void {
    const normalized = runId && runId.trim().length > 0 ? sanitizeHeaderValue(runId) : undefined;
    if (sessionId) {
      if (normalized) {
        this.runIdBySession.set(sessionId, normalized);
      } else {
        this.runIdBySession.delete(sessionId);
      }
      return;
    }
    this.runId = normalized;
  }

  setWorktreeId(worktreeId: string | undefined): void {
    this.worktreeId =
      worktreeId && worktreeId.trim().length > 0 ? sanitizeHeaderValue(worktreeId) : undefined;
  }

  updateDiagnostics(patch: Partial<LocalDiagnostics>): LocalDiagnostics {
    this.diagnosticsGeneration += 1;
    const nextErrors =
      patch.lspErrors !== undefined && Number.isFinite(patch.lspErrors)
        ? Math.max(0, Math.trunc(patch.lspErrors))
        : this.diagnostics.lspErrors;
    const nextDirty = patch.gitDirty !== undefined ? Boolean(patch.gitDirty) : this.diagnostics.gitDirty;
    this.diagnostics = {
      lspErrors: nextErrors,
      gitDirty: nextDirty,
    };
    return { ...this.diagnostics };
  }

  scheduleGitDirty(): void {
    const capturedGeneration = this.diagnosticsGeneration;
    queueMicrotask(() => {
      if (this.diagnosticsGeneration === capturedGeneration && !this.diagnostics.gitDirty) {
        this.diagnostics = {
          ...this.diagnostics,
          gitDirty: true,
        };
      }
    });
  }

  recordResponseHeaders(headers: Headers, requestRunId?: string): void {
    const policyHeader = headers.get('x-harness-policy')?.trim();
    const tierHeader = headers.get('x-active-tier')?.trim();
    const trustHeader = headers.get('x-route-trust-level')?.trim();

    if (policyHeader && VALID_HARNESS_POLICIES.has(policyHeader as HarnessPolicy)) {
      this.activePolicy = policyHeader as HarnessPolicy;
    }
    if (tierHeader && tierHeader.length > 0) {
      this.activeTier = sanitizeHeaderValue(tierHeader);
    }
    if (trustHeader && trustHeader.length > 0) {
      this.routeTrustLevel = sanitizeHeaderValue(trustHeader);
    }

    if (requestRunId && requestRunId.trim().length > 0) {
      this.policyByRunId.set(requestRunId.trim(), {
        activePolicy: this.activePolicy,
        ...(this.activeTier !== undefined ? { activeTier: this.activeTier } : {}),
        ...(this.routeTrustLevel !== undefined ? { routeTrustLevel: this.routeTrustLevel } : {}),
      });
    }
  }

  getPolicyState(runId?: string): BridgePolicyState {
    if (runId) {
      const scoped = this.policyByRunId.get(runId);
      if (scoped) {
        return { ...scoped };
      }
    }
    return {
      activePolicy: this.activePolicy,
      ...(this.activeTier !== undefined ? { activeTier: this.activeTier } : {}),
      ...(this.routeTrustLevel !== undefined ? { routeTrustLevel: this.routeTrustLevel } : {}),
    };
  }

  getState(): BridgeStateSnapshot {
    return {
      gatewayUrl: this.gatewayUrl,
      scene: this.scene,
      classification: this.classification,
      ...(this.worktreeId !== undefined ? { worktreeId: this.worktreeId } : {}),
      ...(this.runId !== undefined ? { runId: this.runId } : {}),
      diagnostics: { ...this.diagnostics },
      policy: this.getPolicyState(),
    };
  }

  buildRequestHeaders(
    diagnosticsOverride?: LocalDiagnostics,
    request?: PiAiRequestHeaderContext,
  ): Record<string, string> {
    const diag = diagnosticsOverride ?? this.diagnostics;
    const lspErrors = Number.isFinite(diag.lspErrors) ? Math.max(0, Math.trunc(diag.lspErrors)) : 0;
    const gitDirty = Boolean(diag.gitDirty);

    const headers: Record<string, string> = {
      'X-Workflow-Scene': this.scene,
      'X-Project-Classification': this.classification,
      'X-Local-Diagnostics': `lsp_errors=${lspErrors};git_dirty=${gitDirty}`,
    };

    const resolvedRunId =
      (request?.sessionId ? this.runIdBySession.get(request.sessionId) : undefined) ??
      this.runId ??
      (request?.sessionId ? sanitizeHeaderValue(request.sessionId) : undefined);
    if (resolvedRunId) {
      headers['X-Workflow-Run-Id'] = resolvedRunId;
    }

    if (this.worktreeId) {
      headers['X-Worktree-Id'] = this.worktreeId;
    }

    return headers;
  }

  injectHeadersSync(request: PiAiRequestHeaderContext, headers: Headers): void {
    if (!isGatewayHeaderTarget(request, this.gatewayUrl)) {
      return;
    }
    const entries = this.buildRequestHeaders(undefined, request);
    for (const [key, value] of Object.entries(entries)) {
      headers.set(key, sanitizeHeaderValue(value));
    }
  }
}
