# Tokonomi Specification — Web: Hub Web UI & Embedded Web Assets

> The self-hosted **Hub** serves the React dashboard in `web/` without Node.js in production. Its primary workflow is to identify a usage spike, find the **Sessions** that contributed and inspect the captured conversation.
>
> Out of scope: Calibration and external alert notifications.

## Crate & Build Boundaries

- `crates/hub` owns the embedded SPA asset resolver backed by `rust-embed`. It embeds `web/dist/` when built, compiles cleanly with a self-contained HTML placeholder when `web/dist/` is absent (so Rust CI and `scripts/hooks/verify.sh` require zero Node.js), and resolves MIME types, `Cache-Control`, strong SHA-256 `ETag`s, `If-None-Match` conditional responses, SPA history fallback, and `/api/*` path exclusion.
- **`web/`**: React 19 + TypeScript + Vite + Tailwind CSS v4 + Radix/shadcn-style primitives + ECharts + TanStack Query SPA. Builds to `web/dist/` (gitignored) and proxies `/api` (including SSE `/api/v1/stream`) to `http://127.0.0.1:7742` during development.

---

## Embedded Asset Serving & SPA Routing (`UI`)

- `R-UI-1` [golden, negative, proptest]: If a request path contains a `..` segment, a backslash (`\`), a NUL byte, or percent-encoded path traversal (`%2e`, `%2f`, `%5c` case-insensitively), then the asset resolver shall reject the path and return `NotFound` without serving any embedded asset or fallback shell.
- `R-UI-2` [golden, negative, proptest]: If a request path is `/api` or begins with `/api/` (ignoring query strings and fragments), then the asset resolver shall return `NotFound` and shall never serve the SPA `index.html` or placeholder shell.
- `R-UI-3` [golden]: When a normalized request path matches an embedded file (with `/` and empty path mapping to `index.html`), the asset resolver shall return `Found` containing the exact file bytes and a deterministic `Content-Type` header for its extension (`text/html; charset=utf-8`, `text/javascript; charset=utf-8`, `text/css; charset=utf-8`, `application/json; charset=utf-8`, `image/svg+xml`, `image/png`, `image/x-icon`, `font/woff2`, `font/woff`, `text/plain; charset=utf-8`, `application/wasm`, or `application/octet-stream` for unrecognized extensions).
- `R-UI-4` [golden]: When returning an embedded asset, the asset resolver shall set `Cache-Control: public, max-age=31536000, immutable` for files under `assets/` and `Cache-Control: no-cache` for `index.html` (direct or SPA fallback) and all other non-`assets/` files.
- `R-UI-5` [golden, proptest]: When returning an embedded asset, the asset resolver shall compute a quoted strong `ETag` (`"<64-lowercase-hex-sha256>"`) from the asset bytes, and when the request includes an `If-None-Match` header matching that `ETag` (exact, weak `W/` prefix, comma-separated list, or `*`), the asset resolver shall return `NotModified` with the same `ETag` and `Cache-Control` and zero body bytes.
- `R-UI-6` [golden, negative]: When a non-`/api` request path does not match any embedded file, the asset resolver shall return `NotFound` if the path begins with `assets/` or ends with a known static file extension (`.js`, `.mjs`, `.css`, `.map`, `.svg`, `.png`, `.jpg`, `.jpeg`, `.webp`, `.ico`, `.woff`, `.woff2`, `.ttf`, `.json`, `.txt`, `.wasm`, `.xml`), and shall otherwise serve `index.html` with `text/html; charset=utf-8` and `Cache-Control: no-cache`.
- `R-UI-7` [golden, negative]: While `web/dist/index.html` is absent from the asset source, when resolving `/` or any non-`/api` SPA client route, the asset resolver shall return `Found` with `is_placeholder = true`, `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store`, a deterministic quoted SHA-256 `ETag`, and a self-contained HTML document instructing users to run `pnpm install --frozen-lockfile` followed by `pnpm run build` in `web/`, while continuing to return `NotFound` for `/api/*` and missing static file paths.
- `R-UI-9` [golden, proptest]: The compiled `EmbeddedAssets` resolver shall serve a valid `text/html; charset=utf-8` document for `/` even when `web/dist/` is absent at compile time, and shall never panic for any arbitrary UTF-8 request path or `If-None-Match` header value.

---

## Dashboard access

- `R-SIGNIN-1` [golden, negative]: When opening a dashboard URL, the web UI shall check sign-in status before displaying cached activity, requesting protected resources or connecting to the live stream. It shall show owner setup for `setup_required`, login for `signed_out` and the requested page for `signed_in`. A failed status check shall offer retry without displaying protected data.
- `R-SIGNIN-2` [golden, negative]: When setup is required, the dashboard shall request **Setup Code**, display name, email and password, explain how to obtain a fresh code with `tokonomi hub setup-code` and open Overview after success. If another browser completes setup first, then the dashboard shall switch to login.
- `R-SIGNIN-3` [golden, negative]: When signing in, the dashboard shall request email and password, show the same error for unknown email and incorrect password, and distinguish rate limiting from incorrect credentials. **Forgot password?** shall explain how to run `tokonomi hub reset-password` on the host.
- `R-SIGNIN-4` [golden, negative]: When login succeeds, the dashboard shall restore the requested local dashboard route with its query parameters and fragment, including after expiry. Missing, external or unrecognized destinations shall lead to Overview.
- `R-SIGNIN-5` [golden, negative]: When signing out or learning that a **Browser Session** is invalid, each affected tab shall stop protected requests and streaming, discard cached dashboard data and pending results, and show login. On stream loss or network reconnection, tabs shall recheck sign-in status before resuming protected access.
- `R-SIGNIN-6` [golden, negative]: When editing Settings → Account, the **Hub Owner** shall be able to change display name, email and password, with the current password required for email and password changes. The dashboard shall display validation failures and return to login after a successful password change.
- `R-SIGNIN-7` [golden]: When viewing Settings → Account, the **Hub Owner** shall see active **Browser Sessions** with browser, operating system, last activity and the current session marked. The page shall support signing out here, revoking a selected session and signing out all other sessions, refreshing the list after revoking other sessions.

## Navigation and investigation

The dashboard behaviors below apply after sign-in.

- `R-NAV-1` [golden, negative]: The dashboard shall offer Overview, Analytics, Subscriptions, Sessions, Projects and Machines as primary destinations plus Settings. Settings includes Account and Integrations. Sessions contains transcript search and viewing.
- `R-NAV-2` [negative, lint]: The dashboard shall provide no controls or endpoints for prompting, launching, resuming or steering coding agents. Machine enrollment, collection settings and explicit deletion of captured traces remain available.
- `R-NAV-3` [golden]: When moving between activity pages, the dashboard shall preserve the selected range, interval and applicable filters in the URL. Reload, bookmarks and browser navigation shall restore the same selection, keeping relative ranges relative and absolute bounds fixed until changed or reset.
- `R-NAV-4` [golden, negative]: When activity is loading, unavailable or empty, the dashboard shall distinguish those states, retain filter controls and offer retry on failure. It shall never present a previous selection’s totals as the new result.

## Time controls

- `R-TIME-3` [golden]: When opening an activity page without a saved range, the dashboard shall show the last 30 days with automatic intervals. The shared picker shall offer rolling windows of 15 minutes, 1 hour, 24 hours, 7 days, 30 days and 90 days alongside today, yesterday, this week, this month, previous month, this year and all time.
- `R-TIME-4` [golden, negative]: When choosing a custom range, the user shall be able to enter a positive relative duration in minutes, hours or days or an absolute start and end date and time. An invalid or reversed range shall show a field error and leave the previous selection active.
- `R-TIME-5` [golden, differential]: The dashboard shall send the detected browser time zone and use the resolved **Reporting Time Zone** for calendar presets, chart labels, timestamps and date filters. “This year” shall run from the start of January 1 in that zone through the current instant. The dashboard shall display the zone in the picker and disambiguate repeated hours by offset.
- `R-TIME-6` [golden]: When viewing a time series, the user shall be able to choose Auto, minute, hour, day, week or month independently of the range, drag across the chart to zoom and restore the previous range without losing filters.

## Overview and analytics

- `R-VIEW-1` [golden, negative]: When rendering **Tools** in charts, filters, **Sessions** and settings, the web UI shall use the **Hub** catalog through generated API types, preserve existing tool colors, render local icons with accessible names and distinguishable chart colors and fall back to a monogram for missing or unsafe artwork without external requests.
- `R-VIEW-2` [golden]: When users select a range or multiple **Tools** through searchable filters, overview charts shall show only contributing **Tools**, preserve all totals and allow expansion of any grouped Other series.

- `R-VIEW-8` [golden]: When opening Overview, the dashboard shall show token totals, **API-Equivalent Value** and usage trends for the selected range and filters before session detail. Switching the chart between tokens and **API-Equivalent Value** shall preserve the selected scope.
- `R-VIEW-20` [golden, differential]: When a user expands Tokens or **API-Equivalent Value** on Overview, the dashboard shall show the selected period’s uncached input, output, thinking, cache reads, five-minute writes and one-hour writes with the corresponding counts or values. Users shall be able to inspect applied per-million rates by **Model**, their sources, price dates and latest refresh without losing filters.
- `R-VIEW-21` [golden, negative]: When pricing is incomplete, Overview shall label the known subtotal partial and identify affected **Models**, buckets and counts in the breakdown. If no used bucket is priced, then Overview shall show Unavailable. Explicit zero prices shall display as zero. The breakdown shall identify estimated rates.
- `R-TITLE-9` [golden, negative]: When displaying a **Session** in the list or detail view, the dashboard shall show its current title when available, otherwise show its ID, and preserve ID-based navigation and access to the ID in both cases.
- `R-VIEW-22` [golden, negative]: When usage history contains an unresolved repair or a confirmed copy, the dashboard shall identify affected **Tools** on Machines and show where copied usage was credited in session detail. Viewing a copy shall preserve access to its available **Traces**.
- `R-VIEW-9` [golden, differential]: When a user clicks or activates a chart point with the keyboard, Overview shall display the contributing **Sessions** below the chart in one action, showing interval, selected measure, totals and shares under `R-DRILL-2` and `R-DRILL-3`. Clearing the point shall retain the chart range and filters.
- `R-VIEW-10` [golden]: When a user opens a contributor, the dashboard shall show session detail in one further action, distinguish interval contributions from lifetime totals and restore the selected point and filters on return.
- `R-VIEW-11` [golden, differential]: When exploring Analytics, users shall be able to switch between the groupings in `R-API-13`, compare tokens, API-equivalent values and shares, and inspect matching **Sessions** under the same filters.
- `R-VIEW-12` [golden]: When opening Projects, the dashboard shall show each **Project** under `R-DRILL-1` with tokens, API-equivalent value and session counts. Selecting a project shall expose its contributing sessions across machines and worktrees.
  - When opening Projects, the dashboard shall default to List unless the URL selects Folder tree. Switching views shall preserve the selected time range and filters.
  - While Folder tree is selected, the dashboard shall group local **Projects** by **Machine** and nest them by directory. Git repositories and Unattributed activity shall remain outside the local hierarchies.
  - Each folder shall show the sum of filtered tokens for its own **Projects** and all descendants, counting each **Project** once. Collapsing or expanding a folder shall hide or reveal its rows without changing totals or filters.
  - When a folder has both direct activity and subfolders, the dashboard shall show direct activity separately as **This folder**. If multiple **Projects** share that path, it shall show their distinct keys instead. Selecting **This folder** or a child **Project** shall show only the **Sessions** contributing to that exact **Project** under the active filters.
- `R-VIEW-13` [golden]: When opening Machines, the dashboard shall show comparable filtered activity alongside current enrollment, last contact, sync health and revocation state. Users shall be able to enroll, re-enroll or revoke a machine. Enrollment instructions shall identify the destination and disclose that eligible prior usage and original transcripts sync by default and transcripts can include credentials.
- `R-VIEW-18` [golden, negative]: While a selected online **Machine** is importing usage for a selected **Tool**, Overview shall identify totals as partial and refresh the totals, chart and per-**Tool** breakdown as usage arrives without a manual reload or a change of range or filters. When usage finishes, Overview shall refresh once more and replace the importing state with a warning if any selected usage source failed, independently of **Trace** capture and indexing.
- `R-VIEW-19` [golden, negative]: When viewing Machines, the dashboard shall show processed and total source counts separately for usage and **Trace** capture for each reporting **Machine** under `R-PROG-2` through `R-PROG-6`. Offline reports shall display the last update time. Failed sources shall remain visible as errors even when every source has been attempted.

## Sessions and conversation search

- `R-VIEW-14` [golden, negative]: When viewing a **Session**, the dashboard shall show usage, costs, activity timeline, expandable **Subagent Sessions** and the available conversation in one detail view. Missing or incomplete transcripts shall be identified without hiding analytics.
- `R-VIEW-15` [golden, negative]: When searching Sessions, a single keyword field shall search metadata and indexed prompts, replies, tool calls and indexed tool output across selected **Machines**, including **Subagent Sessions**. Each matching group shall show its match count and expandable highlighted snippets rendered as text. Limited result sets shall identify that more matches may exist.
- `R-VIEW-16` [golden, negative]: When selecting a snippet, the viewer shall open the corresponding transcript at the highlighted turn with surrounding context, support previous and next matches and preserve the search on return. If the trace was deleted, the viewer shall report its absence and retain the session summary.
- `R-VIEW-17` [golden, negative]: When deleting stored transcripts from Sessions or Privacy & Storage, the dashboard shall identify the target before confirmation and refresh affected search results after success while retaining usage and session totals.

## Settings and cost presentation

- `R-VIEW-3` [golden]: When opening Settings → Integrations, the dashboard shall show a single searchable catalog with detection, enablement, supported capabilities, last success and sanitized errors by **Machine**. Users shall be able to edit local source folders and enablement without a provider login.
- `R-VIEW-4` [golden, negative]: When configuring a custom **Integration** on the **Local Machine**, the web UI shall support creation and editing of its name, icon, color, source and field mappings, report validation failures and preserve the previous valid definition on failure.

- `R-VIEW-5` [golden, negative]: When showing costs, the dashboard shall label **API-Equivalent Value** as an estimate at model rates and flag missing rates. Overview shall show **Reported Charges** separately only when at least one matching event has an explicit charge, including $0.00.
- `R-VIEW-7` [golden, negative]: When editing Settings, the dashboard shall expose General, Integrations, Pricing and Privacy & Storage controls for all editable configuration including `reporting_time_zone`, `sources`, `capture`, `sync`, `watcher`, `db_path`, `hub`, `model_aliases` and `pricing_overrides`. Saves shall preserve unrelated fields, use the current **Revision**, surface conflicts and identify `db_path` and `hub.local_collection` as restart settings. Settings shall disclose that captured and synced **Traces** can contain secrets.

## UI architecture and design

Use page components for composition, shared components for filters, charts and session rows, and resource hooks under `web/src/api/hub/` for requests, keys and SSE invalidation. Consume generated Hub response types through their resource modules. The [Hub contract](hub.md) owns endpoints and response semantics. Projects and machine comparisons reuse attribution and session queries.

The [Doop reference](https://doop-server.aryankhurana.com/c/mDEWoEMNiM) guides typography and colors. Overview prioritizes the time series and the contributing sessions.

- `R-STYLE-1` [golden, lint]: The dashboard shall use Space Grotesk for headings and branding, Geist for body text and IBM Plex Mono for navigation, identifiers and data, with tabular numerals for comparable values.
- `R-STYLE-2` [golden]: The dashboard shall use a dark canvas (`#08090A`, text `#F9F8F4`, accent `#FF4925`). Chart labels and status text shall identify series and state independently of color.
- `R-STYLE-3` [differential]: When rendering money and percentage shares, the dashboard shall preserve the **Hub**’s integer nanodollars and basis points through formatting, including values beyond JavaScript’s safe integer range.

## Subscription readings

- `R-PLAN-10` [golden, negative]: When Subscriptions opens, the dashboard shall display the latest five-hour and weekly usage per selected profile, distinguish zero, absent and expired readings, and allow inspection of observed peaks by reset and duration. After the reset time the meter shall wait for another reading. Reload readings and automatic polling shall only read saved data under `R-NAV-2`.
