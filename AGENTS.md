# Agentic AI Gateway

Dual-plane Agentic AI Gateway (`MCP Server` control/asset plane + `LLM Proxy API` stateless compute routing plane) paired with a thin local harness bridge (`dsh-plugin-gateway-bridge`).

## Architecture & specs

- **Architecture blueprint**: read `docs/architecture-blueprint.md` when designing system topology, capability-adaptive context compilation, thin Kanban state transitions, scavenger bots, or roadmap milestones.
- **Engineering spec**: read `docs/engineering-spec.md` when implementing subsystems, the five workflow scenes, `dsh` HTTP extension headers, multimodal/OCR routing, credential brokering, or directory scaffolding.
- **Architecture overview diagram**: `docs/assets/architecture-overview.jpg`.

## Agent skills

### Issue tracker

GitHub Issues in `UnknownObject777/gateway` via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout (`GLOSSARY.md` and `docs/adr/` at the repo root). See `docs/agents/domain.md`.
