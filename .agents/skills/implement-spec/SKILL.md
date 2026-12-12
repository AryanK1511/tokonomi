---
name: implement-spec
description: Implement production code in crates/*/src/ to satisfy spec/*.md requirements and failing tests until the verification gate passes. Use when explicitly invoked to build or fix implementation code without modifying specs or test oracles.
disable-model-invocation: true
---

# Implement Spec

Implement the smallest clean production change in `crates/*/src/` that satisfies `spec/*.md` and makes the existing test oracles pass.

## Hard Boundaries

- **Allowed edits:** `crates/*/src/` and `Cargo.toml` / `Cargo.lock` only as needed for implementation.
- **Forbidden:** Do **not** edit `spec/`, `crates/*/tests/`, `scripts/hooks/`, `.github/workflows/`, `.agents/`, or `.claude/`.

## Dispute Escape Hatch

If a spec rule or test appears wrong, contradictory, or outdated, do **not** weaken assertions, bypass checks, or hack around it. Stop immediately and reply:

```text
TESTS-DISPUTED: <REQ-ID> <concise reason>
```

## Workflow

1. **Read the contract:** Inspect the relevant `spec/*.md` files and the failing tests in `crates/*/tests/`.
2. **Implement:** Write production code in `crates/*/src/` adhering to workspace lints and Non-Goals in `spec/collection.md`.
3. **Verify:** Run `scripts/hooks/verify.sh` (or `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo nextest run` if the verification script is not yet present).
4. **Iterate:** Fix all failures and warnings until the gate exits `0`, or halt with `TESTS-DISPUTED`.
