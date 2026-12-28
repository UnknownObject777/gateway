import type { GatewayBridgePluginContext, McpManagerService } from './types.js';

function tryRegisterGatewayMcp(
  manager: McpManagerService | undefined,
  gatewayUrl: string,
  logger?: GatewayBridgePluginContext['logger'],
): (() => void | Promise<void>) | undefined {
  if (!manager || typeof manager.register !== 'function') {
    return undefined;
  }

  if (typeof manager.list === 'function') {
    try {
      const existing = manager.list();
      if (existing.some((server) => server.name === 'gateway')) {
        return undefined;
      }
    } catch {
      // Ignore list failure and fall through to guarded register.
    }
  }

  try {
    return manager.register('gateway', {
      transport: 'streamable-http',
      url: `${gatewayUrl}/mcp`,
    });
  } catch (error) {
    logger?.warn?.('gateway-bridge: skipped mcpManager.register("gateway") because entry already exists', error);
    return undefined;
  }
}

export function registerGatewayMcpServer(
  ctx: GatewayBridgePluginContext,
  gatewayUrl: string,
  registerMcp: boolean,
): () => void | Promise<void> {
  if (!registerMcp) {
    return () => {};
  }

  let unregister: (() => void | Promise<void>) | undefined;
  let disposed = false;

  const registerOnContext = (targetCtx: GatewayBridgePluginContext): void => {
    if (disposed || unregister !== undefined) {
      return;
    }
    const manager =
      (targetCtx.mcpManager as McpManagerService | undefined) ??
      (targetCtx.get?.('mcpManager') as McpManagerService | undefined);
    unregister = tryRegisterGatewayMcp(manager, gatewayUrl, ctx.logger);
    if (disposed && typeof unregister === 'function') {
      const fn = unregister;
      unregister = undefined;
      void fn();
    }
  };

  if (typeof ctx.inject === 'function') {
    ctx.inject(['mcpManager'], (childCtx) => {
      registerOnContext(childCtx);
      return () => {
        if (typeof unregister === 'function') {
          const fn = unregister;
          unregister = undefined;
          return fn();
        }
        return undefined;
      };
    });
  } else {
    registerOnContext(ctx);
  }

  return () => {
    disposed = true;
    if (typeof unregister === 'function') {
      const fn = unregister;
      unregister = undefined;
      return fn();
    }
    return undefined;
  };
}
