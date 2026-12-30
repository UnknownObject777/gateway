# Agentic AI Gateway

Dual-plane Agentic AI Gateway (`Control Plane` MCP Server + `Compute Plane` stateless LLM Proxy API) paired with a local `Thin Harness` bridge (`dsh-plugin-gateway-bridge`).

## Engineering workflow (Matt lifecycle)

Every change in this repository runs through five mandatory gates (operational commands in [`docs/agents/workflow.md`](./docs/agents/workflow.md)):

1. **CI/CD before code, green before push**: Keep `.github/workflows/ci.yml`, `.github/workflows/cd.yml`, and the local parity scripts (`./scripts/check.ps1` or `bash ./scripts/check.sh`) wired and passing before adding or pushing application code. Install git hooks once per clone via `./scripts/install-hooks.ps1` or `bash ./scripts/install-hooks.sh`.
2. **Matt issue lifecycle & autonomous `ready-for-agent` pickup**: Route every requirement through Matt's pipeline (`wayfinder` / `grill-with-docs` → `to-spec` → `to-tickets` → `triage`). Claim unblocked, unassigned `ready-for-agent` leaf tickets immediately (`gh issue edit <n> --add-assignee @me`) and deliver parent specs and tickets via `implement-spec` (integration branch + isolated per-ticket worktree subagents running `tdd` + merger subagent).
3. **Iterative `code-review` & Browser E2E proof before controlled closure**: Run the two-axis `code-review` skill (`Standards` + `Spec` parallel subagents) on every commit and before pushing or closing tickets. Dispatch a fresh implementer subagent to resolve every finding and re-run `code-review` until **both axes report zero unresolved issues** and local `scripts/check` exits `0`. Before closing any leaf implementation ticket, execute real-browser E2E acceptance testing, post a GitHub-renderable `https://` screenshot comment, and close exclusively via `./scripts/close-issue.ps1 <n>` or `bash ./scripts/close-issue.sh <n>` (never bare `gh issue close`).
4. **Architecture debt ratchet (`5–10` commits & `≥ 2,000` LOC)**: Whenever `5–10` non-merge commits accumulate `≥ 2,000` lines of non-doc, non-lockfile code churn since `BASELINE_COMMIT` in [`docs/plans/architecture-debt-ledger.md`](./docs/plans/architecture-debt-ledger.md), pause feature ticket intake, run `improve-codebase-architecture` (`codebase-design` + `domain-modeling`), land the module deepening, and advance `BASELINE_COMMIT` in a dedicated ledger commit.
5. **Historical decision archival & bidirectional architecture sync**: Lock settled boundaries into [`docs/architecture/`](./docs/architecture/README.md) during `wayfinder` / `grill-with-docs`, and update `docs/architecture/<subsystem>.md` in the same commit whenever public contract surfaces change (verified by [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) §5 and `scripts/check`). Reconcile cross-subsystem overview docs during integration merges and Gate 4 reviews. Record an ADR in [`docs/adr/`](./docs/adr/README.md) (`NNNN-<slug>.md`) whenever a decision is simultaneously **hard to reverse, surprising without context, and the result of a real trade-off**; update [`GLOSSARY.md`](./GLOSSARY.md) inline whenever domain language sharpens.

## Documentation & context pointers

- **Docs taxonomy**: read [`docs/README.md`](./docs/README.md) when placing a new document or auditing repository knowledge layout.
- **Research archive**: read or file under [`docs/research/`](./docs/research/README.md) when investigating `.reference/*` clones (`cordis`, `deepseek-harness`, `litellm`, `sub2api`, `orca`, `emdash`, `llm-gateway`, `open-webui`), external protocols, or benchmarks.
- **Decision archive**: read [`docs/adr/`](./docs/adr/README.md) before modifying module seams, tech stack choices, storage/auth boundaries, UI design system rules, or workflow gates.
- **Milestone roadmap**: read [`docs/plans/roadmap-milestones.md`](./docs/plans/roadmap-milestones.md) when scoping `M0–M3` deliverables or slicing specs into tickets.
- **System architecture & contracts**: read [`docs/architecture/README.md`](./docs/architecture/README.md) for subsystem contract rules; read [`docs/architecture/architecture-blueprint.md`](./docs/architecture/architecture-blueprint.md) for three-tier topology, capability-adaptive compilation, Thin Kanban, or Scavenger Bots; read [`docs/architecture/engineering-spec.md`](./docs/architecture/engineering-spec.md) for subsystem boundaries, `Workflow Scene` modes, HTTP extension headers, multimodal routing, or `Credential Broker`; read [`docs/architecture/ui-design-system.md`](./docs/architecture/ui-design-system.md) when building Web UI or `@gateway/ui` components (diagram: [`docs/assets/architecture-overview.jpg`](./docs/assets/architecture-overview.jpg)).
- **Coding standards**: read [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) during `code-review` or when designing module interfaces, streaming middleware, and security boundaries.

## Agent skills

### Issue tracker

GitHub Issues in `UnknownObject777/gjallar-gw` via the `gh` CLI. See [`docs/agents/issue-tracker.md`](./docs/agents/issue-tracker.md).

### Triage labels

Default five-role vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See [`docs/agents/triage-labels.md`](./docs/agents/triage-labels.md).

### Domain docs

Single-context layout (`GLOSSARY.md` and `docs/adr/` at the repo root). See [`docs/agents/domain.md`](./docs/agents/domain.md).
