# `@gateway/dsh-plugin-gateway-bridge`

Thin Harness `Gateway Bridge` Cordis plugin for `DeepSeek Harness (dsh)`.

## Public Exports (`src/index.ts`)

- `name` (`'gateway-bridge'`), `inject` (`[]`), `Config` (Standard Schema V1 validator with defaults)
- `apply(ctx, config?)` — Cordis plugin entry registering:
  - synchronous `'llm-pi-ai/request-headers'` waterfall (`X-Workflow-*`, `X-Local-Diagnostics` from in-memory cache)
  - URL-scoped `globalThis.fetch` interceptor capturing `X-Harness-Policy`, `X-Active-Tier`, and `X-Route-Trust-Level` without consuming `response.body`, restored via `ctx.effect`
  - `'tools/pre-execute'` cross-platform physical read/write lock (`edit`, `write`, `apply_patch`, POSIX `bash`, Windows `pwsh`, and full shell denial in `review` scene)
  - non-clobbering optional `mcpManager.register('gateway', { transport: 'streamable-http', url })`
- `createGatewayBridge(config)` — pure bridge facade with runtime state helpers (`updateDiagnostics`, `setScene`, `setClassification`, `setRunId`, `setWorktreeId`, `getState`, `getPolicyState`, `attach`)

## Scripts

- `npm run lint:boundaries` — validates module boundary imports
- `npm run typecheck` — runs TypeScript type checking (`tsc --noEmit`)
- `npm run lint` — verifies test compilation and lint rules
- `npm run build` — emits compiled ESM + `.d.ts` artifacts to `dist/`
- `npm test` — compiles and runs `node --test dist-test/tests/*.test.js`
