## Summary

<!-- Briefly describe what this PR implements or fixes and why. -->

Closes #

## Verification Commands & Output

Paste the exact verification commands you ran (do not claim a check passed if it was not executed in your environment):

```bash
bash ./scripts/check.sh --only-governance
bash ./scripts/check.sh --only-rust
# bash ./scripts/check.sh --only-node
```

## Contributor & Autonomous Agent Checklist

- [ ] Scope is focused on one cohesive vertical slice / issue.
- [ ] Zero plaintext API keys, tokens, private IPs, or personal paths in code, tests, fixtures, or commits.
- [ ] Rust production code obeys `unsafe_code = "forbid"` and avoids `unwrap()` / `expect()` / `panic!()`.
- [ ] All tests run offline with deterministic mocks/fixtures (zero paid API keys required).
- [ ] If a subsystem public contract changed, its matching doc under `docs/architecture/` was updated in the same commit.
- [ ] All modified `scripts/*.ps1` (if any) contain pure 7-bit ASCII only.
