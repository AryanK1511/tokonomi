# Coding agent instructions for Tokonomi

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

Report regressions introduced by the PR. Give a concrete scenario and its impact, and cite the relevant requirement ID when applicable. Leave formatting and linting to CI.

- Check rescans, retries and copies across Machines. Flag double-counted tokens or charges, lost Session history, or credit assigned to the wrong Machine.
- Check Capture Policy and Sync Policy separately. Flag excluded Traces captured locally, queued Traces sent after sync is disabled, or credentials and conversation content exposed in logs.
- Flag changes that weaken a test while its requirement still applies. Describe the broken behavior that would now pass.
