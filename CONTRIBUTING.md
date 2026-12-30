# Contributing to Agentic AI Gateway

Contributions from both human developers and autonomous AI coding agents (Claude Code, Codex, Antigravity, DSH, Pi, Cursor, etc.) are welcome.

## Start Here

1. Read [`AGENTS.md`](./AGENTS.md) for architecture boundaries and governance invariants.
2. Read [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) for module design, error handling (`no unwrap/expect/panic` in production Rust), and security rules.
3. Check [`GLOSSARY.md`](./GLOSSARY.md) and [`docs/architecture/README.md`](./docs/architecture/README.md) before changing public contracts.

> **Note for external contributors & free-range agents:** `AGENTS.md` references internal workflow skills (`wayfinder`, `implement-spec`, `code-review`, etc.). You do **not** need those private skills to contribute — standard focused PRs passing `./scripts/check.sh` (or `./scripts/check.ps1`) are welcome.

## Verification Gates

Run the parity checks before opening a PR:

```bash
# Governance, relative links, ADR sync, secret scan, code anchors, flywheel self-test
bash ./scripts/check.sh --only-governance

# Rust workspace (fmt, clippy -D warnings, tests)
bash ./scripts/check.sh --only-rust

# TypeScript companion bridge + Svelte web console
bash ./scripts/check.sh --only-node
```

On Windows PowerShell, use `./scripts/check.ps1` with the same flags.

## Rules That Always Apply

- Keep `unsafe_code = "forbid"` in Rust and zero plaintext credentials anywhere in code, logs, fixtures, or commits.
- When you modify a subsystem's public contract, update its matching file under `docs/architecture/` in the same commit (`code-anchor` markers are verified by `scripts/check.sh`).
- If a change introduces a hard-to-reverse architectural trade-off, add an ADR in `docs/adr/NNNN-<slug>.md` and link it from `docs/adr/README.md`.
- Keep PRs scoped to one cohesive improvement and paste the exact check commands + outputs you ran.
- Keep `scripts/*.ps1` pure 7-bit ASCII (no BOM-less UTF-8 non-ASCII characters).
- Never claim a live-provider or browser check passed if you did not run it in your environment.
