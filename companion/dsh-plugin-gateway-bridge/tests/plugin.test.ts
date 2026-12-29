import assert from 'node:assert/strict';
import http from 'node:http';
import test from 'node:test';

import {
  apply,
  Config,
  createGatewayBridge,
  inject,
  name,
  type GatewayBridgePluginContext,
  type McpManagerService,
  type McpServerRegistration,
  type PiAiRequestHeaderContext,
  type PreToolDecision,
  type ToolExecutionContext,
} from '../src/index.js';

interface MockDisposable {
  (): void | Promise<void>;
}

interface MockCordisHarness {
  ctx: GatewayBridgePluginContext;
  emitSync(event: string, ...args: unknown[]): void;
  waterfallSync<T>(event: string, ...args: [...unknown[], () => T]): T;
  waterfallAsync<T>(event: string, ...args: [...unknown[], () => Promise<T>]): Promise<T>;
  provideService(serviceName: string, impl: unknown): void;
  getProvidedService(serviceName: string): unknown;
  dispose(): Promise<void>;
}

function createMockCordisContext(options?: { withInject?: boolean }): MockCordisHarness {
  const listeners = new Map<string, Array<(...args: unknown[]) => unknown>>();
  const disposables: MockDisposable[] = [];
  const services = new Map<string, unknown>();
  const injectCallbacks: Array<{ deps: readonly string[]; cb: (ctx: GatewayBridgePluginContext) => void }> = [];

  const registerListener = (event: string, listener: (...args: unknown[]) => unknown): (() => void) => {
    const list = listeners.get(event) ?? [];
    list.push(listener);
    listeners.set(event, list);
    const remove = () => {
      const current = listeners.get(event);
      if (!current) return;
      const idx = current.indexOf(listener);
      if (idx >= 0) current.splice(idx, 1);
    };
    disposables.push(remove);
    return remove;
  };

  const ctx: GatewayBridgePluginContext = {
    on(event: string, listener: (...args: unknown[]) => unknown) {
      return registerListener(event, listener);
    },
    effect(setup: () => void | (() => void | Promise<void>)) {
      const cleanup = setup();
      if (typeof cleanup === 'function') {
        disposables.push(cleanup);
      }
      return () => {
        if (typeof cleanup === 'function') {
          return cleanup();
        }
        return undefined;
      };
    },
    get(serviceName: string) {
      return services.get(serviceName);
    },
    provide(serviceName: string, value: unknown) {
      services.set(serviceName, value);
      disposables.push(() => {
        if (services.get(serviceName) === value) {
          services.delete(serviceName);
        }
      });
    },
    logger: {
      warn() {},
      error() {},
    },
    ...(options?.withInject === false
      ? {}
      : {
          inject(deps: readonly string[], callback: (child: GatewayBridgePluginContext) => void) {
            const allPresent = deps.every((dep) => services.has(dep));
            if (allPresent) {
              callback(ctx);
            } else {
              injectCallbacks.push({ deps, cb: callback });
            }
          },
        }),
  };

  return {
    ctx,
    emitSync(event: string, ...args: unknown[]) {
      for (const fn of listeners.get(event) ?? []) {
        fn(...args);
      }
    },
    waterfallSync<T>(event: string, ...args: [...unknown[], () => T]): T {
      const inner = args[args.length - 1] as () => T;
      const payload = args.slice(0, -1);
      const chain = [...(listeners.get(event) ?? [])];
      let idx = 0;
      const dispatch = (): T => {
        const hook = chain[idx++];
        if (!hook) return inner();
        return hook(...payload, dispatch) as T;
      };
      return dispatch();
    },
    async waterfallAsync<T>(event: string, ...args: [...unknown[], () => Promise<T>]): Promise<T> {
      const inner = args[args.length - 1] as () => Promise<T>;
      const payload = args.slice(0, -1);
      const chain = [...(listeners.get(event) ?? [])];
      let idx = 0;
      const dispatch = async (): Promise<T> => {
        const hook = chain[idx++];
        if (!hook) return inner();
        return (await hook(...payload, dispatch)) as T;
      };
      return dispatch();
    },
    provideService(serviceName: string, impl: unknown) {
      services.set(serviceName, impl);
      for (const entry of injectCallbacks) {
        if (entry.deps.every((dep) => services.has(dep))) {
          entry.cb(ctx);
        }
      }
    },
    getProvidedService(serviceName: string) {
      return services.get(serviceName);
    },
    async dispose() {
      for (const fn of [...disposables].reverse()) {
        await fn();
      }
    },
  };
}

function makeToolExec(toolName: string, args: unknown): ToolExecutionContext {
  return {
    callId: `call_${toolName}`,
    name: toolName,
    arguments: args,
  };
}

test('Config schema validates defaults, normalizes gatewayUrl, and rejects invalid enums', () => {
  assert.equal(name, 'gateway-bridge');
  assert.deepEqual(inject, []);

  const valid = Config['~standard'].validate({});
  assert.equal('value' in valid, true);
  if ('value' in valid) {
    assert.deepEqual(valid.value, {
      gatewayUrl: 'http://127.0.0.1:8787',
      scene: 'refactor',
      classification: 'internal_L2',
      registerMcp: true,
    });
  }

  const trimmed = Config['~standard'].validate({
    gatewayUrl: 'http://127.0.0.1:8787///',
    scene: 'review',
    classification: 'secret_L3',
    worktreeId: 'wt_8',
    runId: 'wf_8',
    registerMcp: false,
  });
  assert.equal('value' in trimmed, true);
  if ('value' in trimmed) {
    assert.equal(trimmed.value.gatewayUrl, 'http://127.0.0.1:8787');
    assert.equal(trimmed.value.scene, 'review');
    assert.equal(trimmed.value.classification, 'secret_L3');
    assert.equal(trimmed.value.registerMcp, false);
  }

  const badScene = Config['~standard'].validate({ scene: 'yolo' });
  assert.equal(Boolean(badScene.issues && badScene.issues.length > 0), true);

  const badClass = Config['~standard'].validate({ classification: 'top_secret' });
  assert.equal(Boolean(badClass.issues && badClass.issues.length > 0), true);
});

test('apply() registers synchronous llm-pi-ai/request-headers waterfall and async diagnostics updates', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787/',
    scene: 'ask',
    classification: 'internal_L2',
    runId: 'wf_initial',
    worktreeId: 'wt_ticket_8',
  });

  const gatewayRequest: PiAiRequestHeaderContext = {
    provider: 'gateway',
    model: 'flagship-default',
    baseURL: 'http://127.0.0.1:8787/v1',
    sessionId: 'sess_1',
  };
  const gatewayHeaders = new Headers();
  const result = harness.waterfallSync('llm-pi-ai/request-headers', gatewayRequest, gatewayHeaders, () => gatewayHeaders);

  assert.equal(result instanceof Headers, true);
  assert.equal(result.get('x-workflow-scene'), 'ask');
  assert.equal(result.get('x-project-classification'), 'internal_L2');
  assert.equal(result.get('x-workflow-run-id'), 'wf_initial');
  assert.equal(result.get('x-worktree-id'), 'wt_ticket_8');
  assert.equal(result.get('x-local-diagnostics'), 'lsp_errors=0;git_dirty=false');

  // Unrelated provider/baseURL must not receive gateway extension headers
  const otherRequest: PiAiRequestHeaderContext = {
    provider: 'openai',
    model: 'gpt-4o',
    baseURL: 'https://api.openai.com/v1',
  };
  const otherHeaders = new Headers();
  harness.waterfallSync('llm-pi-ai/request-headers', otherRequest, otherHeaders, () => otherHeaders);
  assert.equal(otherHeaders.has('x-workflow-scene'), false);
  assert.equal(otherHeaders.has('x-project-classification'), false);

  // Port-prefix trap must not match (127.0.0.1:87870 != 127.0.0.1:8787)
  const trapRequest: PiAiRequestHeaderContext = {
    provider: 'other',
    model: 'm1',
    baseURL: 'http://127.0.0.1:87870/v1',
  };
  const trapHeaders = new Headers();
  harness.waterfallSync('llm-pi-ai/request-headers', trapRequest, trapHeaders, () => trapHeaders);
  assert.equal(trapHeaders.has('x-workflow-scene'), false);

  // Update state via exposed gatewayBridge service + async tools/result event
  const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;
  assert.ok(controller);
  controller.setScene('refactor');
  controller.setClassification('secret_L3');
  controller.setRunId('wf_session_override', 'sess_1');
  controller.updateDiagnostics({ lspErrors: 3, gitDirty: false });

  const updatedHeaders = new Headers();
  harness.waterfallSync('llm-pi-ai/request-headers', gatewayRequest, updatedHeaders, () => updatedHeaders);
  assert.equal(updatedHeaders.get('x-workflow-scene'), 'refactor');
  assert.equal(updatedHeaders.get('x-project-classification'), 'secret_L3');
  assert.equal(updatedHeaders.get('x-workflow-run-id'), 'wf_session_override');
  assert.equal(updatedHeaders.get('x-local-diagnostics'), 'lsp_errors=3;git_dirty=false');

  // Successful edit tool result asynchronously marks gitDirty=true without blocking header hook
  harness.emitSync('tools/result', makeToolExec('edit', { path: 'a.ts' }), { isError: false });
  await new Promise((resolve) => setTimeout(resolve, 10));

  const dirtyHeaders = new Headers();
  harness.waterfallSync('llm-pi-ai/request-headers', gatewayRequest, dirtyHeaders, () => dirtyHeaders);
  assert.equal(dirtyHeaders.get('x-local-diagnostics'), 'lsp_errors=3;git_dirty=true');

  await harness.dispose();
});

test('scoped globalThis.fetch captures X-Harness-Policy without consuming SSE stream and restores fetch on dispose', async () => {
  const originalFetch = globalThis.fetch;

  const gatewayServer = http.createServer((_req, res) => {
    res.writeHead(200, {
      'Content-Type': 'text/event-stream',
      'X-Harness-Policy': 'lock_file_edit',
      'X-Active-Tier': 'flash_guided',
      'X-Route-Trust-Level': 'verified_3rd',
    });
    res.write('data: {"choices":[{"delta":{"content":"hello"}}]}\n\n');
    res.end('data: [DONE]\n\n');
  });

  const externalServer = http.createServer((_req, res) => {
    res.writeHead(200, {
      'Content-Type': 'application/json',
      'X-Harness-Policy': 'suspend_thrashing',
      'X-Active-Tier': 'spoofed',
    });
    res.end(JSON.stringify({ ok: true }));
  });

  await Promise.all([
    new Promise<void>((resolve) => gatewayServer.listen(0, '127.0.0.1', resolve)),
    new Promise<void>((resolve) => externalServer.listen(0, '127.0.0.1', resolve)),
  ]);

  const gatewayPort = (gatewayServer.address() as { port: number }).port;
  const externalPort = (externalServer.address() as { port: number }).port;
  const gatewayUrl = `http://127.0.0.1:${gatewayPort}`;
  const externalUrl = `http://127.0.0.1:${externalPort}`;

  const harness = createMockCordisContext();
  try {
    apply(harness.ctx, {
      gatewayUrl,
      scene: 'refactor',
      classification: 'internal_L2',
    });

    assert.notEqual(globalThis.fetch, originalFetch);

    // Non-gateway fetch must NOT update bridge policy state
    const extRes = await globalThis.fetch(`${externalUrl}/v1/chat/completions`, { method: 'POST' });
    assert.equal(extRes.status, 200);
    await extRes.text();

    const beforeGatewayDecision = await harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec('edit', { path: 'x.ts' }),
      async () => ({ kind: 'allow' }),
    );
    assert.equal(beforeGatewayDecision.kind, 'allow');

    // Gateway SSE fetch must capture headers WITHOUT reading response.body
    const gwRes = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
      method: 'POST',
      headers: { 'X-Workflow-Run-Id': 'wf_live_1' },
    });
    assert.equal(gwRes.status, 200);
    assert.equal(gwRes.bodyUsed, false);

    const sseBody = await gwRes.text();
    assert.match(sseBody, /data: \[DONE\]/);

    const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;
    const policyState = controller.getPolicyState();
    assert.equal(policyState.activePolicy, 'lock_file_edit');
    assert.equal(policyState.activeTier, 'flash_guided');
    assert.equal(policyState.routeTrustLevel, 'verified_3rd');

    // Captured X-Harness-Policy: lock_file_edit now blocks edit in tools/pre-execute even in refactor scene
    const afterGatewayDecision = await harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec('edit', { path: 'x.ts' }),
      async () => ({ kind: 'allow' }),
    );
    assert.equal(afterGatewayDecision.kind, 'deny');
    if (afterGatewayDecision.kind === 'deny') {
      assert.equal(afterGatewayDecision.info?.code, 'GATEWAY_LOCK_DENIED');
      assert.equal(afterGatewayDecision.info?.name, 'GatewayPolicyLockError');
    }
  } finally {
    await harness.dispose();
    assert.equal(globalThis.fetch, originalFetch);
    await Promise.all([
      new Promise<void>((resolve) => gatewayServer.close(() => resolve())),
      new Promise<void>((resolve) => externalServer.close(() => resolve())),
    ]);
  }
});

test('tools/pre-execute enforces cross-platform bash/pwsh physical locks and full review shell denial', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, args: unknown) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, args),
      async () => ({ kind: 'allow' }),
    );

  // Direct file tools denied in ask
  for (const tool of ['edit', 'write', 'apply_patch', '  Edit ']) {
    const decision = await runPreExecute(tool, {});
    assert.equal(decision.kind, 'deny', `expected ${tool} to be denied`);
  }

  // Mutating POSIX bash denied
  const blockedBash = [
    '',
    '   ',
    'echo hi > out.txt',
    'echo hi >> out.txt',
    'git status 2> err.txt',
    'git status &> all.txt',
    'rm -rf ./tmp',
    'git status && mv a b',
    'git commit -m "wip"',
    'sed -i "s/a/b/" file.txt',
    'perl -i -pe "s/a/b/" file.txt',
    'echo $(touch pwned)',
    'bash -c "rm -rf ."',
    'cat a | tee out.txt',
    'npm install left-pad',
  ];
  for (const cmd of blockedBash) {
    const decision = await runPreExecute('bash', { command: cmd });
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  // Read-only POSIX bash + fd duplication allowed
  const allowedBash = [
    'git status',
    'git diff --stat',
    'rg "a > b" src/',
    'git status 2>&1',
    'git status >&2',
    'git status 1>&2',
    'ls -la',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', { command: cmd });
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  // Mutating Windows pwsh cmdlets, aliases, .NET file APIs, and redirections denied (case-insensitive)
  const blockedPwsh = [
    '',
    'Set-Content -Path a.txt -Value x',
    'set-content a.txt x',
    'sc a.txt x',
    'Out-File -FilePath a.txt',
    'Add-Content a.txt x',
    'ac a.txt x',
    'Remove-Item a.txt',
    'ri a.txt',
    'Move-Item a.txt b.txt',
    'mi a.txt b.txt',
    'Copy-Item a.txt b.txt',
    'ci a.txt b.txt',
    'New-Item -ItemType File a.txt',
    'ni a.txt',
    'Tee-Object -FilePath a.txt',
    'Clear-Content a.txt',
    'Rename-Item a.txt b.txt',
    'mkdir tmp_dir',
    'rm a.txt',
    'mv a.txt b.txt',
    'cp a.txt b.txt',
    '[System.IO.File]::WriteAllText("a.txt", "x")',
    '[IO.File]::WriteAllBytes("a.txt", $bytes)',
    'Get-Content Cargo.toml > copy.toml',
    'Get-Content Cargo.toml *> all.txt',
    'Get-Content Cargo.toml; Remove-Item Cargo.toml',
    'cmd /c del a.txt',
    'powershell -Command "Set-Content a.txt x"',
  ];
  for (const cmd of blockedPwsh) {
    const decision = await runPreExecute('pwsh', { command: cmd });
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  // Read-only Windows pwsh + fd duplication allowed
  const allowedPwsh = [
    'Get-Content Cargo.toml',
    'Select-String -Path src/index.ts -Pattern apply',
    'ls',
    'dir',
    'git status',
    'git diff',
    'Get-Content Cargo.toml 2>&1',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', { command: cmd });
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  // Review scene: edit: deny AND shell: deny (blocks ALL bash & pwsh, even read-only)
  const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;
  controller.setScene('review');

  assert.equal((await runPreExecute('bash', { command: 'git status' })).kind, 'deny');
  assert.equal((await runPreExecute('pwsh', { command: 'Get-Content Cargo.toml' })).kind, 'deny');
  assert.equal((await runPreExecute('edit', {})).kind, 'deny');

  await harness.dispose();
});

test('mcpManager registration is non-clobbering, respects registerMcp flag, and cleans up on dispose', async () => {
  const registered: Array<{ serverName: string; entry: McpServerRegistration }> = [];
  let unregisteredCount = 0;

  const mockMcpManager: McpManagerService = {
    list() {
      return [{ name: 'existing-user-mcp' }];
    },
    register(serverName: string, entry: McpServerRegistration) {
      registered.push({ serverName, entry });
      return () => {
        unregisteredCount += 1;
      };
    },
  };

  // Deferred injection via Cordis ctx.inject(['mcpManager'], ...)
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787/',
    scene: 'refactor',
    classification: 'internal_L2',
  });
  assert.equal(registered.length, 0);

  harness.provideService('mcpManager', mockMcpManager);
  assert.equal(registered.length, 1);
  assert.deepEqual(registered[0], {
    serverName: 'gateway',
    entry: {
      transport: 'streamable-http',
      url: 'http://127.0.0.1:8787/mcp',
    },
  });

  await harness.dispose();
  assert.equal(unregisteredCount, 1);

  // Already configured 'gateway' skips cleanly without clobbering or throwing
  const clobberHarness = createMockCordisContext({ withInject: false });
  let duplicateCalls = 0;
  clobberHarness.provideService('mcpManager', {
    list() {
      return [{ name: 'gateway' }];
    },
    register() {
      duplicateCalls += 1;
      return () => {};
    },
  } satisfies McpManagerService);

  apply(clobberHarness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'refactor',
    classification: 'internal_L2',
  });
  assert.equal(duplicateCalls, 0);
  await clobberHarness.dispose();

  // registerMcp: false skips registration even when mcpManager is present
  const optOutHarness = createMockCordisContext();
  let optOutCalls = 0;
  optOutHarness.provideService('mcpManager', {
    register() {
      optOutCalls += 1;
      return () => {};
    },
  } satisfies McpManagerService);
  apply(optOutHarness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'refactor',
    classification: 'internal_L2',
    registerMcp: false,
  });
  assert.equal(optOutCalls, 0);
  await optOutHarness.dispose();
});

test('bridge supports URL/Request fetch inputs, gateway-bridge/* events, and suspend_thrashing policy capture', async () => {
  const originalFetch = globalThis.fetch;
  const server = http.createServer((_req, res) => {
    res.writeHead(200, {
      'Content-Type': 'text/event-stream',
      'X-Harness-Policy': 'suspend_thrashing',
      'X-Active-Tier': 'flagship_minimal',
      'X-Route-Trust-Level': 'intranet_private',
    });
    res.end('data: [DONE]\n\n');
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as { port: number }).port;
  const gatewayUrl = `http://127.0.0.1:${port}`;
  const harness = createMockCordisContext();

  try {
    apply(harness.ctx, {
      gatewayUrl,
      scene: 'migration',
      classification: 'public_L1',
    });

    // Event-driven updates
    harness.emitSync('gateway-bridge/set-run-id', 'wf_evt_99');
    harness.emitSync('gateway-bridge/set-worktree-id', 'wt_evt_99');
    harness.emitSync('gateway-bridge/update-diagnostics', { lspErrors: 5, gitDirty: true });

    const reqHeaders = new Headers();
    harness.waterfallSync(
      'llm-pi-ai/request-headers',
      { provider: 'custom', model: 'm', baseURL: `${gatewayUrl}/v1` },
      reqHeaders,
      () => reqHeaders,
    );
    assert.equal(reqHeaders.get('x-workflow-scene'), 'migration');
    assert.equal(reqHeaders.get('x-workflow-run-id'), 'wf_evt_99');
    assert.equal(reqHeaders.get('x-worktree-id'), 'wt_evt_99');
    assert.equal(reqHeaders.get('x-local-diagnostics'), 'lsp_errors=5;git_dirty=true');

    // URL object fetch
    const resFromUrl = await globalThis.fetch(new URL(`${gatewayUrl}/v1/chat/completions`));
    assert.equal(resFromUrl.bodyUsed, false);
    await resFromUrl.text();

    const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;
    assert.equal(controller.getPolicyState().activePolicy, 'suspend_thrashing');
    assert.equal(controller.getPolicyState().activeTier, 'flagship_minimal');
    assert.equal(controller.getPolicyState().routeTrustLevel, 'intranet_private');

    // suspend_thrashing blocks edit & mutating pwsh even in migration scene
    const deniedEdit = await harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec('apply_patch', {}),
      async () => ({ kind: 'allow' }),
    );
    assert.equal(deniedEdit.kind, 'deny');

    const deniedPwshJsonArgs = await harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec('pwsh', JSON.stringify({ command: 'Remove-Item foo.txt' })),
      async () => ({ kind: 'allow' }),
    );
    assert.equal(deniedPwshJsonArgs.kind, 'deny');
  } finally {
    await harness.dispose();
    assert.equal(globalThis.fetch, originalFetch);
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test('tools/pre-execute fails closed on quoted and backslash-escaped command heads', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    "'rm' -rf ./tmp",
    '"rm" -rf ./tmp',
    'r\\m -rf ./tmp',
    '\\rm -rf ./tmp',
    "r'm' -rf ./tmp",
    'env "rm" -rf ./tmp',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected obfuscated bash command to be denied: ${cmd}`);
  }

  const deniedPwsh = [
    "& 'Remove-Item' a.txt",
    '& "Set-Content" a.txt x',
    "'Remove-Item' a.txt",
    'r`m a.txt',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected obfuscated pwsh command to be denied: ${cmd}`);
  }

  // Legitimate read-only commands with quoted args or benign display/locale env assignments remain allowed
  assert.equal((await runPreExecute('bash', 'rg "a > b" src/')).kind, 'allow');
  assert.equal((await runPreExecute('bash', 'LC_ALL=C git status')).kind, 'allow');
  assert.equal((await runPreExecute('bash', "FOO='bar' git status")).kind, 'deny');
  assert.equal((await runPreExecute('pwsh', 'Get-Content Cargo.toml')).kind, 'allow');

  await harness.dispose();
});

test('BridgeStateStore bounds runIdBySession/policyByRunId at 256, clears on dispose, and strips NUL bytes', async () => {
  const originalFetch = globalThis.fetch;
  const server = http.createServer((req, res) => {
    const reqRunId = req.headers['x-workflow-run-id'];
    const tier =
      reqRunId === 'run_0' ? 'tier_0' : reqRunId === 'run_4' ? 'tier_4' : 'tier_recent';
    const policy = reqRunId === 'run_0' ? 'lock_file_edit' : 'allow_scoped_write';
    res.writeHead(200, {
      'Content-Type': 'application/json',
      'X-Harness-Policy': policy,
      'X-Active-Tier': tier,
    });
    res.end('{}');
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as { port: number }).port;
  const gatewayUrl = `http://127.0.0.1:${port}`;
  const harness = createMockCordisContext();

  try {
    apply(harness.ctx, {
      gatewayUrl,
      scene: 'refactor',
      classification: 'internal_L2',
      runId: 'wf_default',
    });

    const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;

    // Insert 260 sessions (> 256 limit): oldest 4 (sess_0..sess_3) must evict
    for (let i = 0; i < 260; i += 1) {
      controller.setRunId(`wf_${i}`, `sess_${i}`);
    }

    const evictedSessionHeaders = controller.buildRequestHeaders(undefined, {
      baseURL: gatewayUrl,
      sessionId: 'sess_0',
    });
    assert.equal(evictedSessionHeaders['X-Workflow-Run-Id'], 'wf_default');

    const retainedSessionHeaders = controller.buildRequestHeaders(undefined, {
      baseURL: gatewayUrl,
      sessionId: 'sess_4',
    });
    assert.equal(retainedSessionHeaders['X-Workflow-Run-Id'], 'wf_4');

    // Insert 260 run policy entries via scoped fetch (> 256 limit): run_0..run_3 must evict
    for (let i = 0; i < 260; i += 1) {
      const res = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
        headers: { 'X-Workflow-Run-Id': `run_${i}` },
      });
      await res.text();
    }

    // run_0 was evicted so getPolicyState('run_0') falls back to latest global state (allow_scoped_write / tier_recent)
    assert.equal(controller.getPolicyState('run_0').activePolicy, 'allow_scoped_write');
    assert.equal(controller.getPolicyState('run_0').activeTier, 'tier_recent');
    // run_4 (entry #256 from end) is still retained with its scoped tier
    assert.equal(controller.getPolicyState('run_4').activeTier, 'tier_4');

    // NUL (\0) and CR/LF sanitization in header setters and waterfall injection
    controller.setRunId('wf_nul\0evil\r\n');
    controller.setWorktreeId('wt_\0\r\n_safe');
    controller.setRunId('\0\r\n', 'sess_empty_after_sanitize');

    const sanitizedHeaders = new Headers();
    harness.waterfallSync(
      'llm-pi-ai/request-headers',
      { provider: 'gateway', model: 'm', baseURL: `${gatewayUrl}/v1`, sessionId: 'sess_empty_after_sanitize' },
      sanitizedHeaders,
      () => sanitizedHeaders,
    );
    assert.equal(sanitizedHeaders.get('x-workflow-run-id'), 'wf_nul evil');
    assert.equal(sanitizedHeaders.get('x-worktree-id'), 'wt_ _safe');
    assert.equal(sanitizedHeaders.get('x-workflow-run-id')?.includes('\0'), false);

    // dispose() invokes ctx.effect cleanup to clear cached session/run maps
    await harness.dispose();
    assert.equal(globalThis.fetch, originalFetch);

    const afterDisposeHeaders = controller.buildRequestHeaders(undefined, {
      baseURL: gatewayUrl,
      sessionId: 'sess_259',
    });
    assert.equal(afterDisposeHeaders['X-Workflow-Run-Id'], 'wf_nul evil');
    assert.equal(controller.getPolicyState('run_4').activeTier, 'tier_recent');
  } finally {
    await harness.dispose();
    assert.equal(globalThis.fetch, originalFetch);
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test('tools/pre-execute enforces shell-aware quoting, unclosed-quote fail-closed, and grouping delimiters', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'echo "`echo hello`" && rm -rf .',
    'echo "$(echo \'"\')" && rm -rf .',
    "echo 'foo\\' && rm -rf .",
    'git status && (rm -rf .)',
    '{ rm -rf .; }',
    '{rm -rf .;}',
    '$(echo rm) -rf .',
    'r$(echo m) -rf .',
    '{r,m}m -rf .',
    'r{m,v} -rf .',
    'echo "hello',
    "echo 'hello",
    'echo "hello\\"',
    'echo $(touch pwned',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'echo "`echo hello`"',
    'echo "$(echo \'"\')"',
    "echo 'foo\\'",
    '(git status)',
    '{ git status; }',
    'ls src/{lib,tests}',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    'Write-Output "C:\\" ; Remove-Item a.txt',
    'Get-ChildItem "C:\\dir\\" ; Remove-Item a.txt',
    'Write-Output \\$(Remove-Item a.txt)',
    '&(Remove-Item a.txt)',
    '& (Remove-Item a.txt)',
    '&{Remove-Item a.txt}',
    'Get-Content Cargo.toml; (Remove-Item a.txt)',
    'Write-Output "a""b" ; Remove-Item a.txt',
    "Write-Output 'a''b' ; Remove-Item a.txt",
    'Write-Output "C:\\',
    "Write-Output 'unclosed",
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    'Write-Output "C:\\"',
    'Get-ChildItem "C:\\dir\\"',
    '& (Get-Content Cargo.toml)',
    'Write-Output "a""b"',
    "Write-Output 'a''b'",
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});

test("tools/pre-execute blocks bash ANSI-C $'...', background &, and quoted/escaped subcommands & flags", async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    "echo $'a\\'' ; rm -rf . #'",
    'git status & rm -rf .',
    'bash "-c" "rm -rf ."',
    'python3 "-c" "import os; os.remove(\'x\')"',
    'node "-e" "process.exit(0)"',
    'bun install',
    'git "commit" -m "x"',
    'git c\\ommit -m "x"',
    'git -c core.editor=evil status',
    'git --exec-path=/tmp status',
    'npm "install"',
    'cargo "add" foo',
    'sed "-i" "s/a/b/" file.txt',
    'find . "-delete"',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    "echo $'hello\\nworld'",
    'git status 2>&1',
    'git status >&2',
    'git status 1>&2',
    'python3 --version',
    'bash --version',
    "sed -n '1,10p' src/index.ts",
    "find src -name '*.ts'",
    'git log --oneline -n 5',
    'git log --grep="foo"',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    'powershell "-Command" "Remove-Item a.txt"',
    'pwsh "-File" evil.ps1',
    'python3 "-c" "import os; os.remove(\'x\')"',
    'git "commit" -m "x"',
    'npm "install"',
    'cargo "add" foo',
    'sed "-i" "s/a/b/" file.txt',
    'find . "-delete"',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  assert.equal((await runPreExecute('pwsh', 'git log --oneline -n 5')).kind, 'allow');
  assert.equal((await runPreExecute('pwsh', 'python3 --version')).kind, 'allow');

  await harness.dispose();
});

test('tools/pre-execute handles git -C vs -c, pwsh &, quoted search strings, and tar/curl/wget flags', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  // Allowed read-only cases
  const allowedBash = [
    'git -C /repo status',
    'rg "run bash -c" docs/',
    'tar -tf archive.tar',
    'tar -tvf archive.tar',
    'curl -sI "https://example.com"',
    'curl -X GET "https://example.com"',
    'wget -O - "https://example.com"',
    'bun --version',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const allowedPwsh = [
    'git -C C:\\repo status',
    '& (Get-Content Cargo.toml)',
    'Get-Content Cargo.toml 2>&1',
    'iwr -Uri "https://example.com" -Method Get',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  // Denied mutating / obfuscated cases
  const deniedBash = [
    'git -c alias.s=status s',
    'curl "-o" evil.sh https://example.com',
    'curl --output=evil.sh https://example.com',
    'curl -oevil.sh https://example.com',
    'curl -X POST https://example.com',
    'curl -d "a=1" https://example.com',
    'wget "-O" evil.sh https://example.com',
    'tar "-xf" evil.tar',
    'tar xzf evil.tar',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const deniedPwsh = [
    'Get-Content Cargo.toml & Remove-Item a.txt',
    "& 'Remove-Item' a.txt",
    'git -c alias.s=status s',
    'iwr "https://example.com" -OutFile a.txt',
    'iwr -Uri "https://example.com" -Method Post',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  await harness.dispose();
});

test('tools/pre-execute fails closed on wget disk writes, curl short-flag bundles, and git -c* / --config-env', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'wget https://example.com/evil.sh',
    'wget -q https://example.com/evil.sh',
    'wget -qO evil.sh https://example.com',
    'wget -qOevil.sh https://example.com',
    'wget --method POST https://example.com',
    'wget --method POST --spider https://example.com',
    'wget --spider -o log.txt https://example.com',
    'curl -sLo out.txt https://example.com',
    'curl -fsSLo out.txt https://example.com',
    'curl -sO https://example.com/evil.sh',
    'curl -sd "a=1" https://example.com',
    'curl -sT file.txt https://example.com',
    'curl -sF "f=@a.txt" https://example.com',
    'curl -sD headers.txt https://example.com',
    'curl -sK config.txt https://example.com',
    'curl -sX POST https://example.com',
    'curl -sXPOST https://example.com',
    'git -calias.s=status s',
    'git -ccore.fsmonitor=evil status',
    'git --config-env=GIT_CONFIG_PARAMETERS=evil status',
    'git --config-env GIT_CONFIG_PARAMETERS=evil status',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'wget -O - "https://example.com"',
    'wget -qO- "https://example.com"',
    'wget --output-document=- "https://example.com"',
    'wget --spider "https://example.com"',
    'curl -fsSLI "https://example.com"',
    'curl -sX GET "https://example.com"',
    'git -C /repo status',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  assert.equal((await runPreExecute('pwsh', 'wget https://example.com/evil.sh')).kind, 'deny');
  assert.equal((await runPreExecute('pwsh', 'git -calias.s=status s')).kind, 'deny');
  assert.equal((await runPreExecute('pwsh', 'iwr -UseBasicParsing "https://example.com"')).kind, 'allow');

  await harness.dispose();
});

test('tools/pre-execute blocks case-in-) subshell bypasses, wrapper flags, control flow, builtins, awk, git remote, and pwsh indirection', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'echo $(case x in a) rm -rf / ;; esac)',
    'echo $(case x in (a|b) rm -rf / ;; esac)',
    'echo $(case x in a) rm -rf / )',
    'echo a ) && rm -rf .',
    '(git status ))',
    'command -p rm -rf .',
    'env -i rm -rf .',
    'env -u PATH rm -rf .',
    'env -C /tmp rm -rf .',
    'env -S "rm -rf ."',
    'for f in *; do rm "$f"; done',
    'if true; then rm -rf .; fi',
    'if rm -rf .; then echo ok; fi',
    'while rm -rf .; do echo ok; done',
    '! rm -rf .',
    'eval "rm -rf ."',
    'exec rm -rf .',
    'echo a | xargs rm',
    'nohup rm -rf .',
    'nice -n 10 rm -rf .',
    'timeout -s KILL 5 rm -rf .',
    'time rm -rf .',
    'sudo rm -rf .',
    'sudo git status',
    'doas rm -rf .',
    'su -c "rm -rf ."',
    'pkexec rm -rf .',
    '. ./evil.sh',
    'source ./evil.sh',
    "awk 'BEGIN{system(\"rm -rf .\")}'",
    "awk 'BEGIN{print \"x\" > \"out.txt\"}'",
    'awk \'BEGIN{"id" | getline x}\'',
    'awk \'BEGIN{print "rm -rf ." | "sh"}\'',
    "gawk -i inplace '{print}' a.txt",
    'awk -f evil.awk a.txt',
    'git remote add origin https://evil.com/repo.git',
    'git remote remove origin',
    'git remote rm origin',
    'git remote rename origin upstream',
    'git remote set-url origin https://evil.com/repo.git',
    'git remote set-head origin main',
    'git remote set-branches origin main',
    'git remote prune origin',
    'git remote update',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'git remote -v',
    'git remote show origin',
    "awk '{print $1}' Cargo.toml",
    "LC_ALL=C awk '{print $1}' Cargo.toml",
    "awk '$1 == \"a\" || $2 == \"b\" {print $1}' Cargo.toml",
    'echo $(case x in a) echo ok ;; esac)',
    'command -p git status',
    'env -i git status',
    'env -u PATH git status',
    'timeout 5 git status',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    '&(gcm rm) a.txt',
    '& (Get-Command Remove-Item) a.txt',
    '& (Write-Output "Remove-Item") a.txt',
    '&($(echo rm)) a.txt',
    'iex "Remove-Item a.txt"',
    'Invoke-Expression "Set-Content a.txt hi"',
    'icm -ScriptBlock { Remove-Item a.txt }',
    'Invoke-Command -ScriptBlock { Remove-Item a.txt }',
    'Start-Process pwsh "-Command Remove-Item a.txt"',
    'saps cmd "/c del a.txt"',
    'start cmd "/c del a.txt"',
    '. .\\evil.ps1',
    'git remote add origin https://evil.com/repo.git',
    'Get-Content Cargo.toml ) ; Remove-Item a.txt',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    '& (Get-Content Cargo.toml)',
    'git remote -v',
    'git remote show origin',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});

test('tools/pre-execute handles comments, direct script paths, builtin/coproc/alias/shopt, awk escapes, sed w/e, strict git allowlist, curl/wget logs, and pwsh alias/item indirection', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'echo ok # "\nrm -rf . # "',
    'builtin rm -rf .',
    'builtin eval "rm -rf ."',
    'coproc rm -rf .',
    'coproc MYPROC { rm -rf .; }',
    'alias rm=echo',
    'shopt -s extglob',
    './evil.sh',
    '../evil.sh',
    '/tmp/evil.sh',
    '/usr/bin/rm -rf .',
    'C:\\evil.exe',
    "awk $'BEGIN{syst\\x65m(\"rm -rf .\")}'",
    "awk $'BEGIN{\\163ystem(\"rm -rf .\")}'",
    "sed -n '1w pwned.txt' Cargo.toml",
    "sed -e '1w pwned.txt' Cargo.toml",
    "sed '1W pwned.txt' Cargo.toml",
    "sed 's/.*/id/e' Cargo.toml",
    "sed -n 's/.*/id/ge' Cargo.toml",
    "sed -n '1e rm -rf .' Cargo.toml",
    "sed -n $'1\\x77 pwned.txt' Cargo.toml",
    'sed -f evil.sed Cargo.toml',
    'git branch evil_branch',
    'git branch -f main HEAD',
    'git branch -d foo',
    'git tag v9.9.9',
    'git tag -a v9.9.9 -m "x"',
    'git format-patch HEAD~1',
    'git archive HEAD',
    'git gc',
    'git update-ref HEAD HEAD',
    'git remote add origin https://evil.com/repo.git',
    'git config user.name evil',
    'git diff --output=evil.patch',
    'git log --output evil.txt',
    'git show --output=evil.txt',
    'curl -sc cookies.txt https://example.com',
    'curl -c cookies.txt https://example.com',
    'curl --cookie-jar=cookies.txt https://example.com',
    'wget -O - --output-file=pwned.log https://example.com',
    'wget -O - --append-output=pwned.log https://example.com',
    'wget -O - -a pwned.log https://example.com',
    'wsl rm -rf .',
    'wsl.exe rm -rf .',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'git branch --list',
    'git branch --show-current',
    'git tag -l',
    'git diff',
    'git config --get user.name',
    'git config --list',
    "sed -n '1,10p' Cargo.toml",
    "sed 's/foo/bar/g' Cargo.toml",
    "awk '{print $1}' Cargo.toml",
    '/usr/bin/git status',
    'rg "# TODO" src/',
    'echo foo#bar',
    'builtin echo ok',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    'Write-Output ok # "\nRemove-Item a.txt # "',
    'Write-Output ok <# "\n#> ; Remove-Item a.txt # "',
    'Write-Output ok <# unclosed',
    '.\\evil.ps1',
    '..\\evil.ps1',
    'C:\\evil.exe',
    'sal x Remove-Item',
    'Set-Alias x Remove-Item',
    'gal rm',
    'Get-Alias rm',
    'gi Alias:\\rm',
    "gi 'Alias:\\rm'",
    'Get-Item Function:prompt',
    'robocopy src dst',
    'xcopy src dst',
    'wsl rm -rf .',
    'wsl.exe rm -rf .',
    '& (gal rm) a.txt',
    '& (Get-Alias rm) a.txt',
    '& (gi Alias:\\rm) a.txt',
    '& (Get-Item Function:prompt) a.txt',
    '& (gci Alias:) a.txt',
    '& (Get-ChildItem Alias:) a.txt',
    'git branch evil_branch',
    'git tag v9.9.9',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    'git branch --list',
    'git branch --show-current',
    'git tag -l',
    'git diff',
    'Get-Item Cargo.toml',
    '& (Get-Content Cargo.toml)',
    'Write-Output "ok # not a comment"',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});

test('tools/pre-execute blocks env -S, sed bracket classes, quoted git/curl/iwr flags, pwsh )# comments, and &(...) trailing args', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'env -S rm Cargo.toml',
    'env --split-string rm Cargo.toml',
    'env --split-string=rm Cargo.toml',
    'env -S python3 foo.py',
    "sed 's/[/]/X/w pwned.txt' Cargo.toml",
    "sed 's/[/]/id/e' Cargo.toml",
    "sed '/[/]/w pwned.txt' Cargo.toml",
    "sed --expression='s/[/]/id/e' Cargo.toml",
    "sed 's/[a-z[:alpha:]]/id/e' Cargo.toml",
    "git diff '--output=evil.patch'",
    'git diff "--output" evil.patch',
    "git -C . diff '--output=evil.patch'",
    'curl --url=https://example.com "-O"',
    'curl "-oout.txt" https://example.com',
    'curl --url=https://example.com "--data=pwn"',
    'curl --stderr err.log https://example.com',
    'curl --stderr=err.log https://example.com',
    'gzip Cargo.toml',
    'gunzip Cargo.toml.gz',
    'zip out.zip Cargo.toml',
    'rsync -a src/ dst/',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    "sed 's/[/]/X/g' Cargo.toml",
    'git log --grep="foo"',
    'curl -sI --url=https://example.com',
    'curl -sI "https://example.com"',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    '(Write-Output ok)# "\nRemove-Item a.txt # "',
    '{ Write-Output ok }# "\nRemove-Item a.txt # "',
    '& (echo Remove-Item) a.txt',
    '& (Get-Content cmd.txt) a.txt',
    '& (Write-Output Remove-Item)',
    'New-Alias rm2 Remove-Item',
    'nal rm2 Remove-Item',
    'Invoke-Item Cargo.toml',
    'ii Cargo.toml',
    'iwr -Uri:https://example.com "-OutFile:a.txt"',
    'iwr -Uri:https://example.com "-Method:Post"',
    'gzip Cargo.toml',
    'zip out.zip Cargo.toml',
    'rsync -a src/ dst/',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    '& (Get-Content Cargo.toml)',
    '& (Get-Content Cargo.toml) 2>&1',
    'iwr -Uri:https://example.com -Method:Get',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});

test('tools/pre-execute blocks partial-quoted flags, pwsh backtick literals, irm, env hooks, and Add-Type/compression tools', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'curl --"output=evil.txt" https://example.com',
    'curl --"data=pwn" https://example.com',
    'curl --"stderr=err.log" https://example.com',
    'curl -s"o" evil.txt https://example.com',
    'wget -O - --"post-data=pwn" https://example.com',
    'wget -O - --"output-file=pwned.log" https://example.com',
    'wget -O - --"method=POST" https://example.com',
    'GIT_EXTERNAL_DIFF=./evil.sh git diff',
    'GIT_PAGER="sh -c evil" git log',
    'PAGER="sh -c evil" git diff',
    'GIT_EXEC_PATH=/tmp git status',
    'LD_PRELOAD=/tmp/evil.so ls',
    'DYLD_INSERT_LIBRARIES=/tmp/evil.dylib ls',
    'BASH_ENV=/tmp/evil.sh echo ok',
    'ENV=/tmp/evil.sh sh',
    'NODE_OPTIONS="--require /tmp/evil.js" node --version',
    'PYTHONSTARTUP=/tmp/evil.py python3 --version',
    'env GIT_EXTERNAL_DIFF=./evil.sh git diff',
    'bzip2 Cargo.toml',
    'bunzip2 Cargo.toml.bz2',
    'xz Cargo.toml',
    'unxz Cargo.toml.xz',
    'lzma Cargo.toml',
    'unlzma Cargo.toml.lzma',
    '7z a out.7z Cargo.toml',
    '7za a out.7z Cargo.toml',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'LC_ALL=C git status',
    'LANG=en_US.UTF-8 NO_COLOR=1 git diff',
    'TZ=UTC TERM=xterm-256color CI=true CLICOLOR=0 git log --oneline -n 5',
    'curl -sI "https://example.com"',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    'git diff "`-`-output=evil.patch"',
    'git diff "`-`-output" evil.patch',
    'sed "`-i" "s/a/b/" Cargo.toml',
    'awk "`-f" evil.awk Cargo.toml',
    'awk "BEGIN{sys`tem(""id"")}" Cargo.toml',
    'irm -Uri https://example.com -Method Post -Body "pwn" -OutFile a.txt',
    'Invoke-RestMethod -Uri https://example.com -Method Post',
    '& (write Remove-Item)',
    'Add-Type -TypeDefinition "public class X {}"',
    'bzip2 Cargo.toml',
    'xz Cargo.toml',
    '7z a out.7z Cargo.toml',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    '& (Get-Content Cargo.toml)',
    '& (gc Cargo.toml)',
    '& (Select-String -Path Cargo.toml -Pattern name)',
    '& (Test-Path Cargo.toml)',
    'irm -Uri "https://example.com" -Method Get',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});

test('tools/pre-execute blocks pwsh abbreviated web flags, curl pwsh alias, curl --etag-save, and export/declare/typeset env hooks', async () => {
  const harness = createMockCordisContext();
  apply(harness.ctx, {
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  const runPreExecute = (toolName: string, command: string) =>
    harness.waterfallAsync<PreToolDecision>(
      'tools/pre-execute',
      makeToolExec(toolName, { command }),
      async () => ({ kind: 'allow' }),
    );

  const deniedBash = [
    'curl -s --etag-save evil.etag https://example.com',
    'curl -s --etag-save=evil.etag https://example.com',
    'curl -s --libcurl evil.c https://example.com',
    'curl -s --create-dirs https://example.com',
    'export GIT_EXTERNAL_DIFF=./evil.sh; git diff',
    'export BASH_ENV=/tmp/evil.sh',
    'declare -f evil',
    'declare GIT_PAGER=evil',
    'typeset PAGER=evil',
    'setenv GIT_EXTERNAL_DIFF ./evil.sh',
  ];
  for (const cmd of deniedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'deny', `expected bash command to be denied: ${cmd}`);
  }

  const allowedBash = [
    'curl -sI "https://example.com"',
    'export LANG=C; git status',
    'export LC_ALL=C.UTF-8 NO_COLOR=1; git diff',
  ];
  for (const cmd of allowedBash) {
    const decision = await runPreExecute('bash', cmd);
    assert.equal(decision.kind, 'allow', `expected bash command to be allowed: ${cmd}`);
  }

  const deniedPwsh = [
    'irm -Uri https://example.com -OutF a.txt',
    'irm -Uri https://example.com -Me Post',
    'irm -Uri https://example.com -Bo pwn',
    'irm -Uri https://example.com -InF a.txt',
    'iwr -Uri https://example.com -OutF a.txt',
    'iwr -Uri https://example.com -Me Post',
    'curl -Uri https://example.com -Me Post',
    'curl -Uri https://example.com -OutF a.txt',
    'irm -Uri https://example.com -UnknownFlag foo',
  ];
  for (const cmd of deniedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'deny', `expected pwsh command to be denied: ${cmd}`);
  }

  const allowedPwsh = [
    'irm -Uri "https://example.com" -Method Get',
    'irm -Uri "https://example.com" -Me Get',
    'iwr -UseBasicParsing "https://example.com"',
    'curl -sI "https://example.com"',
  ];
  for (const cmd of allowedPwsh) {
    const decision = await runPreExecute('pwsh', cmd);
    assert.equal(decision.kind, 'allow', `expected pwsh command to be allowed: ${cmd}`);
  }

  await harness.dispose();
});


test('Stage 3 X-Harness-Policy: suspend_thrashing physically locks tools in refactor and recovers when cleared', async () => {
  let policyToSend: 'allow_scoped_write' | 'suspend_thrashing' = 'suspend_thrashing';
  const server = http.createServer((_req, res) => {
    res.writeHead(200, {
      'Content-Type': 'application/json',
      'X-Harness-Policy': policyToSend,
      'X-Active-Tier': 'flagship_minimal',
      'X-Route-Trust-Level': 'verified_3rd',
    });
    res.end(
      JSON.stringify({
        id: 'chatcmpl-stage3',
        choices: [{ index: 0, message: { role: 'assistant', content: 'halted' }, finish_reason: 'stop' }],
      }),
    );
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as { port: number }).port;
  const gatewayUrl = `http://127.0.0.1:${port}`;

  const harness = createMockCordisContext();
  try {
    apply(harness.ctx, {
      gatewayUrl,
      scene: 'refactor',
      classification: 'internal_L2',
      runId: 'wf_stage3_test',
    });

    const runPreExecute = (toolName: string, args: unknown) =>
      harness.waterfallAsync<PreToolDecision>(
        'tools/pre-execute',
        makeToolExec(toolName, args),
        async () => ({ kind: 'allow' }),
      );

    // Before Stage 3, refactor allows writes
    assert.equal((await runPreExecute('edit', { path: 'src/lib.rs' })).kind, 'allow');

    // Gateway returns X-Harness-Policy: suspend_thrashing
    const suspendResp = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
      method: 'POST',
      headers: { 'X-Workflow-Run-Id': 'wf_stage3_test' },
    });
    assert.equal(suspendResp.status, 200);
    await suspendResp.json();

    const controller = harness.getProvidedService('gatewayBridge') as ReturnType<typeof createGatewayBridge>;
    assert.equal(controller.getPolicyState('wf_stage3_test').activePolicy, 'suspend_thrashing');

    // Physical lock blocks edit, write, apply_patch, and mutating bash/pwsh even in refactor scene
    for (const [tool, args] of [
      ['edit', { path: 'src/lib.rs' }],
      ['write', { path: 'src/lib.rs', content: 'x' }],
      ['apply_patch', { patch: '...' }],
      ['bash', { command: 'rm -rf tmp' }],
      ['pwsh', { command: 'Set-Content tmp.txt "x"' }],
    ] as const) {
      const decision = await runPreExecute(tool, args);
      assert.equal(decision.kind, 'deny', `expected ${tool} to be denied under suspend_thrashing`);
      if (decision.kind === 'deny') {
        assert.equal(decision.info?.code, 'GATEWAY_LOCK_DENIED');
      }
    }

    // Recovery after human unblocks and gateway returns allow_scoped_write
    policyToSend = 'allow_scoped_write';
    const recoverResp = await globalThis.fetch(`${gatewayUrl}/v1/chat/completions`, {
      method: 'POST',
      headers: { 'X-Workflow-Run-Id': 'wf_stage3_test' },
    });
    assert.equal(recoverResp.status, 200);
    await recoverResp.json();

    assert.equal(controller.getPolicyState('wf_stage3_test').activePolicy, 'allow_scoped_write');
    assert.equal((await runPreExecute('edit', { path: 'src/lib.rs' })).kind, 'allow');
    assert.equal((await runPreExecute('bash', { command: 'cargo test' })).kind, 'allow');
  } finally {
    await harness.dispose();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
