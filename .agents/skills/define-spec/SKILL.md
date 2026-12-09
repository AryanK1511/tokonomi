---
name: define-spec
description: Author and refine EARS requirements in SPEC.md and write failing test oracles in crates/*/tests/. Use when explicitly invoked to specify a feature, update requirements, or create test oracles without writing production implementation.
disable-model-invocation: true
---

# Define Spec & Test Oracles

Define behavior and locked test oracles before any production code is written.

## Hard Boundaries
- **Allowed edits:** `SPEC.md`, `GLOSSARY.md`, `docs/adr/`, `crates/*/tests/` (tests and redacted golden fixtures), and minimal public type/function stubs (`todo!()`) in `crates/*/src/` required for tests to compile.
- **Forbidden:** Do **not** implement production logic inside `crates/*/src/`.

## Workflow

1. **Ground, then grill (no `SPEC.md` edits yet):**
   - First read `docs/context.md`, `GLOSSARY.md`, `docs/adr/`, `SPEC.md`, and the public API and tests of the crates the feature touches.
   - Map the feature as a design tree and work it in rounds. Each round asks every decision whose prerequisites are settled; a question that depends on an answer still open waits for a later round. Format each question as `❓ **Q<n>** - **<title>**: <body>`, then `➡️ <recommended answer>` on its own line. Word each question so "yes" accepts the recommendation.
   - Facts are your job: look them up (dispatch a sub-agent for wide searches) and never ask the user for them. Decisions are the user's: ask and wait.
   - For each behavior, probe trigger (`When`), state (`While`), config (`Where`), failure (`If ... then`), and bounds, so every rule gets its unwanted-behavior counterpart.
   - Domain language and decisions: follow [domain.md](domain.md) throughout the session.
   - Done when no open questions remain and the user confirms shared understanding.

2. **Draft `SPEC.md`:**
   - Add or refine EARS requirements (`R-<AREA>-<N>`) and universal invariants (`INV-<N>`), using `GLOSSARY.md` terms for every domain noun.
   - Use the 5 EARS patterns (`The`, `When`, `While`, `Where`, `If ... then`, always with `shall`) and tag every rule with `[golden|proptest|differential|negative|lint]`. If unsure about EARS syntax, forbidden weasel words, or formatting, read [ears.md](ears.md).
   - Do not duplicate Rust structs in `SPEC.md`; bind rules to public boundaries only.
   - Present the diff to the user and wait for approval before writing tests.

3. **Write failing oracles (`crates/*/tests/`):**
   - Add minimal public signatures with `todo!()` bodies in `crates/*/src/` if they do not exist yet.
   - Write golden fixture tests, `proptest` invariants, negative tests, or naive differential references in `crates/*/tests/`.
   - Cite covered requirement IDs directly in each test with `// Covers: R-XX-N` (or `// Covers: INV-N`).
   - Never recycle a deleted requirement ID for a different rule.

4. **Verify red state & links:**
   - Run `cargo nextest run` and confirm the new tests **compile and fail** against the `todo!()` stubs.
   - Run `scripts/hooks/check-spec-links.sh` (when present) to confirm zero untested requirements and zero dangling IDs.
   - Stop and hand off to the user to review and commit before starting an `implement-spec` session.
