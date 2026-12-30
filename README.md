<div align="center">

# Ratatoskr

**A dual-plane Agentic AI Gateway written in Rust (`Axum` + `Tokio`).**

Named after **Ratatoskr**, the swift squirrel messenger darting up and down Yggdrasil between realms — ferrying messages, tools, and memory safely between your coding agents and upstream LLMs.

[**English**](./README.md) · [**简体中文**](./README.zh-CN.md)

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](./LICENSE)
[![Release](https://img.shields.io/github/v/release/UnknownObject777/ratatoskr?include_prereleases&label=release)](https://github.com/UnknownObject777/ratatoskr/releases)
[![Open Tasks](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/ready-for-agent?label=ready-for-agent&color=0E8A16)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3Aready-for-agent)
[![Good First Issues](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/good%20first%20issue?label=good%20first%20issue&color=7057ff)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3A%22good+first+issue%22)
[![Help Wanted](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/help%20wanted?label=help%20wanted&color=008672)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3A%22help+wanted%22)

</div>

---

Ratatoskr separates the **Control Plane** (local MCP Server, Thin Kanban leases, `SKILL.md` index, memory sluice, approvals) from the **Compute Plane** (stateless streaming LLM proxy, OS-keychain secret resolution, streaming secret redaction, capability-adaptive tool compilation, runtime guards, and enterprise governance). Coding agents can work safely across verified and untrusted upstream tracks without leaking credentials or breaking prompt cache.

![Agentic AI Gateway Architecture](./docs/assets/architecture-overview.jpg)

> **Status: `v0.1.0` — M0–M3 & M2.5 (bilingual `en` / `zh-CN` i18n) complete.** Built and tested heavily with autonomous coding agents. External contributors and free-range AI agents: start with [`AGENTS.md`](./AGENTS.md) and [`CONTRIBUTING.md`](./CONTRIBUTING.md).

## Why Ratatoskr?

- **Single Rust Binary, Zero Runtime Bloat**: `Axum` + `Tokio` core (`unsafe_code = "forbid"`), embedded SQLite (`FTS5` + pure-Rust cosine rerank), and an embedded bilingual Svelte console (`zh-CN` / `en`).
- **Dual-Plane Safety**: Official coding CLIs keep their native subscription logins and only mount Ratatoskr's local MCP Control Plane; background harnesses route through the stateless Compute Plane proxy.
- **Zero-Plaintext Vault & Streaming Redaction**: Resolves `vault://` references from the OS keychain and scrubs leaked secrets in real time across SSE chunk boundaries (`[GATEWAY_REDACTED_SECRET]`).
- **Prefix-Cache Protection & Tool Lowering**: Keeps static `(tier × scene)` prefixes locked, appends dynamic memories/SOPs at the tail as `<system-reminder>`, and lowers virtual tools for smaller Flash models.
- **Agent-Friendly Open Source**: 41 structured vertical-slice issues across 5 tracks (including 5-minute non-Rust starter PRs!) — **zero paid API keys required**, all verifiable offline via `bash ./scripts/check.sh`.

## Phase 2 Vision (M4–M5): Bifrost-Class + Agentic-Native

We are building a **single Rust binary** combining production-grade gateway primitives with harness-aware agent governance (see the full [Phase 2 Blueprint](./docs/plans/phase2-bifrost-class-gateway-blueprint.md)):

- **Adaptive Load Balancing & Semantic Failover**: weighted multi-key pools + EWMA latency-aware routing ([#77](https://github.com/UnknownObject777/ratatoskr/issues/77)), cross-provider `FailureClass` ([#64](https://github.com/UnknownObject777/ratatoskr/issues/64)), and param compat gating ([#65](https://github.com/UnknownObject777/ratatoskr/issues/65)).
- **Dual-Layer Caching (Prefix + Semantic)**: static `(tier × scene)` prefix protection ([#57](https://github.com/UnknownObject777/ratatoskr/issues/57)) + classification-isolated semantic cache ([#78](https://github.com/UnknownObject777/ratatoskr/issues/78)) so `secret_L3` never leaks across tenants.
- **Centralized Auth & Hierarchical Budgets**: Scoped Virtual Keys ([#56](https://github.com/UnknownObject777/ratatoskr/issues/56)), `Org → Team → Key` soft alerts & hard caps ([#80](https://github.com/UnknownObject777/ratatoskr/issues/80)), HTTP hygiene ([#68](https://github.com/UnknownObject777/ratatoskr/issues/68)), and atomic Casbin/JWKS hot-reload ([#69](https://github.com/UnknownObject777/ratatoskr/issues/69)).
- **Federated MCP Gateway**: aggregate upstream HTTP/STDIO MCP servers under one centrally authenticated `/mcp` endpoint with `vault://` token injection and explicit empty-allowlist protection ([#79](https://github.com/UnknownObject777/ratatoskr/issues/79)), plus tool-poisoning defense ([#54](https://github.com/UnknownObject777/ratatoskr/issues/54)) and MCP Tasks ([#51](https://github.com/UnknownObject777/ratatoskr/issues/51)).
- **L0–L3 Gateway Telemetry**: streaming `TTFT`/`TPOT` ([#71](https://github.com/UnknownObject777/ratatoskr/issues/71)), decoupled W3C `traceparent` ([#72](https://github.com/UnknownObject777/ratatoskr/issues/72)), `limit - 1` overflow-capped `MetricDef` ([#73](https://github.com/UnknownObject777/ratatoskr/issues/73)), Prometheus `/metrics` ([#59](https://github.com/UnknownObject777/ratatoskr/issues/59)), and optional Linux Beyla/OBI sidecar coexistence ([#76](https://github.com/UnknownObject777/ratatoskr/issues/76)).

## Architecture & Crates

| Plane / Crate | Responsibility |
| :--- | :--- |
| `crates/gw-core` | Shared IR, streaming middleware traits, pricing catalog, and `PseudonymRuleKind` |
| `crates/gw-vault` | OS keychain `vault://` secret resolution + Aho-Corasick streaming secret redaction (`[GATEWAY_REDACTED_SECRET]`) |
| `crates/gw-proxy` | Stateless `/v1/chat/completions` SSE proxy, OpenAI/Anthropic/Gemini lossless normalization, failover pools (`verified_3rd` / `untrusted_relay`), fallback console |
| `crates/gw-mcp` | Local MCP server exposing health probes, `SKILL.md` index, Thin Kanban tools, archived log inspection, and memory sluice tools |
| `crates/gw-workflow` | SQLite-backed Thin Kanban (`cards`, leases, blocking asks) and 5 workflow scenes (`ask`, `tutor`, `refactor`, `review`, `migration`) |
| `crates/gw-compiler` | Capability-adaptive context compiler guarding Prefix Cache + virtual tool lowering for smaller models |
| `crates/gw-guards` | Log folding (`inspect_archived_log` / `GET /api/blobs/{blob_id}`) and thrashing detection with 3-step escalation |
| `crates/gw-memory` | Dual-tier hybrid memory (`SQLite FTS5` + pure-Rust cosine rerank, or `Postgres pgvector` + `Redis`), blackboard, sleep-cycle worker, classification sluice |
| `crates/gw-bots` | Non-blocking event bus & 5 scavenger bots (`Flywheel & Eval`, `SRE & FinOps`, `Skill-Smith`, `SecOps Auditor`, `Memory Gardener`) with human approval gates |
| `crates/gw-enterprise` | Casbin RBAC/quotas, OIDC/SSO, reversible SSE pseudonymization, and OTLP/HTTP tracing |
| `crates/gw-bench` | `Agentic-Gateway-Bench` shadow replay & experiments A/B/C (`gw bench`) |
| `crates/gw-cli` | Single binary CLI (`gw serve`, `gw secret`, `gw attach`, `gw report`, `gw bot`, `gw bench`) |
| `companion/dsh-plugin-gateway-bridge` | Lightweight TypeScript `dsh` bridge injecting `X-Workflow-*` headers and handling `X-Harness-Policy` |
| `web/packages/ui` & `web/apps/console` | Clean-room `@gateway/ui` design system (`base-0..1000` light/dark tokens) and 6-tab bilingual Svelte console |

## Console Previews

| Dark Mode (`v0.1.0`) | Bilingual `zh-CN` Console |
| :---: | :---: |
| ![Dark Mode Console](./docs/assets/e2e/issue-27-m3-release-dark-e2e.png) | ![Chinese Console](./docs/assets/e2e/issue-31-i18n-console-zh.png) |

## Quickstart

### Prerequisites

- Rust toolchain (`cargo`, `rustfmt`, `clippy`)
- Node.js 20+ and `pnpm` (for `web/` and `companion/dsh-plugin-gateway-bridge/`)
- Python 3.10+ (for `scripts/flywheel_ingest.py --self-test`)

### Run Locally

```bash
git clone https://github.com/UnknownObject777/ratatoskr.git
cd ratatoskr

# 1. Configure environment (never commit .env)
cp .env.example .env
# Or store keys in OS keychain:
# cargo run -p gw-cli -- secret set NVIDIA_API_KEY

# 2. Start the dual-plane gateway (default loopback: 127.0.0.1:8787)
cargo run -p gw-cli -- serve

# 3. Inspect bilingual CLI telemetry report
cargo run -p gw-cli -- report --lang en
```

### Verify Everything (Local & CI Parity)

```bash
# Governance, relative links, ADR sync, secret scan, debt ratchet, code anchors, flywheel self-test
bash ./scripts/check.sh --only-governance

# Rust workspace (fmt, clippy -D warnings, tests)
bash ./scripts/check.sh --only-rust

# TypeScript bridge + Svelte web console
bash ./scripts/check.sh --only-node
```

On Windows PowerShell, run `./scripts/check.ps1`.

## Agent-Friendly Repository Layout

This repo is structured so autonomous coding agents and new contributors can navigate and contribute safely without reading the whole tree:

- [`AGENTS.md`](./AGENTS.md) — Single source of truth (`CLAUDE.md` imports `@AGENTS.md`)
- [`CONTRIBUTING.md`](./CONTRIBUTING.md) — External contributor & free-range agent rules
- [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) — Security, error handling, and module-seam conventions
- [`GLOSSARY.md`](./GLOSSARY.md) — Ubiquitous domain terminology
- [`CHANGELOG.md`](./CHANGELOG.md) — Release history (`v0.1.0`)
- [`docs/README.md`](./docs/README.md) — Index for `research/`, `adr/`, `plans/`, `architecture/`, `agents/`, and `assets/`
- [`docs/plans/roadmap-milestones.md`](./docs/plans/roadmap-milestones.md) — Full M0–M3 + M2.5 delivery history
- [`docs/plans/architecture-debt-ledger.md`](./docs/plans/architecture-debt-ledger.md) — Automated refactoring ratchet (`BASELINE_COMMIT`)

## Open Tickets (Ready for Autonomous Agents)

Every ticket below is a self-contained vertical slice requiring **zero paid API keys** and verifiable offline via `bash ./scripts/check.sh`. New here? Start with a **5-minute non-Rust PR** ([#60](https://github.com/UnknownObject777/ratatoskr/issues/60) or [#61](https://github.com/UnknownObject777/ratatoskr/issues/61)), or see our [contributor growth roadmap](./docs/plans/contributor-growth-roadmap.md) and [ecosystem trends](./docs/research/2026-12-30-ecosystem-trends-and-agent-roadmap.md). Pick any unblocked ticket, comment to claim, and open a PR following [`CONTRIBUTING.md`](./CONTRIBUTING.md):

```bash
gh issue list --repo UnknownObject777/ratatoskr --state open --label "ready-for-agent"
```

### Track 1 — Multi-Protocol Compute, MCP 2026 & A2A (`track/protocols`)

| Issue | Scope | Labels | Status |
| :--- | :--- | :--- | :--- |
| [#48](https://github.com/UnknownObject777/ratatoskr/issues/48) | Anthropic Messages API (`POST /v1/messages`) ingress adapter & SSE translation | `help wanted`, `ready-for-agent` | Unblocked |
| [#49](https://github.com/UnknownObject777/ratatoskr/issues/49) | OpenAI Responses API (`POST /v1/responses`) compatibility shim & SSE mapper | `help wanted`, `ready-for-agent` | Unblocked |
| [#50](https://github.com/UnknownObject777/ratatoskr/issues/50) | A2A Agent Card discovery endpoint (`GET /.well-known/agent-card.json`) | `good first issue`, `ready-for-agent` | Unblocked |
| [#51](https://github.com/UnknownObject777/ratatoskr/issues/51) | MCP Tasks async job extension (`tasks_create`, `tasks_get`, `tasks_cancel`) | `help wanted`, `ready-for-agent` | Unblocked |
| [#60](https://github.com/UnknownObject777/ratatoskr/issues/60) | Community MCP Server Catalog (`community/mcp-library/`) + schema validator & issue form (no Rust needed!) | `good first issue`, `ready-for-agent` | Unblocked |
| [#64](https://github.com/UnknownObject777/ratatoskr/issues/64) | Semantic cross-provider `FailureClass` classifier for `TrackHealthRegistry` & failover | `help wanted`, `ready-for-agent` | Unblocked |
| [#72](https://github.com/UnknownObject777/ratatoskr/issues/72) | Decouple W3C `traceparent`/`tracestate` propagation across dual planes, bridge & `429` spans | `help wanted`, `ready-for-agent` | Unblocked |
| [#75](https://github.com/UnknownObject777/ratatoskr/issues/75) | Upgrade OTLP/HTTP export (typed attrs, `gen_ai.*`, `traceidratio`+`error_always`, `/v1/metrics`) | `help wanted`, `ready-for-agent` | Unblocked |
| [#77](https://github.com/UnknownObject777/ratatoskr/issues/77) | **[Phase-2]** Weighted multi-key & latency-aware adaptive load balancer for Compute Tracks | `help wanted`, `ready-for-agent` | Unblocked |
| [#79](https://github.com/UnknownObject777/ratatoskr/issues/79) | **[Phase-2]** Federated MCP Gateway aggregator (`vault://` auth injection & per-key tool scoping) | `help wanted`, `ready-for-agent` | Unblocked |

### Track 2 — Coding Agent Host Adapters (`track/adapters`)

| Issue | Scope | Labels | Status |
| :--- | :--- | :--- | :--- |
| [#41](https://github.com/UnknownObject777/ratatoskr/issues/41) | Claude Code MCP attach generator & non-destructive merge test | `help wanted`, `ready-for-agent` | Unblocked |
| [#42](https://github.com/UnknownObject777/ratatoskr/issues/42) | Codex CLI attach generator & non-destructive merge test | `help wanted`, `ready-for-agent` | Unblocked |
| [#43](https://github.com/UnknownObject777/ratatoskr/issues/43) | Antigravity (`agy`) MCP attach generator & smoke test | `help wanted`, `ready-for-agent` | Unblocked |
| [#52](https://github.com/UnknownObject777/ratatoskr/issues/52) | Gemini CLI MCP attach generator & non-destructive settings merge test | `good first issue`, `ready-for-agent` | Unblocked |
| [#53](https://github.com/UnknownObject777/ratatoskr/issues/53) | OpenCode & Cursor MCP attach generators with dry-run parity tests | `help wanted`, `ready-for-agent` | Unblocked |
| [#66](https://github.com/UnknownObject777/ratatoskr/issues/66) | Ephemeral `gw launch <host>` wrapper (zero dotfile mutation) & `docs/agents/harness-sources.md` | `help wanted`, `ready-for-agent` | Unblocked |
| [#47](https://github.com/UnknownObject777/ratatoskr/issues/47) | Cross-host attach compatibility matrix & parity test | `ready-for-agent` | Blocked by `#41`, `#42`, `#43` |

### Track 3 — Agent Security, Guardrails & Zero-Trust Governance (`track/security`)

| Issue | Scope | Labels | Status |
| :--- | :--- | :--- | :--- |
| [#54](https://github.com/UnknownObject777/ratatoskr/issues/54) | MCP tool-poisoning & indirect prompt-injection scanner middleware | `help wanted`, `ready-for-agent` | Unblocked |
| [#55](https://github.com/UnknownObject777/ratatoskr/issues/55) | Zero Data Retention (ZDR) policy headers & untrusted-relay egress guard | `good first issue`, `ready-for-agent` | Unblocked |
| [#56](https://github.com/UnknownObject777/ratatoskr/issues/56) | Scoped Gateway Virtual Keys (model allowlist, scene lock & daily budget cap) | `help wanted`, `ready-for-agent` | Unblocked |
| [#68](https://github.com/UnknownObject777/ratatoskr/issues/68) | Inbound HTTP hygiene middleware (duplicate headers, `trusted_proxies`, limits & `nosniff`) | `help wanted`, `ready-for-agent` | Unblocked |
| [#69](https://github.com/UnknownObject777/ratatoskr/issues/69) | Coalescing atomic validate-before-swap hot-reload for Casbin policy & local JWKS | `help wanted`, `ready-for-agent` | Unblocked |
| [#76](https://github.com/UnknownObject777/ratatoskr/issues/76) | Percent-decoded query/header telemetry redaction & optional Linux Beyla/OBI sidecar pack | `good first issue`, `ready-for-agent` | Unblocked |
| [#80](https://github.com/UnknownObject777/ratatoskr/issues/80) | **[Phase-2]** Hierarchical `Org / Team / Key` budget policies with soft alerts & hard caps | `help wanted`, `ready-for-agent` | Blocked by `#56` |

### Track 4 — Prompt Caching & System-1 Adaptive Routing (`track/compiler-cache`)

| Issue | Scope | Labels | Status |
| :--- | :--- | :--- | :--- |
| [#57](https://github.com/UnknownObject777/ratatoskr/issues/57) | Explicit Prompt Cache breakpoint planner (`cache_control` & `X-Prefix-Cache-Key`) | `good first issue`, `ready-for-agent` | Unblocked |
| [#58](https://github.com/UnknownObject777/ratatoskr/issues/58) | Pluggable System-1 prefill decision router hook with strict Fail-Open timeout | `help wanted`, `ready-for-agent` | Unblocked |
| [#65](https://github.com/UnknownObject777/ratatoskr/issues/65) | Capability-driven param compatibility gate (`X-Gateway-Dropped-Params`) backed by `ModelPricingCatalog` | `help wanted`, `ready-for-agent` | Unblocked |
| [#78](https://github.com/UnknownObject777/ratatoskr/issues/78) | **[Phase-2]** Classification-safe Semantic Cache (exact hash + cosine similarity via `gw-memory`) | `help wanted`, `ready-for-agent` | Unblocked |

### Track 5 — Evals, Observability, DX & Packaging (`track/eval-dx`)

| Issue | Scope | Labels | Status |
| :--- | :--- | :--- | :--- |
| [#39](https://github.com/UnknownObject777/ratatoskr/issues/39) | SSE malformed-chunk replay fixture suite for `gw-proxy` | `good first issue`, `ready-for-agent` | Unblocked |
| [#40](https://github.com/UnknownObject777/ratatoskr/issues/40) | Synthetic bilingual replay dataset & preset for `gw-bench` | `good first issue`, `ready-for-agent` | Unblocked |
| [#46](https://github.com/UnknownObject777/ratatoskr/issues/46) | `gw doctor` local diagnostics command (`--json`, `--lang en\|zh-CN`) | `good first issue`, `ready-for-agent` | Unblocked |
| [#59](https://github.com/UnknownObject777/ratatoskr/issues/59) | Prometheus `GET /metrics` exporter (latency, cache hits, redactions, track health) | `good first issue`, `ready-for-agent` | Unblocked |
| [#44](https://github.com/UnknownObject777/ratatoskr/issues/44) | Non-root multi-stage Docker build & loopback health smoke | `help wanted`, `ready-for-agent` | Unblocked |
| [#45](https://github.com/UnknownObject777/ratatoskr/issues/45) | `systemd --user` & `launchd` service templates with validation | `good first issue`, `ready-for-agent` | Unblocked |
| [#61](https://github.com/UnknownObject777/ratatoskr/issues/61) | Contributor onboarding kit: `.github/labeler.yml`, `docs/contributing/` guides & hook example | `good first issue`, `ready-for-agent` | Unblocked |
| [#62](https://github.com/UnknownObject777/ratatoskr/issues/62) | Loopback-only declarative `MockRule` offline responder & fault hook (`X-Gateway-Mocked`) | `good first issue`, `ready-for-agent` | Unblocked |
| [#63](https://github.com/UnknownObject777/ratatoskr/issues/63) | `gw validate` offline config & policy security linter with negative security fixtures | `good first issue`, `ready-for-agent` | Unblocked |
| [#67](https://github.com/UnknownObject777/ratatoskr/issues/67) | Controllable loopback MCP chaos server harness (`mcpchaos`) with `rmcp` self-check | `help wanted`, `ready-for-agent` | Unblocked |
| [#71](https://github.com/UnknownObject777/ratatoskr/issues/71) | Streaming `TTFT`, `TPOT/ITL` & `gw_overhead_us` timings in `TelemetryEvent` & `gw report` | `good first issue`, `ready-for-agent` | Unblocked |
| [#73](https://github.com/UnknownObject777/ratatoskr/issues/73) | Unified `MetricDef` registry, `limit - 1` `otel_metric_overflow` cap & `attributes.select` | `help wanted`, `ready-for-agent` | Unblocked |
| [#74](https://github.com/UnknownObject777/ratatoskr/issues/74) | Zero-backend `--trace-printer text\|json\|counter` & SQLite telemetry retention pruner | `good first issue`, `ready-for-agent` | Unblocked |

Browse all issues at [GitHub Issues](https://github.com/UnknownObject777/ratatoskr/issues) (live community arrival log: [#70](https://github.com/UnknownObject777/ratatoskr/issues/70)).

## Contributing

Human developers and autonomous coding agents (Claude Code, Codex, Antigravity, Gemini CLI, OpenCode, Cursor, OpenHands, etc.) are all welcome. See [`CONTRIBUTING.md`](./CONTRIBUTING.md) and [`.github/PULL_REQUEST_TEMPLATE.md`](./.github/PULL_REQUEST_TEMPLATE.md).

## License

Licensed under the [Apache License 2.0](./LICENSE) (matching `Cargo.toml`).
