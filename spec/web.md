# Tokonomi Specification — Web: Hub Web UI & Embedded Web Assets

> Scope: The embedded static SPA asset crate `crates/web-assets` (`tokonomi-web-assets`) and the React single-page observability dashboard in `web/` served by the Tokonomi Hub without Node.js in production.
>
> Out of scope: Built-in UI login (deployment relies on Tailscale or a reverse proxy), limit windows, calibration, and external alert notifications.

## Crate & Build Boundaries

- **`crates/web-assets` (`tokonomi-web-assets`)**: Pure, framework-agnostic embedded SPA asset resolver backed by `rust-embed`. Embeds `web/dist/` when built, compiles cleanly with a self-contained HTML placeholder when `web/dist/` is absent (so Rust CI and `scripts/hooks/verify.sh` require zero Node.js), and resolves MIME types, `Cache-Control`, strong SHA-256 `ETag`s, `If-None-Match` conditional responses, SPA history fallback, and `/api/*` path exclusion.
- **`web/`**: React 19 + TypeScript + Vite + Tailwind CSS v4 + Radix/shadcn-style primitives + ECharts + TanStack Query + TanStack Table + TanStack Virtual + Shiki SPA. Builds to `web/dist/` (gitignored) and proxies `/api` (including SSE `/api/v1/stream`) to `http://127.0.0.1:7742` during development.

---

## Embedded Asset Serving & SPA Routing (`UI`)

- `R-UI-1` [golden, negative, proptest]: If a request path contains a `..` segment, a backslash (`\`), a NUL byte, or percent-encoded path traversal (`%2e`, `%2f`, `%5c` case-insensitively), then the asset resolver shall reject the path and return `NotFound` without serving any embedded asset or fallback shell.
- `R-UI-2` [golden, negative, proptest]: If a request path is `/api` or begins with `/api/` (ignoring query strings and fragments), then the asset resolver shall return `NotFound` and shall never serve the SPA `index.html` or placeholder shell.
- `R-UI-3` [golden]: When a normalized request path matches an embedded file (with `/` and empty path mapping to `index.html`), the asset resolver shall return `Found` containing the exact file bytes and a deterministic `Content-Type` header for its extension (`text/html; charset=utf-8`, `text/javascript; charset=utf-8`, `text/css; charset=utf-8`, `application/json; charset=utf-8`, `image/svg+xml`, `image/png`, `image/x-icon`, `font/woff2`, `font/woff`, `text/plain; charset=utf-8`, `application/wasm`, or `application/octet-stream` for unrecognized extensions).
- `R-UI-4` [golden]: When returning an embedded asset, the asset resolver shall set `Cache-Control: public, max-age=31536000, immutable` for files under `assets/` and `Cache-Control: no-cache` for `index.html` (direct or SPA fallback) and all other non-`assets/` files.
- `R-UI-5` [golden, proptest]: When returning an embedded asset, the asset resolver shall compute a quoted strong `ETag` (`"<64-lowercase-hex-sha256>"`) from the asset bytes, and when the request includes an `If-None-Match` header matching that `ETag` (exact, weak `W/` prefix, comma-separated list, or `*`), the asset resolver shall return `NotModified` with the same `ETag` and `Cache-Control` and zero body bytes.
- `R-UI-6` [golden, negative]: When a non-`/api` request path does not match any embedded file, the asset resolver shall return `NotFound` if the path begins with `assets/` or ends with a known static file extension (`.js`, `.mjs`, `.css`, `.map`, `.svg`, `.png`, `.jpg`, `.jpeg`, `.webp`, `.ico`, `.woff`, `.woff2`, `.ttf`, `.json`, `.txt`, `.wasm`, `.xml`), and shall otherwise serve `index.html` with `text/html; charset=utf-8` and `Cache-Control: no-cache`.
- `R-UI-7` [golden, negative]: While `web/dist/index.html` is absent from the asset source, when resolving `/` or any non-`/api` SPA client route, the asset resolver shall return `Found` with `is_placeholder = true`, `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store`, a deterministic quoted SHA-256 `ETag`, and a self-contained HTML document instructing users to run `pnpm install --frozen-lockfile` followed by `pnpm run build` in `web/`, while continuing to return `NotFound` for `/api/*` and missing static file paths.
- `R-UI-8` [golden]: The asset crate shall expose the canonical SPA client routes (`/`, `/attribution`, `/sessions`, `/traces`, `/machines`, `/settings`), and every canonical route (including parameterized session detail paths `/sessions/<machine_id>/<session_id>` with dotted hostnames) shall resolve to `index.html` (or the placeholder shell when unbuilt) rather than `NotFound`.
- `R-UI-9` [golden, proptest]: The compiled `EmbeddedAssets` resolver shall serve a valid `text/html; charset=utf-8` document for `/` even when `web/dist/` is absent at compile time, and shall never panic for any arbitrary UTF-8 request path or `If-None-Match` header value.

---

## Hub UI REST & SSE Contract (Informative)

The React SPA consumes the following Hub HTTP endpoints under `/api/v1/`:

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/api/v1/overview` | Multi-machine total tokens, API-equivalent cost (`cost_nanodollars`), subscription plan comparison & ROI (`roi_bps`), burn-over-time series, active machine strip, unpriced models, and a separate note identifying auto-review estimates by target model and event count. |
| `GET` | `/api/v1/attribution` | Aggregated breakdowns grouped by `machine`, `project`, `tool`, `model`, `subagent`, or `day` with date range and tool/machine/subagent filters. |
| `GET` | `/api/v1/sessions` | Filterable, sortable session list with token totals, cost, subagent counts, project, and machine metadata. |
| `GET` | `/api/v1/sessions/:machine_id/:session_id` | Session detail with parent/subagent tree and per-step token burn waterfall. |
| `GET` | `/api/v1/traces/search` | Cross-machine FTS5 trace search with highlighted snippets (`<mark>` or match offsets) and machine/tool/project filters. |
| `GET` | `/api/v1/traces/sessions/:machine_id/:session_id` | Ordered transcript turns (prompts, assistant replies, thinking blocks, tool calls & outputs) for virtualized inspection. |
| `DELETE` | `/api/v1/traces` | Explicit trace deletion (by session, machine, or retention filter) preserving all `usage_events` billing/ROI statistics. |
| `GET` | `/api/v1/machines` | Fleet status list (`machine_id`, `hostname`, `os`, `arch`, `agent_version`, `status`, `last_seen_at`, `revoked_at`). |
| `POST` | `/api/v1/join-tokens` | Mint a one-time 15-minute `tkj_` join token (optionally targeting `machine_id` to rotate a secret). |
| `DELETE` | `/api/v1/machines/:machine_id` | Revoke a machine credential (`204 No Content`), preserving historical usage. |
| `GET` | `/api/v1/config` | Read the live **Tokonomi Config** with strong `ETag` header and optional external JSON syntax error diagnostics. |
| `PUT` | `/api/v1/config` | Update the **Tokonomi Config** with `If-Match: <etag>` optimistic locking; handles `409 Conflict` without clobbering external edits. |
| `GET` | `/api/v1/stream` | Server-Sent Events stream pushing `usage_updated`, `machine_heartbeat`, `config_changed`, and `ping` events for live query invalidation. |

### Design System & Visual Invariants (Informative)

- **Theme**: Dark-first charcoal surfaces (`#0A0B0E` canvas, `#111318` elevated panel, `#161920` hover/card, 1px hairline borders `rgba(255,255,255,0.08)`) with a persisted light theme toggle (`#FAFAFA` canvas, `#FFFFFF` panels, 1px crisp borders).
- **Typography**: Inter / Geist UI sans + JetBrains Mono for IDs, token counts, currencies, timestamps, and code; `font-variant-numeric: tabular-nums` enforced on all numeric cells and KPI metrics.
- **Semantic Tool Hues**: Claude Code terracotta (`#D97757`), Codex emerald (`#10B981`), Antigravity indigo/violet (`#818CF8`), reserved strictly for tool identity and semantic statuses (online/offline/warning/error).
- **Integer Precision**: All monetary values (`cost_nanodollars`, `plan_price_nanodollars`) and ROI (`roi_bps`) are stored and computed in exact integer nanodollars / basis points before formatting.
