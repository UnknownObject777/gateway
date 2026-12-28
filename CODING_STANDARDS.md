# Coding Standards (`CODING_STANDARDS.md`)

Reviewed by the `code-review` **Standards** subagent on every commit. Mechanical checks (formatting, compiler warnings, boundary linters, broken doc pointers) run in `./scripts/check.ps1` / `./scripts/check.sh` and CI; this document records the architectural and judgement rules verified through code review.

## 1. Deep modules & clean seams (`codebase-design`)

- **Small interface, deep implementation**: Expose each Rust crate under `crates/*` (`gw-core`, `gw-proxy`, `gw-mcp`, `gw-vault`, `gw-cli`, plus future `compiler`, `workflow`, `runtime_guards`, `memory`, `multimodal` crates) and each TypeScript package under `companion/*` and `web/packages/*` (such as `@gateway/ui`) through minimal root entry points. Keep internal state machines, parsers, SQL queries, focus traps, and protocol framers encapsulated inside private submodules (`lib/` or `internal/` / `src/internal/` in TypeScript, non-`pub` modules in Rust).
- **Test through the public interface**: Unit and integration tests exercise a module's public entry-point interface. Extract a seam and adapter only when at least two concrete adapters exist (e.g., `SQLite` vs `PostgreSQL`, OS Keychain vs in-memory test fake).
- **Pass dependencies explicitly**: Accept storage, clock, upstream HTTP transport, and secret-provider adapters at construction time so parallel tests run deterministically with isolated state.

## 2. Domain language & ADR fidelity

- **Exact `GLOSSARY.md` naming**: Identifiers, types, HTTP headers, MCP tool payloads, and tests must use the canonical terms defined in [`GLOSSARY.md`](./GLOSSARY.md) (`ADE`, `Thin Harness`, `Gateway Bridge`, `Control Plane`, `Compute Plane`, `Compute Track`, `Capability-Adaptive Compiler`, `Tool Lowering`, `Workflow Scene`, `Thin Kanban`, `Card Lease`, `Tool Output Folding`, `Spot Escalation`, `Blackboard`, `Classification Sluice`, `Credential Broker`, `Reversible Pseudonymization`, `Scavenger Bot`) and replace any synonym listed under `_Avoid_`.
- **Respect or explicitly supersede ADRs**: Changes must conform to all active records in [`docs/adr/`](./docs/adr/README.md). When a commit deliberately reverses an existing ADR, keep the superseded record permanently archived in `docs/adr/` and indexed in [`docs/adr/README.md`](./docs/adr/README.md) with `Status: Superseded by ADR-NNNN` at the top, and add the new `docs/adr/NNNN-<slug>.md` explaining the replacement trade-off in the same commit.

## 3. Gateway hot-path & streaming invariants

- **Non-blocking SSE hot path**: Streaming proxy middleware (`inbound_request` and `outbound_sse_stream`) processes frames incrementally with bounded sliding windows. Memory distillation, flight recording, FinOps metering, and `Scavenger Bot` triggers publish events asynchronously to a non-blocking ring buffer or channel so first-token (`TTFT`) and chunk delivery remain unblocked.
- **Prefix-cache preservation**: Keep `(model_tier × workflow_scene)` system prompts and tool declarations byte-identical at the prefix. Append dynamic memories, DICL examples, and spot-escalation hints exclusively via trailing `<system-reminder>` blocks on the latest user message.

## 4. Security, credentials & classification boundaries

- **Zero plaintext secrets**: Store only `vault://` credential references in `configs/` and pass inbound responses and logs through `Credential Broker` redaction (`[GATEWAY_REDACTED_SECRET]`). Tracked `.env.example` may contain `<PLACEHOLDER>` variable templates only (with real local `.env` files git-ignored); tests and fixtures must use synthetic dummy tokens that cannot be confused with live credentials.
- **Classification Sluice enforcement**: Every memory query, DICL injection, and `Compute Track` route selection must enforce `artifact_classification <= project_classification` AND `artifact_classification <= track_trust_level`. Outbound requests from `internal_L2` or `secret_L3` projects may route only to tracks whose `track_trust_level >= project_classification` (blocking `untrusted_relay` unless an explicit enterprise `Reversible Pseudonymization` policy permits the sanitized outbound prompt while still withholding higher-classification memory artifacts).
- **Safe `Tool Lowering` escaping**: Any virtual tool lowered into a `Thin Harness` `bash` command must validate and shell-escape every model-supplied argument before emitting the command frame.

## 5. Architecture contract synchronization (bidirectional doc-code fidelity)

- **Same-commit contract feedback**: Whenever a commit adds, modifies, or removes a **contract surface**—(a) module root public entry points, Traits, or Interfaces (Seams), (b) wire protocols (`X-Workflow-*` / `X-Harness-*` HTTP headers, SSE framing, MCP tool JSON schemas, `vault://` URI syntax), (c) persistent storage schemas or `Workflow Scene` / `Thin Kanban` state transitions, or (d) `configs/` schema—update the owning subsystem spec under [`docs/architecture/`](./docs/architecture/README.md) in the same commit (and add a [`docs/adr/`](./docs/adr/README.md) record when all three ADR criteria hold).
- **Boundaries only in architecture specs**: Restrict `docs/architecture/*.md` to module seams, invariants, wire formats, storage schemas, and state machines; leave private helpers, internal structs, and line-level algorithms in source code.
- **Fix accidental divergence in code**: When `code-review` finds divergence between code and `docs/architecture/`, treat unintended deviation as a code defect and fix the implementation; update `docs/architecture/` only when the boundary change is deliberate, justified, and consistent with active ADRs.
- **Verifiable code anchors**: Bind subsystem specs to live code and config paths using `./` or `../` relative Markdown links or `<!-- code-anchor: path/to/target -->` markers so `./scripts/check.ps1` and `./scripts/check.sh` fail deterministically if referenced targets move without a doc update.
