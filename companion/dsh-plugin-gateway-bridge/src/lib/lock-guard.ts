import { isMutatingShellCommand } from './shell-classifier.js';
import {
  READ_ONLY_SCENES,
  type HarnessPolicy,
  type PreToolDecision,
  type ToolCallInput,
  type ToolExecutionContext,
  type ToolGuardDecision,
  type WorkflowScene,
} from './types.js';

export const MUTATING_FILE_TOOLS: ReadonlySet<string> = new Set(['edit', 'write', 'apply_patch']);

export function evaluateToolLock(
  scene: WorkflowScene,
  toolName: string,
  policy: HarnessPolicy,
  input?: ToolCallInput,
): ToolGuardDecision {
  const normalizedTool = toolName.trim().toLowerCase();
  const enforceReadOnly =
    READ_ONLY_SCENES.has(scene) || policy === 'lock_file_edit' || policy === 'suspend_thrashing';

  if (!enforceReadOnly) {
    return { allowed: true };
  }

  if (MUTATING_FILE_TOOLS.has(normalizedTool)) {
    return {
      allowed: false,
      reason: `Gateway Bridge blocked '${normalizedTool}' in scene '${scene}' under X-Harness-Policy: ${policy}`,
    };
  }

  if (normalizedTool === 'bash' || normalizedTool === 'pwsh') {
    if (scene === 'review') {
      return {
        allowed: false,
        reason: `Gateway Bridge blocked '${normalizedTool}' in 'review' scene (edit: deny, shell: deny)`,
      };
    }
    if (isMutatingShellCommand(normalizedTool, input?.command)) {
      return {
        allowed: false,
        reason: `Gateway Bridge blocked mutating '${normalizedTool}' command in scene '${scene}' under X-Harness-Policy: ${policy}`,
      };
    }
  }

  return { allowed: true };
}

export function extractToolCallInput(rawArgs: unknown): ToolCallInput | undefined {
  let parsed: unknown = rawArgs;
  if (typeof rawArgs === 'string') {
    try {
      parsed = JSON.parse(rawArgs);
    } catch {
      return undefined;
    }
  }
  if (typeof parsed !== 'object' || parsed === null) {
    return undefined;
  }
  const record = parsed as Record<string, unknown>;
  if (typeof record.command === 'string') {
    return { command: record.command };
  }
  if (typeof record.cmd === 'string') {
    return { command: record.cmd };
  }
  return undefined;
}

export function toPreToolDenial(decision: ToolGuardDecision): PreToolDecision {
  return {
    kind: 'deny',
    reason: decision.reason ?? 'Gateway physical read-only lock denied tool execution',
    info: {
      name: 'GatewayPolicyLockError',
      code: 'GATEWAY_LOCK_DENIED',
    },
  };
}

export function evaluatePreExecuteDecision(
  scene: WorkflowScene,
  policy: HarnessPolicy,
  exec: ToolExecutionContext,
): ToolGuardDecision {
  return evaluateToolLock(scene, exec.name, policy, extractToolCallInput(exec.arguments));
}
