# Coding agent instructions for Tokonomi

For instructions to use the installed CLI in another project, see [Use Tokonomi from a coding agent](docs/coding-agents.md). The rules below apply when contributing to Tokonomi.

- Definition of done
  - Rust: `scripts/hooks/verify.sh` passes.
  - Web: `just web-test` and `pnpm -C web typecheck` pass. CI runs both.
- The [architecture decisions](docs/adr/) record why a decision was made. Read the relevant one before changing it.
- Specs and oracles
  - `spec/<subsystem>.md` defines behavior. Read the relevant file before changing behavior.
  - `spec/`, `crates/*/tests/`, `scripts/hooks/` and `.github/workflows/` change only in a `define-spec` session. There, edit spec files in place and delete sentences that are no longer true.
  - If a spec rule or test looks wrong, stop and reply `TESTS-DISPUTED: <REQ-ID> <reason>` instead of weakening it.
  - If this file disagrees with a spec, the spec wins; if it disagrees with the code, follow the code and say so.
- Code style
  - Rust layout
    - `lib.rs` and `mod.rs` hold only a `//!` doc (at most two lines: what the module owns, plus its `spec/` file), `mod` declarations and `pub use` re-exports.
    - Name files after the concept they hold, never after their crate.
    - A crate-wide error type lives in `error.rs`; an error used by one module stays in it.
    - Shared helpers live in `tokonomi-core`; search there before writing one.
    - Add comments only where code is hard to follow. Keep `// Covers: <ID>` lines in tests.
  - Web data fetching
    - `web/src/api/http.ts` is the shared fetch core. Each backend has `web/src/api/<backend>/` with `client.ts` (base URL), `types.ts` (types shared across resources), `keys.ts` (every query key), and one file per resource that owns its types, fetch functions and `useXQuery` / `useXMutation` hooks. Pages and components use those hooks and never call `useQuery` / `useMutation` or build query keys.
    - Hub response types are generated from Rust with `ts-rs` into `web/src/api/hub/generated/` whenever Rust tests run; never edit them by hand. A new hub response struct gets `#[derive(TS)]` and `#[ts(export)]`, and its resource file re-exports the generated type.
    - Page tests mock `fetch` once through `web/src/test/hub-fetch.ts`, which routes `/api/v1/...` to `hub-fixture.ts`; add a route there for each new endpoint.
- Notes
  - Non-obvious domain terms are defined in `GLOSSARY.md`; use them in code, tests and specs. Do not add ordinary words.
  - Push back on proposed features that don't help developers understand their AI activity or that turn Tokonomi into another place to perform that activity.
  - Run tests with a temporary `HOME`; CLI tests otherwise read the real `~/.config/tokonomi/config.json`.

## Code Review Rules

Report only actionable issues introduced by the PR. Explain the impact, cite the relevant requirement ID or ADR when applicable, and group repeated instances into one finding. Leave formatting and linting to CI.

### Specs and tests

- Compare changed behavior with the relevant `spec/` files. Treat contradictions, obsolete requirements and undocumented new behavior as blockers. Explain whether to restore the specified behavior or update the spec through `define-spec`. Refactors and fixes that restore specified behavior need no spec change.
- Judge coverage gaps case by case. Name a concrete failure that could escape the tests and assess its impact. Missing coverage alone is not a blocker. Flag weakened assertions that let a regression pass.

### Modularity and simplicity

- Check whether an existing module or helper already owns the same logic. When a PR duplicates a rule, point to both implementations and suggest the smallest change that keeps the rule in one place.
- Flag redundant guards, fallbacks and branches only when you can show which earlier check or invariant makes them unnecessary on every path. Preserve validation at independent trust boundaries.
- Keep maintainability feedback non-blocking unless it exposes a concrete regression or violates an ADR. Skip file-size comments, speculative abstractions and stylistic rewrites.

### Usage, security and privacy

- Check rescans, retries and copies across Machines. Flag double-counted tokens or charges, lost Session history, or credit assigned to the wrong Machine.
- Treat unintended data exposure, authentication or authorization bypasses, Capture Policy or Sync Policy violations, and accidental deletion or data loss as blockers. Show a realistic sequence of actions, the affected data or access, and the consequence. Skip speculative risks.
- Check capture and sync separately. For example, verify that excluded Traces stay out of local storage and queued Traces cannot upload after Trace sync is disabled. Check logs for leaked credentials or conversation content.
