import { applyGatewayBridgePlugin, createGatewayBridgeImpl } from './lib/bridge.js';
import {
  ConfigSchema,
  type BridgeConfig,
  type GatewayBridge,
  type GatewayBridgePluginContext,
  type PluginConfig,
} from './lib/types.js';

export type {
  ActiveTier,
  BridgeConfig,
  BridgePolicyState,
  BridgeStateSnapshot,
  GatewayBridge,
  GatewayBridgePluginContext,
  HarnessPolicy,
  LocalDiagnostics,
  McpManagerService,
  McpServerRegistration,
  McpServerView,
  PiAiRequestHeaderContext,
  PluginConfig,
  PluginLoggerLike,
  PreToolDecision,
  ProjectClassification,
  ResolvedPluginConfig,
  RouteTrustLevel,
  StandardSchemaIssue,
  StandardSchemaResult,
  StandardSchemaV1,
  TargetShell,
  ToolCallInput,
  ToolErrorInfo,
  ToolExecutionContext,
  ToolGuardDecision,
  ToolResultContext,
  WorkflowScene,
} from './lib/types.js';

export const name = 'gateway-bridge';

export const inject: readonly string[] = [];

export const Config = ConfigSchema;

export function apply(ctx: GatewayBridgePluginContext, config?: PluginConfig): void {
  applyGatewayBridgePlugin(ctx, config);
}

export function createGatewayBridge(config: BridgeConfig): GatewayBridge {
  return createGatewayBridgeImpl(config);
}
