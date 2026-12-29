---
name: cli-dashboard-parity
description: Audit and restore read-only feature parity between the Tokonomi web dashboard (Hub API) and the `tokonomi query` CLI plus shared `tokonomi-client` crate. Use whenever dashboard views, Hub API endpoints, filters, or response DTOs change so the CLI stays in lockstep.
---

# Maintain CLI–Dashboard Feature Parity

Keep `tokonomi-client` and `tokonomi query` in full read-only feature parity with the Tokonomi dashboard whenever Hub read endpoints, activity filters, attribution dimensions, or response DTOs evolve.

## Scope & Guardrails

- **In scope:** Read-only reporting, exploration, status, and Trace search/retrieval exposed to the dashboard (`GET /api/v1/*`).
- **Out of scope (never add to `tokonomi-client` or `tokonomi query`):** Administrative mutations, config edits (`GET/PUT /api/v1/config`), local integration settings (`GET/PUT /api/v1/integrations/{id}`), enrollment/revocation, Trace deletion, account/Browser Session management, SSE streaming, arbitrary HTTP requests, arbitrary SQL, local SQLite access, or local log scanning.
- **ADR 0003:** Keep `crates/client` synchronous (no `tokio`, `axum`, `diesel`, or `tokonomi-store`). Verify `cargo check -p tokonomi-cli --no-default-features`.
- **Trace boundary:** Any new transcript/Trace route or field MUST require `QueryTokenScope::AnalyticsTraces`. `analytics`-only tokens must remain metadata-only (`403` on Trace endpoints; zero transcript snippets/locators in session search).

## Current Parity Matrix

| Dashboard view / Hub route | Required scope | `HubQueryClient` method | `tokonomi query` command |
| --- | --- | --- | --- |
| Overview (`GET /api/v1/overview`) | `analytics` | `overview(&ActivityFilter)` | `tokonomi query overview` |
| Billing / Pricing (from `GET /api/v1/overview`) | `analytics` | `billing(&ActivityFilter)` | `tokonomi query billing` |
| Analytics (`GET /api/v1/attribution?by=...`) | `analytics` | `attribution(AttributionDim, &ActivityFilter)` | `tokonomi query usage --by <dim>` |
| Projects (`GET /api/v1/attribution?by=project`) | `analytics` | `attribution(AttributionDim::Project, &ActivityFilter)` | `tokonomi query projects [--search <text>]` |
| Sessions (`GET /api/v1/sessions`) | `analytics` (metadata-only `q`) / `analytics+traces` (full `q`) | `sessions(&SessionsFilter)` | `tokonomi query sessions` |
| Session detail (`GET /api/v1/sessions/{m}/{s}`) | `analytics` | `session_detail(m, s, tool)` | `tokonomi query session <m> <s>` |
| Machines (`GET /api/v1/machines`) | `analytics` | `machines(&ActivityFilter)` | `tokonomi query machines` |
| Subscriptions (`GET /api/v1/plan-usage`) | `analytics` | `subscriptions()` | `tokonomi query subscriptions` |
| Progress (`GET /api/v1/progress`) | `analytics` | `progress()` | `tokonomi query progress` |
| Integrations (`GET /api/v1/integrations`) | `analytics` | `integrations()` | `tokonomi query integrations` |
| Trace search (`GET /api/v1/traces/search`) | `analytics+traces` | `search_traces(&SessionsFilter)` | `tokonomi query traces --search <text>` |
| Trace transcript (`GET /api/v1/traces/sessions/{m}/{s}`) | `analytics+traces` | `trace_session(m, s, tool)` | `tokonomi query traces <m> <s>` |

## Audit & Sync Workflow

1. **Inventory drift across all five layers:**
   - **Hub routes & auth:** Inspect `crates/hub/src/routes.rs` and `query_route_scope()` in `crates/hub/src/browser.rs`. List every `GET /api/v1/*` route added or modified since the last parity check and classify it as `analytics`, `analytics+traces`, or admin/excluded.
   - **Query parameters & filters:** Diff `crates/hub/src/api/activity.rs`, `crates/hub/src/api/attribution.rs`, and `crates/hub/src/api/sessions.rs` (plus `web/src/api/hub/types.ts` and `web/src/api/hub/*.ts`) against `crates/client/src/filters.rs` and `crates/cli/src/commands/query/args.rs`.
   - **Response DTOs:** Diff every `#[derive(Serialize, TS)]` struct in `crates/hub/src/api/*.rs` (and `web/src/api/hub/generated/*.ts`) against `crates/client/src/types.rs`. Verify field names, optionality, integer units (`*_nanodollars`, `*_us`, `*_ms`, `share_bps`, `TokenCounts`), and unavailable markers (`null` vs `"0"`).
   - **Client methods:** Check `crates/client/src/hub.rs` has a typed read-only method for each supported read endpoint so `tokonomi query` and future `tokonomi mcp` stay in sync.
   - **CLI surface & help:** Check `crates/cli/src/commands/query/{args.rs,run.rs,output.rs}` and `command_help` in `crates/cli/src/cli.rs`. Ensure list endpoints bound output via `--limit` / `--offset` with explicit truncation flags (`truncated`, `total*`, `returned*`), preserve identifiers for follow-up queries, and keep all diagnostics off JSON `stdout`.

2. **Report gaps clearly before editing (if auditing) or implement directly (if syncing):**
   - List each missing/drifted endpoint, filter flag, grouping dimension, DTO field, or scope check.
   - Confirm whether any spec updates (`spec/hub.md` `R-QRY-*`) are needed and follow `AGENTS.md` spec rules.

3. **Apply changes cleanly in order:**
   1. `crates/hub/src/browser.rs` (only if a new read-only route needs `query_route_scope` allowance).
   2. `crates/client/src/{filters.rs, types.rs, hub.rs}`.
   3. `crates/cli/src/commands/query/{args.rs, run.rs, output.rs}` and `crates/cli/src/cli.rs`.
   4. Update the Parity Matrix table in this `SKILL.md` whenever routes or commands are added or renamed.

4. **Update multi-Machine parity & scope tests:**
   - Extend `crates/cli/tests/query_parity_oracles.rs` so the new/changed CLI command's `--json` output is compared directly against the Hub dashboard API response (authenticated with a Browser Session cookie) for identical time bounds, Reporting Time Zone, and filters.
   - Extend `crates/hub/tests/query_token_oracles.rs` for any new route's `analytics` vs `analytics+traces` vs revoked/unauthorized enforcement.
   - Extend `crates/client/tests/client_oracles.rs` for any new client validation or transport edge cases.

5. **Run the full verification gate:**
   - `scripts/hooks/verify.sh`
   - `cargo check -p tokonomi-cli --no-default-features`
   - If any `#[derive(TS)]` Hub response structs changed: `just web-test && pnpm -C web typecheck`
