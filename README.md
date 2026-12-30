# Agentic AI Gateway

Dual-plane Agentic AI Gateway written in Rust (`Axum` + `Tokio` single binary) paired with a thin `dsh` harness bridge and an embedded bilingual Svelte console (`zh-CN` / `en`).

It separates **Control Plane** (MCP Server, Kanban leases, skills, memory sluice, approvals) from **Compute Plane** (stateless streaming LLM proxy, secret redaction, capability-adaptive tool compilation, runtime guards, enterprise governance), so coding agents can work safely across verified and untrusted upstream tracks without leaking credentials or blowing up prompt cache.

![Agentic AI Gateway Architecture](./docs/assets/architecture-overview.jpg)

> **Status: M0–M3 & M2.5 (bilingual i18n) complete.** Built and tested heavily with autonomous coding agents. External contributors and free-range AI agents: start with [`AGENTS.md`](./AGENTS.md) and [`CONTRIBUTING.md`](./CONTRIBUTING.md).

## What It Ships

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

| Dark Mode (M3 Release) | Bilingual `zh-CN` Console |
| :---: | :---: |
| ![Dark Mode Console](./docs/assets/e2e/issue-27-m3-release-dark-e2e.png) | ![Chinese Console](./docs/assets/e2e/issue-31-i18n-console-zh.png) |

## Quickstart

### Prerequisites

- Rust toolchain (`cargo`, `rustfmt`, `clippy`)
- Node.js 20+ and `pnpm` (for `web/` and `companion/dsh-plugin-gateway-bridge/`)
- Python 3.10+ (for `scripts/flywheel_ingest.py --self-test`)

### Run Locally

```bash
git clone https://github.com/UnknownObject777/gateway.git
cd gateway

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

This repo is structured so autonomous coding agents can navigate and contribute safely without reading the whole tree:

- [`AGENTS.md`](./AGENTS.md) — Single source of truth (`CLAUDE.md` imports `@AGENTS.md`)
- [`CONTRIBUTING.md`](./CONTRIBUTING.md) — External contributor & free-range agent rules
- [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) — Security, error handling, and module-seam conventions
- [`GLOSSARY.md`](./GLOSSARY.md) — Ubiquitous domain terminology
- [`docs/README.md`](./docs/README.md) — Index for `research/`, `adr/`, `plans/`, `architecture/`, `agents/`, and `assets/`
- [`docs/plans/roadmap-milestones.md`](./docs/plans/roadmap-milestones.md) — Full M0–M3 + M2.5 delivery history
- [`docs/plans/architecture-debt-ledger.md`](./docs/plans/architecture-debt-ledger.md) — Automated refactoring ratchet (`BASELINE_COMMIT`)

## Good Areas for Open Contributions

- **Multi-host adapters & thin harness bridges** — Beyond `dsh-plugin-gateway-bridge`, add thin bridges or MCP setup helpers for Claude Code, Codex, Antigravity, or Pi.
- **Additional upstream protocol fixtures** — Real-world streaming SSE edge cases (malformed chunks, thinking signatures, tool-call interleaving) in `crates/gw-proxy`.
- **Benchmarks & replay corpora** — Anonymized synthetic datasets and evaluation scenarios for `crates/gw-bench`.
- **Packaging & deployment** — Homebrew/AUR/Docker release automation, systemd/launchd templates, and headless smoke tests.

See open tasks in [GitHub Issues](https://github.com/UnknownObject777/gateway/issues).

## License

Licensed under the [Apache License 2.0](./LICENSE) (matching `Cargo.toml`).

---

## 中文简介

**Agentic AI Gateway** 是一个用 Rust（`Axum` + `Tokio`）编写的双平面 Agent 网关，单二进制交付，配套轻量 `dsh` 桥接插件和中英双语 Svelte 控制台（`zh-CN` / `en`）：

- **控制平面（`gw-mcp`）**：本地 MCP 服务、极薄看板（Thin Kanban）租约状态机、`SKILL.md` 索引、归档日志读取与密级记忆水闸。
- **算力平面（`gw-proxy`）**：无状态流式 LLM 代理、OpenAI/Anthropic/Gemini 无损协议归一化、`vault://` 零明文钥匙串解析与入站响应脱敏、面向模型能力的上下文编译器（护住 Prefix Cache）以及运行时护栏。
- **治理与评测（`gw-memory` / `gw-bots` / `gw-enterprise` / `gw-bench`）**：双层混合记忆、5 类后台拾荒 Bot（需人工审批）、Casbin 三维配额、OIDC/SSO、SSE 可逆假名化与 `Agentic-Gateway-Bench` 评测套件。

当前 M0–M3 与 M2.5（双语化）均已落地；欢迎人类开发者和各类编码 Agent 按 [`CONTRIBUTING.md`](./CONTRIBUTING.md) 与 `./scripts/check.sh` 参与贡献。
