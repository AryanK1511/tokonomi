# Tokonomi Specification — Hub Dashboard Read/Query API, Telemetry, SSE & SPA Serving

> Scope: The machine telemetry migration and read/query/transcript/deletion layer in `tokonomi-hub-store`, the multi-machine Dashboard REST & SSE API, active **Price Catalog**, embedded SPA fallback serving, and signal-driven shutdown in `tokonomi-hub`, plus alignment of the `web/` SPA client contract with the authoritative Hub backend (`spec/config.md`, `spec/auth.md`, `spec/storage.md`, `spec/web-ui.md`).
>
> Builds on `spec/auth.md` (enrollment, bearer authentication, revocation), `spec/config.md` (**Hub Config**, **Plan Catalog**, **Collection Policy**), `spec/storage.md` (`HubStore`, `ChunkBlobStore`, **Sessions**, **Trace Chunks**, FTS5 search), and `spec/web-ui.md` (`tokonomi-web-assets`).

## Crate Boundaries

- **`crates/hub-store` (`tokonomi-hub-store`)**: Owns forward-only `hub.sqlite` migrations (including machine telemetry columns), cross-machine usage and **Session** queries, **Trace** transcript reconstruction via `ChunkBlobStore`, and extended trace deletion without touching `hub_usage_events` or `sessions`.
- **`crates/hub` (`tokonomi-hub`)**: Owns the Axum router mounting agent routes, read/query REST routes, SSE `/api/v1/stream`, active **Price Catalog** pricing in integer nanodollars, embedded SPA fallback via `tokonomi-web-assets`, and signal-driven HTTP server shutdown.
- **`web/`**: React SPA consuming the exact Hub JSON and SSE contracts with zero divergence from `spec/config.md` and `spec/auth.md`.

---

## Machine Telemetry & Hub Store Query Layer (`API`)

- `R-API-1` [golden]: When the **Hub Store** opens a database created by an earlier schema version, the **Hub Store** shall apply the forward-only machine telemetry migration adding nullable `os`, `arch`, `agent_version`, and `last_seen_at_us` columns to `machines` while keeping all existing rows unchanged.
- `R-API-2` [golden]: When `HubStore::record_machine_seen` is called for a **Machine**, the **Hub Store** shall update `last_seen_at_us` and persist each non-empty `os`, `arch`, and `agent_version` value while preserving existing stored values for any omitted or empty metadata field.
- `R-API-3` [golden]: When `HubStore::list_machine_records` is called, the **Hub Store** shall return every **Machine** record with `machine_id`, `hostname`, `os`, `arch`, `agent_version`, `last_seen_at_us`, `created_at_us`, and `revoked_at_us` ordered by `(created_at_us ASC, machine_id ASC)`.
- `R-API-4` [golden, proptest]: When `HubStore::query_usage_events` is called with optional `since_us`, `until_us`, `tool`, `machine_id`, and `subagents` filters, the **Hub Store** shall return all matching `hub_usage_events` across **Machines** ordered deterministically by `(timestamp_us ASC, machine_id ASC, event_id ASC)`.
- `R-API-5` [golden]: When `HubStore::list_sessions_filtered` is called with optional `tool`, `machine_id`, and case-insensitive substring `q` matching `session_id` or `project`, the **Hub Store** shall return all matching **Sessions** ordered deterministically by `(last_event_us DESC, machine_id ASC, tool ASC, session_id ASC)`.
- `R-API-6` [golden, negative]: When `HubStore::get_session_detail` is called for `(machine_id, session_id)` and optional `tool`, the **Hub Store** shall return the **Session** rollup, all descendant subagent **Sessions**, all ordered `hub_usage_events` steps across the **Session** and its descendants, and whether trace chunks exist; if no matching **Session** exists, then the **Hub Store** shall return `None`.
- `R-API-7` [golden, negative]: When `HubStore::read_session_transcript` is called for `(machine_id, session_id)` and optional `tool`, the **Hub Store** shall load matching `trace_chunks` ordered by `(source_hash ASC, seq ASC)`, verify each blob's SHA-256 and decompress it via `ChunkBlobStore`, and return ordered transcript turns (prompts, assistant replies, thinking blocks, tool calls, tool outputs, and timestamps); if a chunk blob is missing, fails its SHA-256 check, fails to decompress, or contains malformed JSON lines, then the **Hub Store** shall skip the corrupt data and continue extracting remaining turns without returning an error, and if no `trace_chunks` exist for the **Session**, then it shall return `None`.
- `R-API-8` [golden]: When `HubStore::delete_traces` is called with a **Session** target omitting `tool` or an `older_than_us` cutoff, the **Hub Store** shall remove matching `trace_chunks`, blobs, and FTS5 rows (including child subagent **Sessions**) while leaving `hub_usage_events` and **Sessions** rows unchanged.

---

## Agent Telemetry & Policy Enforcement (`API`)

- `R-API-9` [golden]: When `POST /api/v1/agent/enroll`, `POST /api/v1/agent/heartbeat`, `POST /api/v1/agent/ingest`, or `POST /api/v1/agent/traces/chunks` succeeds for a **Machine**, the **Hub** shall record `last_seen_at_us` and persist any non-empty `os`, `arch`, and `agent_version` telemetry supplied in enroll or heartbeat JSON bodies without clearing previously stored metadata when omitted.
- `R-API-10` [golden, proptest]: When `POST /api/v1/agent/ingest` receives **Usage Events** whose non-empty `project` matches any entry of the **Machine**'s **Collection Policy** `exclude_projects` by case-insensitive exact match, `/`-delimited path prefix, or trailing `/*` pattern, the **Hub** shall discard those **Usage Events** and respond `200` with the current `collection_policy`, while storing events with empty, missing, or non-matching `project` values.

---

## Hub Pricing Catalog, Overview & Attribution API (`API`)

- `R-API-11` [golden, lint]: The **Hub** shall initialize its active **Price Catalog** from the **Bundled Catalog**, allow replacing it at runtime without restarting, and compute all API-equivalent costs, subscription plan totals, ROI basis points, and percentage shares across HTTP endpoints strictly in integer `u64`/`u128` arithmetic without floating-point operations.
- `R-API-12` [golden, negative]: When `GET /api/v1/overview` is requested with `range` in `24h`, `7d`, `30d`, `90d`, or `all` (default `30d`), the **Hub** shall respond `200` with exact token totals, API-equivalent cost, resolved subscription plan prices and ROI (`roi_bps`), per-tool summaries, daily burn series, fleet machine summaries, and unpriced model diagnostics; if `range` is unrecognized, then the **Hub** shall respond `400`.
- `R-API-13` [golden, negative]: When `GET /api/v1/attribution` is requested with `by` in `machine`, `project`, `tool`, `model`, `subagent`, or `day` (default `project`) and optional `range`, `tool`, `machine_id`, and `subagents` filters, the **Hub** shall respond `200` with exact integer cost, token, share basis points, and per-tool breakdown rows summing to the filtered total; if any query filter parameter is unrecognized, then the **Hub** shall respond `400`.

---

## Sessions, Traces & Machines API (`API`)

- `R-API-14` [golden, negative]: When `GET /api/v1/sessions` is requested with optional `tool`, `machine_id`, and `q` filters, the **Hub** shall respond `200` with matching **Session** summaries including exact `cost_nanodollars`, `subagent_count`, and `has_traces`; when `GET /api/v1/sessions/{machine_id}/{session_id}` is requested, the **Hub** shall respond `200` with the **Session** summary, nested subagent tree, and ordered step waterfall, or `404` if no matching **Session** exists.
- `R-API-15` [golden, negative]: When `GET /api/v1/traces/search` is requested with `q` and optional `tool`, `machine_id`, `project`, `session_id`, `since_us`, and `until_us` filters, the **Hub** shall respond `200` with ranked FTS5 hits; when `GET /api/v1/traces/sessions/{machine_id}/{session_id}` is requested, the **Hub** shall respond `200` with ordered transcript turns, or `404` if no `trace_chunks` exist for that **Session**.
- `R-API-16` [golden, negative]: When `DELETE /api/v1/traces` receives a valid deletion target (`machine_id`, `project`, `(machine_id, session_id)` with optional `tool`, or `older_than_days >= 1`), the **Hub** shall delete only the matching `trace_chunks`, blobs, and FTS5 entries, preserve all `hub_usage_events` and **Sessions** rows, and respond `200` with `deleted_chunks`, `deleted_sessions`, and `usage_events_preserved = true`; if the request specifies no target, an incompatible combination of targets, `session_id` without `machine_id`, or `older_than_days = 0`, then the **Hub** shall respond `400` and delete nothing.
- `R-API-17` [golden]: When `GET /api/v1/machines` is requested, the **Hub** shall respond `200` with every **Machine** carrying status `"revoked"` when `revoked_at_us` is set, `"online"` when not revoked and `last_seen_at_us` is within `10 minutes` (`600_000_000` microseconds) of the current clock, and `"offline"` otherwise, together with `event_count_24h`, `cost_nanodollars_30d`, `active_tools`, and telemetry metadata.

---

## SSE Stream, Embedded SPA Fallback & Graceful Shutdown (`API`)

- `R-API-18` [golden]: While a client is connected to `GET /api/v1/stream`, the **Hub** shall stream `text/event-stream` Server-Sent Events emitting `usage_updated` when ingest stores events, `machine_heartbeat` when a **Machine** heartbeats, `config_changed` when `PUT /api/v1/config` or background config reload activates a new **Revision**, and periodic `ping` events.
- `R-API-19` [golden, negative]: When a request does not match an API route, the **Hub** shall resolve it through `tokonomi_web_assets::resolve_asset(&EmbeddedAssets, path, if_none_match)`, returning `200` with `Content-Type`, `Cache-Control`, `ETag`, and asset bytes on `Found`, `304 Not Modified` with `ETag` and `Cache-Control` on `NotModified`, and `404 Not Found` on `NotFound`, and if a request targets any unknown `/api` or `/api/*` path, then the **Hub** shall respond `404` without serving HTML.
- `R-API-20` [golden]: When `tokonomi_hub::serve` receives a shutdown signal (`SIGINT` or Unix `SIGTERM`), the **Hub** shall stop accepting new connections, finish in-flight requests, and return `Ok(())`.
