import { installScopedFetchInterceptor } from './fetch-policy.js';
import { BridgeStateStore } from './headers.js';
import { evaluatePreExecuteDecision, evaluateToolLock, MUTATING_FILE_TOOLS, toPreToolDenial } from './lock-guard.js';
import { registerGatewayMcpServer } from './mcp-register.js';
import {
  normalizePluginConfig,
  VALID_CLASSIFICATIONS,
  VALID_WORKFLOW_SCENES,
  type BridgeConfig,
  type BridgePolicyState,
  type BridgeStateSnapshot,
  type GatewayBridge,
  type GatewayBridgePluginContext,
  type HarnessPolicy,
  type LocalDiagnostics,
  type PiAiRequestHeaderContext,
  type PluginConfig,
  type PreToolDecision,
  type ProjectClassification,
  type TargetShell,
  type ToolCallInput,
  type ToolExecutionContext,
  type ToolGuardDecision,
  type ToolResultContext,
  type WorkflowScene,
} from './types.js';

function registerEffectCleanup(
  ctx: GatewayBridgePluginContext,
  setup: () => void | (() => void | Promise<void>),
  fallbackDisposers: Array<() => void | Promise<void>>,
  label: string,
): void {
  if (typeof ctx.effect === 'function') {
    ctx.effect(setup, label);
    return;
  }
  const cleanup = setup();
  if (typeof cleanup === 'function') {
    fallbackDisposers.push(cleanup);
  }
}

function subscribeEvent(
  ctx: GatewayBridgePluginContext,
  event: string,
  listener: (...args: any[]) => any,
  fallbackDisposers: Array<() => void | Promise<void>>,
): void {
  if (typeof ctx.on !== 'function') {
    return;
  }
  const maybeDispose = ctx.on(event, listener);
  if (typeof maybeDispose === 'function') {
    fallbackDisposers.push(maybeDispose);
  }
}

function attachStoreToContext(
  store: BridgeStateStore,
  ctx: GatewayBridgePluginContext,
  registerMcp: boolean,
): () => void {
  const fallbackDisposers: Array<() => void | Promise<void>> = [];

  registerEffectCleanup(
    ctx,
    () => installScopedFetchInterceptor(store),
    fallbackDisposers,
    'gateway-bridge: scoped fetch policy capture',
  );

  registerEffectCleanup(
    ctx,
    () => registerGatewayMcpServer(ctx, store.gatewayUrl, registerMcp),
    fallbackDisposers,
    'gateway-bridge: mcpManager registration',
  );

  registerEffectCleanup(
    ctx,
    () => () => {
      store.clear();
    },
    fallbackDisposers,
    'gateway-bridge: clear cached state',
  );

  subscribeEvent(
    ctx,
    'llm-pi-ai/request-headers',
    (request: PiAiRequestHeaderContext, headers: Headers, next: () => Headers): Headers => {
      store.injectHeadersSync(request, headers);
      return next();
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'tools/pre-execute',
    async (exec: ToolExecutionContext, next: () => Promise<PreToolDecision>): Promise<PreToolDecision> => {
      const policy = store.getPolicyState().activePolicy;
      const decision = evaluatePreExecuteDecision(store.getScene(), policy, exec);
      if (!decision.allowed) {
        return toPreToolDenial(decision);
      }
      return next();
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'tools/result',
    (exec: ToolExecutionContext | undefined, result: ToolResultContext | undefined): void => {
      if (!exec || !result || result.isError) {
        return;
      }
      if (MUTATING_FILE_TOOLS.has(exec.name.trim().toLowerCase())) {
        store.scheduleGitDirty();
      }
    },
    fallbackDisposers,
  );

  const handleDiagnosticsPatch = (patch: Partial<LocalDiagnostics> | undefined): void => {
    if (!patch || typeof patch !== 'object') {
      return;
    }
    queueMicrotask(() => {
      store.updateDiagnostics(patch);
    });
  };

  subscribeEvent(ctx, 'diagnostics/update', handleDiagnosticsPatch, fallbackDisposers);
  subscribeEvent(ctx, 'lsp/diagnostics', handleDiagnosticsPatch, fallbackDisposers);
  subscribeEvent(
    ctx,
    'gateway-bridge/update-diagnostics',
    (patch: Partial<LocalDiagnostics>) => {
      if (patch && typeof patch === 'object') {
        store.updateDiagnostics(patch);
      }
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-scene',
    (scene: unknown) => {
      if (typeof scene === 'string' && VALID_WORKFLOW_SCENES.has(scene as WorkflowScene)) {
        store.setScene(scene as WorkflowScene);
      }
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-classification',
    (classification: unknown) => {
      if (
        typeof classification === 'string' &&
        VALID_CLASSIFICATIONS.has(classification as ProjectClassification)
      ) {
        store.setClassification(classification as ProjectClassification);
      }
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-run-id',
    (runId: unknown, sessionId?: unknown) => {
      store.setRunId(
        typeof runId === 'string' ? runId : undefined,
        typeof sessionId === 'string' ? sessionId : undefined,
      );
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-worktree-id',
    (worktreeId: unknown) => {
      store.setWorktreeId(typeof worktreeId === 'string' ? worktreeId : undefined);
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-card-lease',
    (cardLease: unknown) => {
      store.setCardLease(typeof cardLease === 'string' ? cardLease : undefined);
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-origin-model',
    (originModel: unknown) => {
      store.setOriginModel(typeof originModel === 'string' ? originModel : undefined);
    },
    fallbackDisposers,
  );

  subscribeEvent(
    ctx,
    'gateway-bridge/set-target-shell',
    (targetShell: unknown) => {
      store.setTargetShell(targetShell === 'bash' || targetShell === 'pwsh' ? targetShell : undefined);
    },
    fallbackDisposers,
  );

  return () => {
    for (const fn of [...fallbackDisposers].reverse()) {
      void fn();
    }
  };
}

function buildBridgeFacade(store: BridgeStateStore, registerMcp: boolean): GatewayBridge {
  return {
    name: 'gateway-bridge',
    gatewayUrl: store.gatewayUrl,
    buildRequestHeaders(diagnostics?: LocalDiagnostics, request?: PiAiRequestHeaderContext): Record<string, string> {
      return store.buildRequestHeaders(diagnostics, request);
    },
    evaluateToolGuard(toolName: string, policy: HarnessPolicy, input?: ToolCallInput): ToolGuardDecision {
      return evaluateToolLock(store.getScene(), toolName, policy, input);
    },
    updateDiagnostics(patch: Partial<LocalDiagnostics>): LocalDiagnostics {
      return store.updateDiagnostics(patch);
    },
    setScene(scene: WorkflowScene): void {
      store.setScene(scene);
    },
    setClassification(classification: ProjectClassification): void {
      store.setClassification(classification);
    },
    setRunId(runId: string | undefined, sessionId?: string): void {
      store.setRunId(runId, sessionId);
    },
    setWorktreeId(worktreeId: string | undefined): void {
      store.setWorktreeId(worktreeId);
    },
    setCardLease(cardLease: string | undefined): void {
      store.setCardLease(cardLease);
    },
    setOriginModel(originModel: string | undefined): void {
      store.setOriginModel(originModel);
    },
    setTargetShell(targetShell: TargetShell | undefined): void {
      store.setTargetShell(targetShell);
    },
    getState(): BridgeStateSnapshot {
      return store.getState();
    },
    getPolicyState(runId?: string): BridgePolicyState {
      return store.getPolicyState(runId);
    },
    attach(ctx: GatewayBridgePluginContext): () => void {
      return attachStoreToContext(store, ctx, registerMcp);
    },
  };
}

export function createGatewayBridgeImpl(config: BridgeConfig): GatewayBridge {
  const resolved = normalizePluginConfig(config);
  const store = new BridgeStateStore(resolved);
  return buildBridgeFacade(store, resolved.registerMcp);
}

export function applyGatewayBridgePlugin(ctx: GatewayBridgePluginContext, config?: PluginConfig): void {
  const resolved = normalizePluginConfig(config);
  const store = new BridgeStateStore(resolved);
  const facade = buildBridgeFacade(store, resolved.registerMcp);

  attachStoreToContext(store, ctx, resolved.registerMcp);

  if (typeof ctx.provide === 'function') {
    try {
      ctx.provide('gatewayBridge', facade);
    } catch (error) {
      ctx.logger?.warn?.('gateway-bridge: unable to provide gatewayBridge service on context', error);
    }
  }
}
