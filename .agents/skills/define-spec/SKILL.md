---
name: define-spec
description: Author and refine EARS requirements in spec/*.md and write failing test oracles in crates/*/tests/. Use when explicitly invoked to specify a feature, update requirements, or create test oracles without writing production implementation.
disable-model-invocation: true
---

# Define Spec & Test Oracles

Define behavior and locked test oracles before any production code is written.

## Hard Boundaries
- **Allowed edits:** `spec/`, `GLOSSARY.md`, `docs/adr/`, `crates/*/tests/` (tests and redacted golden fixtures), and minimal public type/function stubs (`todo!()`) in `crates/*/src/` required for tests to compile.
- **Forbidden:** Do **not** implement production logic inside `crates/*/src/`.

## Workflow

1. **Ground, then grill (no `spec/` edits yet):**
   - **Ground first.** Read `docs/context.md`, `GLOSSARY.md`, `docs/adr/`, the relevant `spec/*.md` files, and the public API and tests of the crates the feature touches.
   - **Grill relentlessly.** Interview the user about every aspect of the feature until you reach a shared understanding. Map it as a design tree and walk down each branch, resolving dependencies between decisions one by one: never ask a question whose answer depends on a decision that is still open.
   - **One question at a time.** Ask a single question, then stop and wait for the answer before asking the next. Each answer can reshape the next question.
   - **Always recommend.** Format each question as `❓ **Q<n>** - **<title>**: <body>`, then `➡️ <recommended answer>` on its own line. Word each question so "yes" accepts the recommendation.
   - **Explore, don't ask.** Facts are your job: if the code, tests, or docs can answer a question, explore them instead of asking (dispatch a sub-agent for wide searches). Only decisions go to the user.
   - **Probe every behavior.** For each one, cover trigger (`When`), state (`While`), config (`Where`), failure (`If ... then`), and bounds, so every rule gets its unwanted-behavior counterpart.
   - **Domain language.** Follow [domain.md](domain.md) throughout the session.
   - **Done** when no open questions remain and the user confirms shared understanding.

2. **Edit the subsystem spec in `spec/`:**
   - Each file in `spec/` covers one subsystem (`collection`, `store`, `config`, `agent`, `hub`, `web`). Put new rules in the file that owns the behavior and edit existing rules in place. Never add a file that amends another file; delete any sentence the change makes untrue.
   - Add or refine EARS requirements (`R-<AREA>-<N>`) and universal invariants (`INV-<N>`), using a `GLOSSARY.md` term when the glossary defines one. Do not add an entry for an ordinary word.
   - Use the 5 EARS patterns (`The`, `When`, `While`, `Where`, `If ... then`, always with `shall`) and tag every rule with `[golden|proptest|differential|negative|lint]`. If unsure about EARS syntax, forbidden weasel words, or formatting, read [ears.md](ears.md).
   - Do not duplicate Rust structs in `spec/`; bind rules to public boundaries only.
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
