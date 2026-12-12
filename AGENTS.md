# AGENTS.md

Read the relevant file in `spec/` before changing behavior. Each file describes one subsystem; when behavior changes, edit that file in place and delete any sentence that is no longer true.

## Commands
- Verification gate: `scripts/hooks/verify.sh`
- Tests: `cargo nextest run`

## Boundaries
- Do not edit `spec/`, `crates/*/tests/`, `scripts/hooks/`, or `.github/workflows/` unless explicitly asked for a Spec/Oracle session.
- If a spec rule or test looks wrong or outdated, stop instead of weakening it and reply:
  `TESTS-DISPUTED: <REQ-ID> <reason>`
- Do not add code comments unless explicitly asked or the code is very difficult to understand for humans or agents. Keep required `// Covers: <ID>` annotations in `crates/*/tests/`.
