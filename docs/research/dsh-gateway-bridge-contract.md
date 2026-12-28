# `dsh` Gateway Bridge & Physical Lock Contract

> **Research Date**: 2026-12-28  
> **Wayfinder Issue**: `#3` (`[wayfinder:research]`)  
> **Primary Sources Inspected**: `.reference/deepseek-harness/` (`v0.4.0-rc.1`) & `.reference/cordis/`  
> **Target Deliverable**: Contract specification for `companion/dsh-plugin-gateway-bridge` (`Gateway Bridge`) and `gw attach` wiring in Milestone 1.

---

## Executive Summary

Inspecting `deepseek-harness` (`dsh`) and `cordis` primary sources establishes five hard integration constraints for wiring `dsh` (`Thin Harness`) to the dual-plane Agentic AI Gateway (`127.0.0.1:8787`):

1. **Non-destructive LLM route mounting**: Use a standalone `@deepseek-ai/dsh-llm-pi-ai/provider` row (`api: 'openai-completions'`, explicit `baseURL`, explicit `models`, `retryPolicy: { mode: 'normal', maxRetries: 0 }`, and **omitted `apiKeyEnv`**) rather than patching `llm-pi-ai.config.providers`, avoiding dictionary replacement and `MISSING_CREDENTIAL` failures on loopback.
2. **Strictly synchronous request header injection**: `'llm-pi-ai/request-headers'` executes synchronously inside `PiAiAdapter`; all `X-Workflow-*` and `X-Local-Diagnostics` values must be read from a synchronous in-memory cache updated asynchronously elsewhere, never via `git` child-process spawns or async I/O inside the hook.
3. **Scoped `globalThis.fetch` response header capture**: Because `StreamChunk` and `llm/stream` do not surface HTTP response headers, the bridge must install a URL-scoped `globalThis.fetch` wrapper (active only for URLs starting with the configured gateway `baseURL`) to capture `X-Harness-Policy`, `X-Active-Tier`, and `X-Route-Trust-Level`, restoring the original `fetch` via `ctx.effect` on fiber disposal.
4. **Cross-platform physical read/write lock**: Intercept `'tools/pre-execute'` (returning `PreToolDecision` `{ kind: 'deny', reason, info }`) before `tools/execute` dispatch for `edit`, `write`, `apply_patch`, `bash`, and Windows `pwsh` (`tool-pwsh`), differentiating `review` (`edit: deny` + `shell: deny`) from `lock_file_edit` (`ask` / `tutor`) command/cmdlet mutation filtering.
5. **Non-clobbering MCP & local plugin loading**: Load the bridge in `$DSH_HOME/cordis.patch.yml` via a resolved local filesystem path or `file://` URL (automatically converted to `file://` by `loadOptionalPatches`), and register the gateway MCP server via `@deepseek-ai/dsh-mcp-manager/server` / `ctx.mcpManager.register(...)` or read-merged `mcp-manager.servers` (`streamable-http` primary, `gw mcp-stdio` fallback) without overwriting user entries.

---

## 1. Standalone `@deepseek-ai/dsh-llm-pi-ai/provider` Route Contract

### 1.1 Why a Standalone Provider Row (Never Overwrite `llm-pi-ai.config.providers`)

- In `dsh`'s base bundle (`.reference/deepseek-harness/packages/bundle/base/cordis.patch.yml:L151-152`), the `llm-pi-ai` adapter (`id: llm-pi-ai`, `name: '@deepseek-ai/dsh-llm-pi-ai'`) mounts dormant with an empty `providers` dictionary (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/config.ts:L402-404`, `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L306-311`).
- Cordis patch application replaces an existing row's entire `config` block rather than deep-merging dictionaries (`.reference/deepseek-harness/packages/bundle/base/cordis.patch.yml:L6-7`). Patching `id: llm-pi-ai` with `config.providers` would clobber any user-configured providers in the profile patch written by the Models page (`.reference/deepseek-harness/packages/llm/llm-pi-ai/README.md:L110`).
- Instead, `@deepseek-ai/dsh-llm-pi-ai/provider` exports a dedicated provider-row plugin (`name = 'llm-pi-ai-provider'`, `inject = ['piAiProviders']`, `Config = ProviderConfig`) that registers a single route into `PiAiProviderRegistry` (`ctx.piAiProviders.register(config.provider, rowProfile(config))`) without touching `llm-pi-ai.config.providers` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/provider-row.ts:L15-28`, `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/registry.ts:L129-189`).
- Composition precedence: `routesInEffect()` lays `rows.before`, then `llm-pi-ai`'s own `providers` dict, then `rows.after` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/registry.ts:L107-122`). Placing the `gateway` provider row in `$DSH_HOME/cordis.patch.yml` appends it after the `base` bundle's `llm-pi-ai` row (`rows.after`), so it coexists cleanly alongside user routes.

### 1.2 Required Fields for a Custom Gateway Route

For a route key not shipped in `pi-ai`'s built-in catalog (such as `'gateway'`), `catalogProvider('gateway')` returns `undefined` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/catalog.ts:L229-231`). Consequently, `resolveRouteModels()` and `buildProvider()` enforce strict requirements:

| Field | Required Value / Constraint | Primary Source Anchor |
|---|---|---|
| `provider` | `'gateway'` (non-empty route key selected by `GenerateOptions.provider`) | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/config.ts:L273-276,L414-417` |
| `api` | `'openai-completions'` (must be one of `supportedProtocols()`: `openai-completions`, `openai-responses`, `anthropic-messages`, `google-generative-ai`) | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/provider.ts:L21-26,L130-136`, `catalog.ts:L1027-1039` |
| `baseURL` | `'http://127.0.0.1:8787/v1'` (non-empty; required because uncataloged routes have no `providerBaseUrl`) | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/config.ts:L504-506`, `catalog.ts:L1040-1043` |
| `models` | Explicit non-empty array `[{ id: '...', ... }]` (uncataloged routes fail with `resolves no models` when `models` is omitted or empty; `modelOverrides` is rejected on uncataloged routes) | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/catalog.ts:L984-1013` |
| `retryPolicy` | `{ mode: 'normal', maxRetries: 0 }` | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/config.ts:L398,L602`, `.reference/deepseek-harness/packages/llm/llm/src/retry-policy.ts:L15-26,L91-99` |
| `apiKeyEnv` | **Omitted** (`undefined`) for loopback gateway | `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L175-211` |

#### `retryPolicy: { mode: 'normal', maxRetries: 0 }`

- If `retryPolicy` is omitted, `resolveRetryPolicy()` defaults to `mode: 'normal', maxRetries: 5` with exponential backoff (`initialDelayMs: 500`, `maxDelayMs: 10000`) (`.reference/deepseek-harness/packages/llm/llm/src/retry-policy.ts:L15-18,L156-167`).
- `PiAiAdapter` always passes `maxRetries: 0` to `pi-ai` (`profileOptions()`), delegating all retries to `@deepseek-ai/dsh-llm-retry` on `'agent/request-finish'` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L150-151`, `.reference/deepseek-harness/packages/llm/llm-retry/src/index.ts:L223,L243-248`).
- Setting `retryPolicy: { mode: 'normal', maxRetries: 0 }` on the `gateway` provider row disables `dsh-llm-retry` retries (`previousRetry >= policy.maxRetries` immediately hits `0 >= 0` and delegates to `next()`) so `gw-proxy`'s `Compute Plane` circuit breaker and multi-track failover remain the sole retry authority without multiplicative client+proxy retry storms.

#### Omitted `apiKeyEnv` vs `MISSING_CREDENTIAL`

- When `apiKeyEnv` is set, `resolveApiKey()` queries `ctx.credentials.resolve(ref)` (or `launchEnvironmentOf(ctx)`); if unset or empty, it **throws `LlmError(..., 'MISSING_CREDENTIAL')`** before any request or `listModels()` call—returning `[]` from `listModels()` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L186-210`, `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L358-363`).
- When `apiKeyEnv` is **omitted** (`ref === undefined`), `resolveApiKey()` returns `undefined` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L185`). For a custom route where `catalog === undefined`, `routeAuth()` uses `harnessApiKeyAuth(spec.displayName)`, which returns `{ auth: {}, source: name }` when `credential?.key === undefined`—allowing unauthenticated loopback requests to `http://127.0.0.1:8787/v1` without failing `MISSING_CREDENTIAL` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/provider.ts:L45-53,L84-88`). (Real upstream API keys live exclusively in `gw-vault`'s `Credential Broker`, never in `dsh`.)

---

## 2. Synchronous `'llm-pi-ai/request-headers'` Waterfall Hook

### 2.1 Hook Signature & Synchronous Execution Invariant

- `@deepseek-ai/dsh-llm-pi-ai` augments Cordis `Events` with `'llm-pi-ai/request-headers'` (`@mode waterfall`) (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L54-71`):
  ```ts
  'llm-pi-ai/request-headers'(
    request: PiAiRequestHeaderContext,
    headers: Headers,
    next: () => Headers,
  ): Headers
  ```
- `PiAiRequestHeaderContext` is a frozen object containing `{ provider, model, baseURL, sessionId?, purpose? }` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/types.ts:L6-10`, `.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L244-250`).
- `PiAiAdapter` invokes `prepareHeaders` **synchronously** inside `requestHeaders()`:
  - `prepareHeaders: (request, headers) => ctx.waterfall('llm-pi-ai/request-headers', request, headers, () => headers)` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/index.ts:L221`).
  - `ctx.waterfall` delegates to Cordis `EventEmitter.cascade()`, which executes listeners synchronously and returns `Headers` directly, **not** a `Promise` (`.reference/cordis/packages/core/src/events.ts:L267-284,L318-326`).
  - `requestHeaders()` then enforces `attributionHeaders()` (`user-agent`) afterward and converts the result with `Object.fromEntries(headers)` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L251-253`, `.reference/deepseek-harness/packages/llm/llm/src/attribution.ts:L86-90`).
- **Scope & error contract**:
  - Covers every inference call (including auxiliary calls like session title generation and calls without `sessionId`), but **excludes model discovery** (`GET /v1/models`) (`.reference/deepseek-harness/packages/llm/llm-pi-ai/README.md:L189`).
  - Any thrown error or `TypeError` (e.g., invalid header name/value containing `\n`) immediately aborts the call **before HTTP dispatch** with `LlmError(..., 'REQUEST_HEADERS')` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L224-231,L254-259`, `.reference/deepseek-harness/packages/llm/llm-pi-ai/tests/request-headers.spec.ts:L108-130`).
  - Listeners must inspect `request.baseURL` (or `request.provider === 'gateway'`) before mutating `headers`, edit only the passed `headers` instance, call `return next()`, and never retain the `Headers` reference.

### 2.2 Required Gateway Extension Headers & Synchronous State Cache

The bridge plugin attaches the five `Compute Plane` request headers inside `'llm-pi-ai/request-headers'` strictly from **synchronous in-memory state**:

| Header | Valid Values / Format | Synchronous Source in `dsh-plugin-gateway-bridge` |
|---|---|---|
| `X-Workflow-Run-Id` | Opaque run identifier (e.g. `wf_...`, or derived from `request.sessionId` / plugin run state) | In-memory run map keyed by `request.sessionId` (with plugin-level fallback ID) |
| `X-Workflow-Scene` | `ask \| tutor \| refactor \| review \| migration` (fail-closed `400` in `gw-proxy` if invalid) | In-memory volatile/reactive plugin config or session-scene state |
| `X-Project-Classification` | `public_L1 \| internal_L2 \| secret_L3` (fail-closed `400` in `gw-proxy` if invalid) | In-memory volatile/reactive plugin config state |
| `X-Worktree-Id` | Worktree identifier (e.g. `wt_main`) | In-memory cached worktree identity |
| `X-Local-Diagnostics` | `lsp_errors=<int>;git_dirty=<true|false>` | In-memory `DiagnosticsCache` snapshot (`{ lspErrors: number, gitDirty: boolean }`) |

**Critical non-blocking rule**: Because `cascade()` is strictly synchronous, the listener **must never** spawn `git status`, read files, or await diagnostics inside `'llm-pi-ai/request-headers'`. Instead, a background/event-driven `DiagnosticsCache` inside `dsh-plugin-gateway-bridge` updates in-memory counters asynchronously (on plugin startup, periodic timer / `'tools/result'` events after `edit`/`write`/`apply_patch`/`bash`/`pwsh`, and diagnostics updates) so `'llm-pi-ai/request-headers'` performs an `O(1)` synchronous string read.

---

## 3. Scoped `globalThis.fetch` Response Header Capture

### 3.1 Why `fetch` Wrapping Is Required

- `PiAiAdapter.streamWithSnapshot()` consumes `snapshot.models.streamSimple(...)` and converts pi-ai `AssistantMessageEvent` items via `toStreamChunks()` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/adapter.ts:L487-496`).
- Although `pi-ai` invokes an `onResponse: (response: ProviderResponse) => void` callback internally, `PiAiAdapter` only retains `lastResponse` to extract `status`, `retry-after`, and `request-id`/`x-request-id` on **error** stop reasons via `responseFacts()` (`.reference/deepseek-harness/packages/llm/llm-pi-ai/src/stream.ts:L144-161,L340-345`).
- The public `StreamChunk` union exposed over `'llm/stream'` contains only `block-start`, `text-delta`, `reasoning-delta`, `tool-call-delta`, `block-end`, `usage`, and `finish` (`reason`, `replayState`, `requestId`, `traceId`)—**HTTP response headers are never surfaced on `StreamChunk` or `'llm/stream'`** (`.reference/deepseek-harness/packages/llm/llm/src/types.ts:L506-525`, `.reference/deepseek-harness/packages/llm/llm/src/index.ts:L79`).

### 3.2 Scoped Wrapper Design & Disposal Lifecycle

To observe `gw-proxy`'s response policy headers (`X-Harness-Policy`, `X-Active-Tier`, `X-Route-Trust-Level`) without breaking unrelated providers or tests:

1. **URL-prefix scoping**: On each `fetch(input, init)` call, normalize the target URL (`typeof input === 'string' ? input : input instanceof URL ? input.href : input.url`) and check whether it starts with the configured gateway origin/prefix (e.g., normalized `gatewayBaseURL` without trailing slash, matching `/chat/completions`, `/models`, etc.).
2. **Pass-through for non-gateway traffic**: If the URL does not match the gateway `baseURL` prefix, delegate immediately to `originalFetch(input, init)` with zero header inspection or allocation.
3. **Header extraction without body consumption**: For matching gateway URLs, `await originalFetch(input, init)`, read `response.headers.get('x-harness-policy')`, `response.headers.get('x-active-tier')`, and `response.headers.get('x-route-trust-level')` (updating the bridge's in-memory policy state, keyed by `X-Workflow-Run-Id` from request headers when present plus active global fallback), and **return the exact `Response` object untouched** so SSE streaming (`response.body`) is never buffered or cloned.
4. **Validation & failover safety**: Only update the active `X-Harness-Policy` state when the header matches the closed enum (`allow_scoped_write | lock_file_edit | suspend_thrashing`), ignoring absent headers on non-chat endpoints (like `/healthz` or `/v1/models`).
5. **Lifecycle cleanup via `ctx.effect`**: Register the wrapper inside `ctx.effect(() => { ... return () => { globalThis.fetch = originalFetch } })`. In Cordis, `Fiber._unload()` invokes registered disposers in reverse order when the plugin unloads or reloads (`.reference/cordis/packages/core/src/fiber.ts:L812-820`), guaranteeing `globalThis.fetch` is restored cleanly if the plugin is disabled, updated, or disposed (note: guard restoration so if another wrapper chained above it, disposal behaves deterministically).

---

## 4. Physical Read/Write Lock on `'tools/pre-execute'` and `'tools/execute'`

### 4.1 Tool Execution Pipeline Hooks

`ToolExecutionPipeline` (`@deepseek-ai/dsh-tools`) processes every tool invocation through three ordered stages (`.reference/deepseek-harness/packages/core/tools/src/pipeline.ts:L305-446`):

1. **`'tools/pre-execute'` (`@mode waterfall`)** (`.reference/deepseek-harness/packages/core/tools/src/events.ts:L18`, `pipeline.ts:L313-317`):
   - Signature: `(exec: ToolExecution, next: () => Promise<PreToolDecision>) => Promise<PreToolDecision>`.
   - `exec` carries `{ callId, rootCallId, name, arguments, agent, toolStep, parent, signal, token, definition, host }`, where `exec.arguments` is **losslessly JSON-cloned and `deepFreeze`d** before policy runs (`.reference/deepseek-harness/packages/core/tools/src/pipeline.ts:L209-214`, `contracts.ts:L315-340`).
   - Returning `{ kind: 'deny', reason, info }` (`.reference/deepseek-harness/packages/core/tools/src/contracts.ts:L491-496`) short-circuits execution before approval, `ctx.tools.checkGuards()`, and `tools/execute`, materializing a failed `ToolExecutionResult` (`isError: true`, `content: [{ type: 'text', text: 'Error: ' + reason }]`, `error: { message: reason, info }`) (`.reference/deepseek-harness/packages/core/tools/src/pipeline.ts:L328-340`).
   - Notice: `ToolExecutionPipeline` also checks monotonic `ctx.tools.guard(guard)` after `'tools/pre-execute'` (`pipeline.ts:L328`, `tools/src/index.ts:L580-597`), which cannot turn a denial back into allow, whereas `'tools/pre-execute'` is the extensible waterfall hook (`events.ts:L9-18`) supporting async/scope-aware policy decisions and custom `PreToolDecision` outcomes.
2. **`'tools/execute'` (`@mode waterfall`)** (`.reference/deepseek-harness/packages/core/tools/src/events.ts:L29`, `pipeline.ts:L419-423`):
   - Around-dispatch wrapper used by `timeout-policy` (`.reference/deepseek-harness/packages/guard/timeout-policy/src/index.ts:L56-80`) to wrap `exec.signal` or observe execution timing/errors.
   - `ToolExecutionPipeline` normalizes wrapper errors and preserves caller cancellation (`pipeline.ts:L416-445`). For the physical lock itself, `'tools/pre-execute'` is the primary enforcement boundary (blocking before `tool.execute()` or user approval runs), while `'tools/execute'` can optionally act as defense-in-depth or telemetry/post-dispatch verification.

### 4.2 Covered Mutation Tools (POSIX + Windows `win32`)

In `packages/bundle/base/cordis.patch.yml`, `dsh` registers filesystem mutation tools unconditionally and selects the shell tool by host OS:

| Tool Name | Package & Registration | Condition | Primary Source Anchor |
|---|---|---|---|
| `edit` | `@deepseek-ai/dsh-tool-fs` | Always when `config.edit !== false` | `.reference/deepseek-harness/packages/fs/tool-fs/src/index.ts:L112`, `edit.ts:L78-80` |
| `write` | `@deepseek-ai/dsh-tool-fs` | Always when `config.write !== false` | `.reference/deepseek-harness/packages/fs/tool-fs/src/index.ts:L111`, `write.ts:L65-67` |
| `apply_patch` | `@deepseek-ai/dsh-tool-fs` | Always when `applyPatch ?? edit` | `.reference/deepseek-harness/packages/fs/tool-fs/src/index.ts:L70-72,L113`, `apply-patch.ts:L20-22` |
| `bash` | `@deepseek-ai/dsh-tool-bash` | `disabled: !!js process.platform === 'win32'` (Linux/macOS) | `.reference/deepseek-harness/packages/bundle/base/cordis.patch.yml:L321-323`, `tool-bash/src/index.ts:L478,L642-655` |
| `pwsh` | `@deepseek-ai/dsh-tool-pwsh` | `disabled: !!js process.platform !== 'win32'` (**Windows `win32`**) | `.reference/deepseek-harness/packages/bundle/base/cordis.patch.yml:L325-327`, `tool-pwsh/src/index.ts:L415,L624-637` |

Both `bash` and `pwsh` take `arguments.command: string` (`.reference/deepseek-harness/packages/shell/tool-bash/src/index.ts:L61,L487`, `.reference/deepseek-harness/packages/shell/tool-pwsh/src/index.ts:L69,L425`).

### 4.3 Policy Enforcement Matrix (`review` vs `lock_file_edit`)

The bridge evaluates active scene (`X-Workflow-Scene`) and gateway-returned policy (`X-Harness-Policy`) inside `'tools/pre-execute'`:

1. **Direct file mutation tools (`edit`, `write`, `apply_patch`)**:
   - **Denied** whenever `policy === 'lock_file_edit' || policy === 'suspend_thrashing'` OR `scene ∈ {'ask', 'tutor', 'review'}`.
   - Returns `{ kind: 'deny', reason: 'Physical read-only lock active (...): file mutation tool "<name>" is blocked', info: { name: 'GatewayPolicyLockError', code: 'GATEWAY_LOCK_DENIED' } }`.
2. **Shell tools (`bash` and `pwsh`) under `review` scene**:
   - Under `scene === 'review'`, the contract specifies **`edit: deny` and `shell: deny`**: **all** `bash` and `pwsh` invocations are denied unconditionally (even read-only shell commands), returning `{ kind: 'deny', reason: '...', info: { name: 'GatewayPolicyLockError', code: 'GATEWAY_LOCK_DENIED' } }`.
3. **Shell tools (`bash` and `pwsh`) under `lock_file_edit` (`ask` / `tutor`)**:
   - Read-only inspection commands (e.g., `git status`, `git diff`, `ls`, `cat`, `Get-ChildItem`, `Get-Content`) are allowed by delegating to `next()`.
   - Mutating commands/operators must be **denied fail-closed** across both POSIX (`bash`) and PowerShell (`pwsh`):
     - **Redirections & tee (both `bash` and `pwsh`)**: `>`, `>>`, `1>`, `2>`, `*>` (PowerShell stream redirection), `tee` / `Tee-Object`.
     - **POSIX mutating commands (`bash`)**: `rm`, `mv`, `cp`, `touch`, `mkdir`, `rmdir`, `chmod`, `chown`, `ln`, `truncate`, `dd`, `install`, `sed -i`, `perl -i`, `python -c` / `node -e` file writes, `git add|commit|checkout|reset|clean|rebase|merge|cherry-pick|apply|am|push|stash drop`, `npm|pnpm|yarn|cargo install|add|remove`, `curl -o|-O`, `wget -O`, `tar -x`, `unzip`.
     - **PowerShell mutating cmdlets/aliases (`pwsh`, case-insensitive)**: `Set-Content` (`sc`), `Out-File`, `Add-Content` (`ac`), `Remove-Item` (`rm`, `del`, `erase`, `ri`, `rd`), `Move-Item` (`mv`, `move`, `mi`), `Copy-Item` (`cp`, `copy`, `ci`), `New-Item` (`ni`, `md`, `mkdir`), `Clear-Content` (`clc`), `Rename-Item` (`ren`, `rni`), `Tee-Object` (`tee`), `[System.IO.File]::Write*` / `::Append*` / `::Delete*`, `git <mutating-subcommand>`, and `cmd /c` / `powershell -Command` nested invocations.
   - **Strictness note**: Fail-closed normalization should inspect chained pipelines/subshells (`;`, `&&`, `||`, `|`, `$()`, backticks) so a read-only prefix like `git status && rm -rf src` is caught and denied.

---

## 5. `mcp-manager` Registration & `$DSH_HOME/cordis.patch.yml` Plugin Loading

### 5.1 Local Plugin Loading via Filesystem Path / `file://` URL

- `dsh` loads `$DSH_HOME/cordis.patch.yml` (`homePatchPath()`) after bundle layers and after the profile's own `cordis.patch.yml` (`.reference/deepseek-harness/apps/cli/src/profile-boot.ts:L72-74,L211-216`, `.reference/deepseek-harness/packages/boot/app-boot/src/profile-context.ts:L98-103`).
- `loadOptionalPatches()` parses `$DSH_HOME/cordis.patch.yml` as a **top-level YAML array** of Cordis `PatchOptions` entries and calls `anchorInsertedPluginNames()`, which converts any `insert` item whose `name` is an absolute path (`isAbsolute(entry.name)`) or relative path (`./`, `../`) into a `file://` URL via `pathToFileURL(resolve(base, entry.name)).href` (`.reference/deepseek-harness/packages/boot/app-boot/src/index.ts:L535-544,L566-576`, `.reference/deepseek-harness/packages/boot/app-boot/tests/user-patches.spec.ts:L67-127`).
- Compatibility preflight (`prepareProfilePatches` / `manifestOf`) also recognizes `isAbsolute`, relative paths, and `file:` URLs, walking up to `package.json` cleanly without failing on local unlisted plugins (`.reference/deepseek-harness/packages/boot/app-boot/src/compatibility-preflight.ts:L29-61`).
- **Important failure mode**: An absent `$DSH_HOME/cordis.patch.yml` returns `undefined` (no layer), whereas a **malformed or non-array** file throws `StartupError` at boot (`.reference/deepseek-harness/packages/boot/app-boot/src/index.ts:L528-530,L599-605`, `tests/user-patches.spec.ts:L129-154`). Therefore `gw attach --apply` must:
  1. Parse existing `$DSH_HOME/cordis.patch.yml` (or initialize `[]` if absent),
  2. Upsert the bridge plugin entry (`id: gateway-bridge`, `name: <resolved file:// URL or absolute path to companion/dsh-plugin-gateway-bridge/dist/index.js>`) and the standalone `@deepseek-ai/dsh-llm-pi-ai/provider` entry (`id: llm-pi-ai-gateway`) inside an `insert` patch without deleting unrelated user patch entries, and
  3. Write atomically via temp-file + rename.

### 5.2 MCP Server Registration (`streamable-http` & `gw mcp-stdio`)

`McpServerManager` (`@deepseek-ai/dsh-mcp-manager`) supports two transport modes validated by `ServerEntrySchema` and `validateEntries()`, and exposes `createTransport()` via `@deepseek-ai/dsh-mcp-client` (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/entry.ts:L19-77`, `.reference/deepseek-harness/packages/mcp/mcp-manager/src/index.ts:L569-645`, `.reference/deepseek-harness/packages/mcp/mcp-client/src/transport.ts:L33-49`):

1. **Primary (`streamable-http`)**:
   - Config shape: `{ transport: 'streamable-http', url: 'http://127.0.0.1:8787/mcp' }` (optional `headers`, `toolLoading: 'eager' | 'on-demand'`, `startupTimeoutMs: 30000`).
   - Validation rejects stdio fields (`command`, `args`, `env`, `cwd`) on `streamable-http` entries (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/index.ts:L591-606`).
2. **Fallback (`stdio` via `gw mcp-stdio`)**:
   - Config shape: `{ transport: 'stdio', command: '<resolved path to gw>', args: ['mcp-stdio', '--url', 'http://127.0.0.1:8787/mcp'] }`.
   - Validation rejects HTTP fields (`url`, `headers`) on `stdio` entries (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/index.ts:L581-590`).
   - Note: `dsh-mcp-client`'s `buildChildEnv()` scrubs `DSH_*` and credential-shaped variables from the parent environment before spawning `StdioClientTransport` (`.reference/deepseek-harness/packages/mcp/mcp-client/src/transport.ts:L21-23,L36-41`).

#### Non-Clobbering Registration Options

Because targeting `id: mcp-manager` with `config: { servers: { ... } }` in `cordis.patch.yml` **replaces the entire `servers` dictionary** (`.reference/deepseek-harness/packages/mcp/mcp-manager/README.md:L52`), there are two non-clobbering mechanisms (note also that `mcp-manager` is mounted in `sdk-app` and `web-app` bundles, `.reference/deepseek-harness/packages/bundle/sdk-app/cordis.patch.yml:L134-136`, `.reference/deepseek-harness/packages/bundle/web-app/cordis.patch.yml:L174-176`, though absent from bare `base`):

1. **Programmatic plugin registration (`ctx.mcpManager.register(...)`)** (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/index.ts:L169-186`):
   - `dsh-plugin-gateway-bridge` calls `ctx.inject(['mcpManager'], (mcpCtx) => { mcpCtx.mcpManager.register('gateway', { transport: 'streamable-http', url: gatewayMcpUrl }) })`.
   - Using optional `ctx.inject(['mcpManager'], ...)` ensures the bridge still loads in minimal compositions that omit `mcp-manager`, while automatically registering `'gateway'` for the plugin's lifetime whenever `mcp-manager` is active (unmounting cleanly on plugin disposal via `ctx.effect`).
   - `register()` explicitly preserves all configured `config.servers` entries and rejects only if `'gateway'` is already configured or registered (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/index.ts:L173-175,L386-388`).
2. **Declarative patch registration (`@deepseek-ai/dsh-mcp-manager/server` row or read-merged `mcp-manager.servers`)**:
   - `@deepseek-ai/dsh-mcp-manager/server` registers a single server (`serverName: 'gateway'`, `transport: 'streamable-http'`, `url: 'http://127.0.0.1:8787/mcp'`) as its own row (`disabled` replaces `enabled`), never touching `mcp-manager.config.servers` (`.reference/deepseek-harness/packages/mcp/mcp-manager/src/server-row.ts:L19-47`, `.reference/deepseek-harness/packages/mcp/mcp-manager/README.md:L78-99`, `.reference/deepseek-harness/packages/mcp/mcp-manager/tests/fixtures/server-rows.patch.yml:L15-21`).
   - Alternatively, if `gw attach` edits an existing `id: mcp-manager` patch entry in `cordis.patch.yml`, it **must** read-modify-write `config.servers` so existing user server keys are preserved verbatim (and avoid creating a conflicting `'gateway'` entry simultaneously in both `cordis.patch.yml` and `ctx.mcpManager.register('gateway', ...)`).

---

## Summary of Resulting Bridge Design Constraints

| Component | Contract Constraint |
|---|---|
| `$DSH_HOME/cordis.patch.yml` | Top-level YAML array; insert `gateway-bridge` (resolved path / `file://` URL to `dist/index.js`) and `llm-pi-ai-gateway` (`@deepseek-ai/dsh-llm-pi-ai/provider`); never overwrite `llm-pi-ai.config.providers`. |
| `@deepseek-ai/dsh-llm-pi-ai/provider` | `provider: 'gateway'`, `api: 'openai-completions'`, `baseURL: 'http://127.0.0.1:8787/v1'`, non-empty `models`, `retryPolicy: { mode: 'normal', maxRetries: 0 }`, **no `apiKeyEnv`**. |
| `'llm-pi-ai/request-headers'` | Strictly synchronous waterfall; inject `X-Workflow-Run-Id`, `X-Workflow-Scene`, `X-Project-Classification`, `X-Worktree-Id`, `X-Local-Diagnostics` from in-memory cache; check `request.baseURL` / `request.provider`. |
| `globalThis.fetch` wrapper | Scoped strictly to `gatewayBaseURL` prefix; capture `X-Harness-Policy`, `X-Active-Tier`, `X-Route-Trust-Level`; return `Response` untouched; restore original `fetch` via `ctx.effect` disposer. |
| `'tools/pre-execute'` lock | Deny (`{ kind: 'deny', reason, info }`) `edit`, `write`, `apply_patch` on `lock_file_edit` / `ask` / `tutor` / `review`; deny all `bash` & `pwsh` on `review`; deny mutating commands/cmdlets/redirections on `bash` & Windows `pwsh` under `lock_file_edit`. |
| MCP Gateway wiring | Prefer `ctx.inject(['mcpManager'], ...)` calling `register('gateway', { transport: 'streamable-http', url })` OR standalone `@deepseek-ai/dsh-mcp-manager/server` row (with `gw mcp-stdio` for stdio-only clients); never clobber `mcp-manager.servers`. |
