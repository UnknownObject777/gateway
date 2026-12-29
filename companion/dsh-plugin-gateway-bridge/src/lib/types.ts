export type WorkflowScene = 'ask' | 'tutor' | 'refactor' | 'review' | 'migration';

export type ProjectClassification = 'public_L1' | 'internal_L2' | 'secret_L3';

export type HarnessPolicy = 'lock_file_edit' | 'allow_scoped_write' | 'suspend_thrashing';

export type ActiveTier = 'flagship_minimal' | 'flash_guided';

export type RouteTrustLevel = 'verified_3rd' | 'untrusted_relay' | 'intranet_private';

export type TargetShell = 'bash' | 'pwsh';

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
  cardLease?: string;
  originModel?: string;
  targetShell?: TargetShell;
  registerMcp?: boolean;
}

export interface PluginConfig {
  gatewayUrl?: string;
  scene?: WorkflowScene;
  classification?: ProjectClassification;
  worktreeId?: string;
  runId?: string;
  cardLease?: string;
  originModel?: string;
  targetShell?: TargetShell;
  registerMcp?: boolean;
}

export interface ResolvedPluginConfig {
  gatewayUrl: string;
  scene: WorkflowScene;
  classification: ProjectClassification;
  worktreeId?: string;
  runId?: string;
  cardLease?: string;
  originModel?: string;
  targetShell?: TargetShell;
  registerMcp: boolean;
}

export interface ToolCallInput {
  command?: string;
}

export interface ToolGuardDecision {
  allowed: boolean;
  reason?: string;
}

export interface BridgePolicyState {
  activePolicy: HarnessPolicy;
  activeTier?: string;
  routeTrustLevel?: string;
}

export interface BridgeStateSnapshot {
  gatewayUrl: string;
  scene: WorkflowScene;
  classification: ProjectClassification;
  worktreeId?: string;
  runId?: string;
  diagnostics: LocalDiagnostics;
  policy: BridgePolicyState;
}

export interface PiAiRequestHeaderContext {
  readonly provider?: string;
  readonly model?: string;
  readonly baseURL: string;
  readonly sessionId?: string;
  readonly purpose?: string;
}

export interface ToolExecutionContext {
  readonly callId?: string;
  readonly rootCallId?: string;
  readonly name: string;
  readonly arguments?: unknown;
}

export interface ToolResultContext {
  readonly isError: boolean;
}

export interface ToolErrorInfo {
  readonly name: string;
  readonly code: string;
  readonly reason?: string;
}

export type PreToolDecision =
  | { readonly kind: 'allow' }
  | { readonly kind: 'deny'; readonly reason: string; readonly info?: ToolErrorInfo }
  | { readonly kind: 'cancel' };

export interface McpServerRegistration {
  readonly transport: 'streamable-http';
  readonly url: string;
}

export interface McpServerView {
  readonly name: string;
}

export interface McpManagerService {
  list?(): readonly McpServerView[];
  register(serverName: string, entry: McpServerRegistration): () => void | Promise<void>;
}

export interface PluginLoggerLike {
  warn?(...args: unknown[]): void;
  error?(...args: unknown[]): void;
}

export interface GatewayBridgePluginContext {
  on?(event: string, listener: (...args: any[]) => any): (() => void) | void;
  effect?(
    setup: () => void | (() => void | Promise<void>),
    label?: string,
  ): (() => void | Promise<void>) | void;
  inject?(
    deps: readonly string[],
    callback: (ctx: GatewayBridgePluginContext) => void | (() => void | Promise<void>),
  ): void;
  get?(serviceName: string): unknown;
  provide?(serviceName: string, value: unknown): unknown;
  mcpManager?: McpManagerService;
  logger?: PluginLoggerLike;
}

export interface GatewayBridge {
  readonly name: string;
  readonly gatewayUrl: string;
  buildRequestHeaders(diagnostics?: LocalDiagnostics, request?: PiAiRequestHeaderContext): Record<string, string>;
  evaluateToolGuard(toolName: string, policy: HarnessPolicy, input?: ToolCallInput): ToolGuardDecision;
  updateDiagnostics(patch: Partial<LocalDiagnostics>): LocalDiagnostics;
  setScene(scene: WorkflowScene): void;
  setClassification(classification: ProjectClassification): void;
  setRunId(runId: string | undefined, sessionId?: string): void;
  setWorktreeId(worktreeId: string | undefined): void;
  setCardLease(cardLease: string | undefined): void;
  setOriginModel(originModel: string | undefined): void;
  setTargetShell(targetShell: TargetShell | undefined): void;
  getState(): BridgeStateSnapshot;
  getPolicyState(runId?: string): BridgePolicyState;
  attach(ctx: GatewayBridgePluginContext): () => void;
}

export interface StandardSchemaIssue {
  readonly message: string;
  readonly path?: readonly (PropertyKey | { readonly key: PropertyKey })[];
}

export type StandardSchemaResult<Output> =
  | { readonly value: Output; readonly issues?: undefined }
  | { readonly issues: readonly StandardSchemaIssue[] };

export interface StandardSchemaV1<Input = unknown, Output = Input> {
  readonly '~standard': {
    readonly version: 1;
    readonly vendor: string;
    readonly validate: (value: unknown) => StandardSchemaResult<Output>;
    readonly types?: {
      readonly input: Input;
      readonly output: Output;
    };
  };
}

export const VALID_WORKFLOW_SCENES: ReadonlySet<WorkflowScene> = new Set<WorkflowScene>([
  'ask',
  'tutor',
  'refactor',
  'review',
  'migration',
]);

export const VALID_CLASSIFICATIONS: ReadonlySet<ProjectClassification> = new Set<ProjectClassification>([
  'public_L1',
  'internal_L2',
  'secret_L3',
]);

export const VALID_HARNESS_POLICIES: ReadonlySet<HarnessPolicy> = new Set<HarnessPolicy>([
  'lock_file_edit',
  'allow_scoped_write',
  'suspend_thrashing',
]);

export const READ_ONLY_SCENES: ReadonlySet<WorkflowScene> = new Set<WorkflowScene>([
  'ask',
  'tutor',
  'review',
]);

export const DEFAULT_GATEWAY_URL = 'http://127.0.0.1:8787';
export const DEFAULT_WORKFLOW_SCENE: WorkflowScene = 'refactor';
export const DEFAULT_CLASSIFICATION: ProjectClassification = 'internal_L2';

export function normalizeGatewayBaseUrl(rawUrl: string): string {
  return rawUrl.trim().replace(/\/+$/, '');
}

export function defaultPolicyForScene(scene: WorkflowScene): HarnessPolicy {
  return READ_ONLY_SCENES.has(scene) ? 'lock_file_edit' : 'allow_scoped_write';
}

export function validatePluginConfig(rawInput: unknown): StandardSchemaResult<ResolvedPluginConfig> {
  if (rawInput !== undefined && (typeof rawInput !== 'object' || rawInput === null || Array.isArray(rawInput))) {
    return {
      issues: [{ message: 'gateway-bridge config must be an object' }],
    };
  }

  const input = (rawInput ?? {}) as Record<string, unknown>;
  const issues: StandardSchemaIssue[] = [];

  const rawGatewayUrl = input.gatewayUrl === undefined ? DEFAULT_GATEWAY_URL : input.gatewayUrl;
  let gatewayUrl = DEFAULT_GATEWAY_URL;
  if (typeof rawGatewayUrl !== 'string' || rawGatewayUrl.trim().length === 0) {
    issues.push({ message: 'gatewayUrl must be a non-empty URL string', path: ['gatewayUrl'] });
  } else {
    gatewayUrl = normalizeGatewayBaseUrl(rawGatewayUrl);
    try {
      const parsed = new URL(gatewayUrl);
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
        issues.push({ message: 'gatewayUrl must use http: or https: protocol', path: ['gatewayUrl'] });
      }
    } catch {
      issues.push({ message: `gatewayUrl is not a valid URL: ${rawGatewayUrl}`, path: ['gatewayUrl'] });
    }
  }

  const rawScene = input.scene === undefined ? DEFAULT_WORKFLOW_SCENE : input.scene;
  if (typeof rawScene !== 'string' || !VALID_WORKFLOW_SCENES.has(rawScene as WorkflowScene)) {
    issues.push({
      message: 'scene must be one of: ask, tutor, refactor, review, migration',
      path: ['scene'],
    });
  }

  const rawClassification = input.classification === undefined ? DEFAULT_CLASSIFICATION : input.classification;
  if (
    typeof rawClassification !== 'string' ||
    !VALID_CLASSIFICATIONS.has(rawClassification as ProjectClassification)
  ) {
    issues.push({
      message: 'classification must be one of: public_L1, internal_L2, secret_L3',
      path: ['classification'],
    });
  }

  if (input.worktreeId !== undefined && typeof input.worktreeId !== 'string') {
    issues.push({ message: 'worktreeId must be a string when provided', path: ['worktreeId'] });
  }

  if (input.runId !== undefined && typeof input.runId !== 'string') {
    issues.push({ message: 'runId must be a string when provided', path: ['runId'] });
  }

  if (input.cardLease !== undefined && typeof input.cardLease !== 'string') {
    issues.push({ message: 'cardLease must be a string when provided', path: ['cardLease'] });
  }

  if (input.originModel !== undefined && typeof input.originModel !== 'string') {
    issues.push({ message: 'originModel must be a string when provided', path: ['originModel'] });
  }

  if (input.targetShell !== undefined && input.targetShell !== 'bash' && input.targetShell !== 'pwsh') {
    issues.push({ message: 'targetShell must be bash or pwsh when provided', path: ['targetShell'] });
  }

  if (input.registerMcp !== undefined && typeof input.registerMcp !== 'boolean') {
    issues.push({ message: 'registerMcp must be a boolean when provided', path: ['registerMcp'] });
  }

  if (issues.length > 0) {
    return { issues };
  }

  return {
    value: {
      gatewayUrl,
      scene: rawScene as WorkflowScene,
      classification: rawClassification as ProjectClassification,
      ...(typeof input.worktreeId === 'string' && input.worktreeId.length > 0
        ? { worktreeId: input.worktreeId }
        : {}),
      ...(typeof input.runId === 'string' && input.runId.length > 0 ? { runId: input.runId } : {}),
      ...(typeof input.cardLease === 'string' && input.cardLease.length > 0
        ? { cardLease: input.cardLease }
        : {}),
      ...(typeof input.originModel === 'string' && input.originModel.length > 0
        ? { originModel: input.originModel }
        : {}),
      ...(input.targetShell === 'bash' || input.targetShell === 'pwsh'
        ? { targetShell: input.targetShell }
        : {}),
      registerMcp: input.registerMcp === undefined ? true : (input.registerMcp as boolean),
    },
  };
}

export const ConfigSchema: StandardSchemaV1<PluginConfig | undefined, ResolvedPluginConfig> = {
  '~standard': {
    version: 1,
    vendor: 'gateway-bridge',
    validate: validatePluginConfig,
  },
};

export function normalizePluginConfig(config?: PluginConfig): ResolvedPluginConfig {
  const result = validatePluginConfig(config);
  if ('issues' in result && result.issues) {
    throw new Error(`Invalid gateway-bridge config: ${result.issues.map((item) => item.message).join('; ')}`);
  }
  return result.value;
}
