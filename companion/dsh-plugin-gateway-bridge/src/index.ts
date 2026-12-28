import { createGatewayBridgeImpl, type BridgeConfig, type GatewayBridge } from './lib/bridge.js';

export type {
  BridgeConfig,
  GatewayBridge,
  HarnessPolicy,
  LocalDiagnostics,
  ProjectClassification,
  ToolCallInput,
  ToolGuardDecision,
  WorkflowScene,
} from './lib/bridge.js';

export const name = 'gateway-bridge';

export function createGatewayBridge(config: BridgeConfig): GatewayBridge {
  return createGatewayBridgeImpl(config);
}
