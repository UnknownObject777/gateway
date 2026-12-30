# Changelog

All notable changes to **Ratatoskr** are documented in this file.

## [0.1.0] - 2026-12-30

Initial public open-source release completing Milestones M0–M3 and M2.5 (bilingual `en` / `zh-CN` localization).

### Highlights

- **M0 — Foundation & Governance**: Rust (`Axum` + `Tokio`) workspace (`unsafe_code = "forbid"`), local CI-parity check scripts (`scripts/check.{sh,ps1}`), ADR archive, `GLOSSARY.md`, `CODING_STANDARDS.md`, and architecture debt ratchet.
- **M1 — Dual-Plane MVP & Zero-Plaintext Vault**:
  - `gw-core` & `gw-vault`: shared IR, middleware pipeline traits, OS keychain `vault://` resolution, and Aho-Corasick streaming secret redaction (`[GATEWAY_REDACTED_SECRET]`).
  - `gw-proxy`: stateless `/v1/chat/completions` SSE proxy with OpenAI/Anthropic/Gemini normalization and `verified_3rd` / `untrusted_relay` failover pools.
  - `gw-mcp` & `companion/dsh-plugin-gateway-bridge`: local MCP control plane and thin TypeScript bridge plugin.
  - `gw-cli`: single binary CLI (`gw serve`, `gw secret`, `gw attach`, `gw report`, `gw mcp-stdio`).
- **M2 — Capability-Adaptive Compiler, Thin Kanban & Runtime Guards**:
  - `gw-workflow`: SQLite-backed Thin Kanban (`cards`, leases, blocking asks) and 5 workflow scenes (`ask`, `tutor`, `refactor`, `review`, `migration`).
  - `gw-compiler`: static `(tier × scene)` Prefix Cache protection, `<system-reminder>` tail injection, and virtual tool lowering.
  - `gw-guards`: surgical log folding (`inspect_archived_log` / `GET /api/blobs/{blob_id}`) and thrashing detection with 3-step escalation.
- **M2.5 — Bilingual Localization (`en` / `zh-CN`)**:
  - `@gateway/ui` `*Labels` seam, `@gateway/console` dictionary + parity linter + topbar switcher, fallback HTML console, and `gw report --lang en|zh-CN`.
- **M3 — Dual-Tier Memory, Scavenger Bots, Enterprise Governance & Bench**:
  - `gw-memory`: `SQLite FTS5` + pure-Rust cosine rerank (and `Postgres pgvector` + `Redis` backend), blackboard, sleep-cycle worker, and classification sluice.
  - `gw-bots`: non-blocking event bus and 5 scavenger bots with human approval gates (`gw bot`).
  - `gw-enterprise`: Casbin RBAC/quotas, OIDC/SSO, reversible SSE pseudonymization, and OTLP/HTTP tracing.
  - `gw-bench`: `Agentic-Gateway-Bench` shadow replay and experiments A/B/C (`gw bench`).
- **Community & Agent-Friendly Onboarding**:
  - Rebranded repository to **Ratatoskr** (`UnknownObject777/ratatoskr`) under Apache-2.0.
  - Added bilingual `README.md` / `README.zh-CN.md`, `CONTRIBUTING.md`, GitHub PR/Issue templates, 5-track taxonomy, and 21 offline-verifiable `ready-for-agent` issues.
