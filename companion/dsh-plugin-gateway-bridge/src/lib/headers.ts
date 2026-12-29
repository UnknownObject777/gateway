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
  type TargetShell,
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

export const MAX_CACHED_RUN_ENTRIES = 256;

function sanitizeHeaderValue(value: string): string {
  return value.replace(/[\r\n\0]+/g, ' ').trim();
}

function setBoundedMapEntry<K, V>(map: Map<K, V>, key: K, value: V, maxEntries: number): void {
  if (map.has(key)) {
    map.delete(key);
  } else if (map.size >= maxEntries) {
    const oldest = map.keys().next();
    if (!oldest.done) {
      map.delete(oldest.value);
    }
  }
  map.set(key, value);
}

function getBoundedMapEntry<K, V>(map: Map<K, V>, key: K): V | undefined {
  if (!map.has(key)) {
    return undefined;
  }
  const value = map.get(key) as V;
  map.delete(key);
  map.set(key, value);
  return value;
}

export class BridgeStateStore {
  readonly gatewayUrl: string;
  private scene: WorkflowScene;
  private classification: ProjectClassification;
  private worktreeId?: string;
  private runId?: string;
  private cardLease?: string;
  private originModel?: string;
  private targetShell?: TargetShell;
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
    this.setWorktreeId(config.worktreeId);
    this.setRunId(config.runId);
    this.setCardLease(config.cardLease);
    this.setOriginModel(config.originModel);
    this.setTargetShell(config.targetShell);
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
    const sanitized = runId ? sanitizeHeaderValue(runId) : '';
    const normalized = sanitized.length > 0 ? sanitized : undefined;
    if (sessionId) {
      if (normalized) {
        setBoundedMapEntry(this.runIdBySession, sessionId, normalized, MAX_CACHED_RUN_ENTRIES);
      } else {
        this.runIdBySession.delete(sessionId);
      }
      return;
    }
    this.runId = normalized;
  }

  setWorktreeId(worktreeId: string | undefined): void {
    const sanitized = worktreeId ? sanitizeHeaderValue(worktreeId) : '';
    this.worktreeId = sanitized.length > 0 ? sanitized : undefined;
  }

  setCardLease(cardLease: string | undefined): void {
    const sanitized = cardLease ? sanitizeHeaderValue(cardLease) : '';
    this.cardLease = sanitized.length > 0 ? sanitized : undefined;
  }

  setOriginModel(originModel: string | undefined): void {
    const sanitized = originModel ? sanitizeHeaderValue(originModel) : '';
    this.originModel = sanitized.length > 0 ? sanitized : undefined;
  }

  setTargetShell(targetShell: TargetShell | undefined): void {
    this.targetShell = targetShell === 'bash' || targetShell === 'pwsh' ? targetShell : undefined;
  }

  clear(): void {
    this.runIdBySession.clear();
    this.policyByRunId.clear();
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
    const tierHeader = headers.get('x-active-tier');
    const trustHeader = headers.get('x-route-trust-level');

    if (policyHeader && VALID_HARNESS_POLICIES.has(policyHeader as HarnessPolicy)) {
      this.activePolicy = policyHeader as HarnessPolicy;
    }
    const sanitizedTier = tierHeader ? sanitizeHeaderValue(tierHeader) : '';
    if (sanitizedTier.length > 0) {
      this.activeTier = sanitizedTier;
    }
    const sanitizedTrust = trustHeader ? sanitizeHeaderValue(trustHeader) : '';
    if (sanitizedTrust.length > 0) {
      this.routeTrustLevel = sanitizedTrust;
    }

    const sanitizedRunId = requestRunId ? sanitizeHeaderValue(requestRunId) : '';
    if (sanitizedRunId.length > 0) {
      setBoundedMapEntry(
        this.policyByRunId,
        sanitizedRunId,
        {
          activePolicy: this.activePolicy,
          ...(this.activeTier !== undefined ? { activeTier: this.activeTier } : {}),
          ...(this.routeTrustLevel !== undefined ? { routeTrustLevel: this.routeTrustLevel } : {}),
        },
        MAX_CACHED_RUN_ENTRIES,
      );
    }
  }

  getPolicyState(runId?: string): BridgePolicyState {
    if (runId) {
      const scoped = getBoundedMapEntry(this.policyByRunId, runId);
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

    const rawSessionRunId = request?.sessionId
      ? getBoundedMapEntry(this.runIdBySession, request.sessionId)
      : undefined;
    const sanitizedSessionId = request?.sessionId ? sanitizeHeaderValue(request.sessionId) : '';
    const resolvedRunId =
      rawSessionRunId ??
      this.runId ??
      (sanitizedSessionId.length > 0 ? sanitizedSessionId : undefined);
    if (resolvedRunId) {
      headers['X-Workflow-Run-Id'] = resolvedRunId;
    }

    if (this.worktreeId) {
      headers['X-Worktree-Id'] = this.worktreeId;
    }

    if (this.cardLease) {
      headers['X-Card-Lease'] = this.cardLease;
    }

    if (this.originModel) {
      headers['X-Origin-Model'] = this.originModel;
    }

    if (this.targetShell) {
      headers['X-Target-Shell'] = this.targetShell;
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
