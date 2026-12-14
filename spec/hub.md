# Tokonomi Specification — Hub: Enrollment, Auth, Ingest, Read API & Hub CLI

> Scope: the self-hosted **Hub** in `tokonomi-hub` and its `tokonomi hub` commands: how a remote **Machine** joins and authenticates, how access is revoked, the audit log, the **Agent**-side enrollment and credentials, trace chunk ingest and background indexing, the read/query REST and SSE API, embedded SPA serving, embedded local log collection, signal shutdown, and the background service.
>
> `HubStore` storage rules are in `spec/store.md`; **Tokonomi Config** and **Collection Policy** are in `spec/config.md`; the request formats the **Agent** sends are in `spec/agent.md`; the embedded asset resolver and SPA are in `spec/web.md`. Deferred: rate limiting.

## Crate Boundaries

- **`crates/hub` (`tokonomi-hub`)**: the Axum router mounting agent routes, read/query REST routes, SSE `/api/v1/stream`, active **Price Catalog** pricing in integer nanodollars, embedded SPA fallback via `tokonomi-web-assets`, the audit log, the background trace indexer, and signal-driven HTTP server shutdown. Opens the **Tokonomi Store** only through `HubStore::open`, with no migrations of its own, and keeps blobs in a `LocalFsBlobStore` rooted at the directory that holds the database.
- **`crates/hub-store` (`tokonomi-hub-store`)**: machine telemetry columns, cross-machine usage and **Session** queries, **Trace** transcript reconstruction via `ChunkBlobStore`, and trace deletion without touching usage or **Sessions** rows.
- **`crates/cli` (`tokonomi-cli`)**: the **Agent** enroll command, credentials file, transport guard, stop on `401`, and the `tokonomi hub` (`hub` feature) commands including embedded local collection orchestration for `tokonomi hub serve`.
- **`crates/core` (`tokonomi-core`)**: the `tkj_` / `tks_` secret redactor.
- **`web/`**: React SPA consuming the exact Hub JSON and SSE contracts in this spec and `spec/config.md`.

## Formats

- **Join Token**: `tkj_` followed by 43 base64url characters (32 CSPRNG bytes, no padding).
- **Machine Secret**: `tks_` followed by 43 base64url characters (32 CSPRNG bytes, no padding).
- **Machine** ID: `m_` followed by 22 base64url characters (16 CSPRNG bytes, no padding). Enrolled **Machines** and the **Local Machine** use the same format; an existing ID is never rewritten.

## Route Split

Agent-facing routes live under `/api/v1/agent/` so a reverse proxy can expose exactly that prefix. The web UI and admin routes (`POST /api/v1/join-tokens`, `DELETE /api/v1/machines/:id`) have no built-in login and must stay behind Tailscale or the proxy.

---

## Join Tokens (`AUTH`)

- `R-AUTH-1` [golden, proptest]: When a **Join Token** is created via `POST /api/v1/join-tokens` or `tokonomi hub token create`, the **Hub** shall return a fresh **Join Token** in the `tkj_` format with `expires_at_us` equal to the creation time plus `900_000_000` microseconds (15 minutes).
- `R-AUTH-2` [negative]: The **Hub** shall persist only the SHA-256 digest of each **Join Token** and **Machine Secret** in `HubStore` and shall never write their plaintext to `HubStore` files.
- `R-AUTH-3` [golden, negative]: Where a **Join Token** creation request names a `machine_id`, if no **Machine** has that ID, then the **Hub** shall respond `404` without creating a **Join Token**; a revoked **Machine** shall remain a valid target.

## Enrollment (`AUTH`, `LFT`)

- `R-AUTH-4` [golden]: When `POST /api/v1/agent/enroll` presents a valid untargeted **Join Token** and a `hostname`, the **Hub** shall consume the token, create a new **Machine** with a fresh `m_` ID and that hostname, and respond `201` with `machine_id` and a fresh **Machine Secret** in the `tks_` format.
- `R-AUTH-5` [golden, negative]: If the enroll **Join Token** is missing, malformed, unknown, expired, or already consumed, then the **Hub** shall respond `401` without creating or modifying any **Machine**.
- `R-AUTH-6` [golden]: When multiple enroll requests present the same **Join Token** concurrently, the **Hub** shall consume the token inside one SQLite transaction so exactly one request receives `201` and every other request receives `401`.
- `R-AUTH-7` [golden, negative]: If an enroll request presents a valid **Join Token** with a `hostname` that is empty or longer than 255 bytes, then the **Hub** shall respond `400` and leave the **Join Token** unconsumed.
- `R-AUTH-8` [golden]: When `POST /api/v1/agent/enroll` presents a valid **Join Token** that targets an existing **Machine**, the **Hub** shall, in one transaction, consume the token, replace that **Machine**'s secret digest, clear its `revoked_at_us`, and respond `201` with the same `machine_id` and a fresh **Machine Secret**, after which the previous **Machine Secret** shall receive `401`.
- `R-AUTH-9` [golden]: When a **Machine** is revoked, the **Hub** shall leave unconsumed **Join Tokens** that target that **Machine** valid until they expire.
- `R-LFT-4` [golden, negative]: When `POST /api/v1/agent/enroll` includes `local_machine_id` equal to the **Hub**'s own **Local Machine** ID, the **Hub** shall reject the request with HTTP `409` without consuming the **Join Token** or creating a **Machine**; where `local_machine_id` differs or is absent, the **Hub** shall enroll the remote **Machine** with a Hub-assigned `m_` ID while leaving the remote **Machine**'s local ID unchanged.

## Machine Secret Authentication (`AUTH`)

- `R-AUTH-10` [golden, negative]: If a request to `/api/v1/agent/ingest`, `/api/v1/agent/traces/chunks`, or `/api/v1/agent/heartbeat` omits `Authorization: Bearer <Machine Secret>`, presents a **Machine Secret** whose SHA-256 digest matches no **Machine**, or matches a **Machine** with non-null `revoked_at_us`, then the **Hub** shall respond `401` without processing the request body.
- `R-AUTH-11` [golden]: When a request to `/api/v1/agent/heartbeat` presents the **Machine Secret** of a non-revoked **Machine**, the **Hub** shall respond `200` with a JSON body containing `collection_policy` for that **Machine**.
- `R-AUTH-12` [lint]: The **Hub** shall compare **Machine Secret** digests with a constant-time equality function after the digest lookup.
- `R-AUTH-13` [golden, negative]: The **Hub** shall serve **Join Token** creation and **Machine** revocation only outside the `/api/v1/agent/` prefix, and shall respond `401` to every `/api/v1/agent/` route that receives no **Join Token** or **Machine Secret**.

## Revocation (`AUTH`)

- `R-AUTH-14` [golden]: When a **Machine** is revoked via `DELETE /api/v1/machines/:id` or `tokonomi hub machine revoke <id>`, the **Hub** shall set `revoked_at_us` to the current time (keeping the original time if it is already set), keep the **Machine** row and all rows referencing it, and respond `204`.
- `R-AUTH-15` [negative]: If a revocation names a `machine_id` that matches no **Machine**, then the **Hub** shall respond `404` and leave `HubStore` unchanged.

## Audit Log (`AUTH`)

- `R-AUTH-16` [golden]: When an enrollment, a revocation, or a **Machine Secret** or **Join Token** authentication failure occurs, the **Hub** shall write one JSON line to its audit log containing `ts_us`, `event` (`enroll`, `revoke`, or `auth_failure`), `machine_id` (null when unknown), and `outcome` (`success` or `unauthorized`).
- `R-AUTH-17` [negative, proptest]: The **Hub** shall never write a **Join Token** or **Machine Secret** in plaintext to its audit log.

## Agent Enrollment & Credentials (`AUTH`)

- `R-AUTH-18` [golden, proptest]: If a Hub URL does not use `https://` and is not an `http://` URL whose host is exactly `127.0.0.1`, `localhost`, or `[::1]`, then the **Agent** shall refuse to send any **Join Token** or **Machine Secret** to it, without issuing a request, unless `--allow-insecure-http` is passed.
- `R-AUTH-19` [golden]: When `tokonomi agent enroll <hub_url> <join_token>` receives `201`, the **Agent** shall write `hub_url`, `machine_id`, and `machine_secret` to `credentials.json` (default `~/.config/tokonomi/credentials.json`, separate from the config file) via a temporary file renamed into place with Unix mode `0600`.
- `R-AUTH-20` [negative]: If `tokonomi agent enroll` receives a non-`201` response or a transport failure, then the **Agent** shall return an error and leave `credentials.json` absent or byte-for-byte unchanged.
- `R-AUTH-21` [negative]: If `credentials.json` already exists and `--force` is not passed, then `tokonomi agent enroll` shall return an error without sending any request.
- `R-AUTH-22` [negative]: If `credentials.json` grants any group or other permission bits, then the **Agent** shall refuse to load it and return an error instructing the user to run `chmod 600` on that path.
- `R-AUTH-23` [golden]: When the **Agent** sends an ingest, trace chunk, or heartbeat request, the **Agent** shall send `Authorization: Bearer <machine_secret>` from the loaded credentials.
- `R-AUTH-24` [golden]: When the **Hub** responds `401` to a **Machine Secret** request, the **Agent** shall issue no further Hub requests for the rest of the process and shall return an error instructing the user to re-run `tokonomi agent enroll`.

## Secret Redactor (`AUTH`)

- `R-AUTH-25` [golden, proptest]: The secret redactor shall replace every `tkj_` or `tks_` prefix followed by one or more base64url characters with `[REDACTED]` and leave all other text unchanged.

## Trace Chunk Route (`HUB`)

- `R-HUB-1` [golden, negative]: If an authenticated `/api/v1/agent/traces/chunks` request names a Tool absent from the **Machine**'s **Collection Policy** `tools`, then the **Hub** shall respond `200` with the current `collection_policy` and store no blob and no `trace_chunks` row.
- `R-HUB-2` [negative]: If an authenticated trace chunk request with traces enabled lacks any of `X-Tokonomi-Tool`, `X-Tokonomi-Session-Id`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq`, or `X-Tokonomi-Sha256`, or carries an unknown Tool, a non-decimal `seq`, or a `sha256` or **Source Hash** that is not 64 lowercase hexadecimal characters, then the **Hub** shall respond `400` and store nothing.
- `R-HUB-3` [golden, negative]: When an authenticated trace chunk request passes `R-HUB-1` and `R-HUB-2`, the **Hub** shall pass it to `HubStore::put_trace_chunk` with the authenticated **Machine** ID and `parser_version = 1`, and respond `200` with the current `collection_policy` for `Stored` or `AlreadyStored`, `409` for `Conflict`, and `400` for `ChecksumMismatch`.

## Trace Indexer & Live Updates (`HUB`, `LFT`)

- `R-HUB-4` [golden]: While `tokonomi hub serve` is running, the **Hub** shall call `HubStore::index_pending` on a background thread once every `5` seconds, so a stored **Trace Chunk** becomes searchable without a request.
- `R-LFT-21` [golden]: While `tokonomi hub serve` is running, the **Hub** shall run `index_pending` on startup and every `5` seconds across both **Local Machine** and remote **Machine** `trace_chunks`, and shall check SQLite `PRAGMA data_version` on the same loop, broadcasting an SSE `usage_updated` event whenever another SQLite connection or external process commits new data.

## Machine Telemetry & HubStore Query Layer (`API`)

- `R-API-2` [golden]: When `HubStore::record_machine_seen` is called for a **Machine**, `HubStore` shall update `last_seen_at_us` and persist each non-empty `os`, `arch`, and `agent_version` value while preserving existing stored values for any omitted or empty metadata field.
- `R-API-3` [golden]: When `HubStore::list_machine_records` is called, `HubStore` shall return every **Machine** record with `machine_id`, `hostname`, `os`, `arch`, `agent_version`, `last_seen_at_us`, `created_at_us`, and `revoked_at_us` ordered by `(created_at_us ASC, machine_id ASC)`.
- `R-API-4` [golden, proptest]: When `HubStore::query_usage_events` is called with optional `since_us`, `until_us`, `tool`, `machine_id`, and `subagents` filters, `HubStore` shall return all matching `usage_events` across **Machines** ordered deterministically by `(timestamp_us ASC, machine_id ASC, event_id ASC)`.
- `R-API-5` [golden]: When `HubStore::list_sessions_filtered` is called with optional `tool`, `machine_id`, and case-insensitive substring `q` matching `session_id` or `project`, `HubStore` shall return all matching **Sessions** ordered deterministically by `(last_event_us DESC, machine_id ASC, tool ASC, session_id ASC)`.
- `R-API-6` [golden, negative]: When `HubStore::get_session_detail` is called for `(machine_id, session_id)` and optional `tool`, `HubStore` shall return the **Session** rollup, all descendant subagent **Sessions**, all ordered `usage_events` steps across the **Session** and its descendants, and whether trace chunks exist; if no matching **Session** exists, then `HubStore` shall return `None`.
- `R-API-7` [golden, negative]: When `HubStore::read_session_transcript` is called for `(machine_id, session_id)` and optional `tool`, `HubStore` shall load matching `trace_chunks` ordered by `(source_hash ASC, seq ASC)`, verify each blob's SHA-256 and decompress it via `ChunkBlobStore`, and return ordered transcript turns (prompts, assistant replies, thinking blocks, tool calls, tool outputs, and timestamps); if a chunk blob is missing, fails its SHA-256 check, fails to decompress, or contains malformed JSON lines, then `HubStore` shall skip the corrupt data and continue extracting remaining turns without returning an error, and if no `trace_chunks` exist for the **Session**, then it shall return `None`.
- `R-API-8` [golden]: When `HubStore::delete_traces` is called with a **Session** target omitting `tool` or an `older_than_us` cutoff, `HubStore` shall remove matching `trace_chunks`, blobs, and FTS5 rows (including child subagent **Sessions**) while leaving `usage_events` and **Sessions** rows unchanged.

## Agent Telemetry & Policy Enforcement (`API`)

- `R-API-9` [golden]: When `POST /api/v1/agent/enroll`, `POST /api/v1/agent/heartbeat`, `POST /api/v1/agent/ingest`, or `POST /api/v1/agent/traces/chunks` succeeds for a **Machine**, the **Hub** shall record `last_seen_at_us` and persist any non-empty `os`, `arch`, and `agent_version` telemetry supplied in enroll or heartbeat JSON bodies without clearing previously stored metadata when omitted.
- `R-API-10` [golden, proptest]: When `POST /api/v1/agent/ingest` receives **Usage Events** whose `project` is excluded by the **Machine**'s **Collection Policy** `exclude_projects` under the matching rules of `R-POL-1`, the **Hub** shall discard those **Usage Events** and respond `200` with the current `collection_policy`, while storing events with empty, missing, or non-matching `project` values.

## Integration catalog and reporting

- `R-CAT-1` [golden, negative]: When serving `GET /api/v1/integrations`, the **Hub** shall expose IDs, labels, icons, colors, capabilities and per-**Machine** status without credentials, local paths or executable definitions.
- `R-CAT-2` [golden, differential]: When serving overview burn points and attribution breakdowns, the **Hub** shall return values keyed by **Tool** ID, preserving integer totals and including every contributing **Tool** without fixed per-tool fields.

### Phase 2 · Fleet discovery

- `R-CAT-3` [golden, negative]: When a non-revoked **Machine** advertises an unfamiliar valid ID, the **Hub** shall associate its display metadata with that **Machine** without installing code, replacing built-in metadata or expanding an explicit **Collection Policy**.
- `R-CAT-4` [golden, negative]: Where policy permits an advertised **Tool**, the **Hub** shall aggregate its **Usage Events** without a local parser, accept older heartbeats without inventory and restrict **Trace Chunk** ingest to supported trace formats.

### Phase 3 · Accounts

- `R-ACCT-1` [golden, negative]: When attributing usage, the **Hub** shall distinguish **Tool**, **Provider**, **Model** and **Billing Account**, retain unknown values, support manual account assignments and never infer a **Provider** solely from a **Model**.
- `R-ACCT-2` [golden, differential]: When local and account data identify the same response within the same account and provider scope, the **Hub** shall count it once and retain local **Session** and **Project** detail.
- `R-ACCT-3` [golden, negative]: Where only an account aggregate is available, the **Hub** shall keep it separate from event totals and show a positive unattributed difference only for matching account, period and token definitions, flagging negative differences as discrepancies.
- `R-ACCT-4` [golden, proptest]: When combining multiple **Machines** or **Tools** sharing a **Billing Account**, the **Hub** shall count each charge once, separate personal and employer-paid amounts and exclude employer-paid usage and costs from personal ROI.

The catalog returns `integrations`, each with display metadata, capabilities and `machines`. Historical IDs lacking metadata remain filterable. Only built-in trace readers accept chunks. The Hub accepts an unfamiliar Tool for ingest only from a Machine that advertised it and only under an explicit matching policy. Old clients can continue to send built-in usage. Inventory does not change the config revision. Tool filters accept registered or historical IDs. Repeated `tool` values form a union. Each burn point and attribution row has a `by_tool_nanodollars` map. Rounding remainders go to the largest fractional contributions with stable ties.

- `R-CAT-5` [golden, negative]: When the web UI sends `PUT /api/v1/integrations/{id}` with `If-Match`, `enabled`, optional `dirs` and optional custom `manifest`, the Hub shall validate the definition and source settings before replacing either on the Local Machine, reject built-in redefinition, enforce the config conflict rules and preserve unrelated settings.
- `R-ACCT-5` [golden, negative]: When serving `GET /api/v1/billing?month=YYYY-MM`, the Hub shall return account and payer totals for that UTC month, default to the current month, reject invalid months, and expose sanitized connection state, allowances, resets, matched response counts and aggregate discrepancies separately from Usage Events.

Event `provider` and `response_hash` (lowercase SHA-256 of an explicitly supplied provider response ID) are optional. Report matches require this hash plus an assigned account and known matching provider. A report never creates a Session. Reports with no matching event remain separate from local token totals. Compare only an aggregate covering the same month, provider, account and disjoint buckets. Positive residuals are unattributed tokens, negative residuals are discrepancies. No matching scope means no comparison. Monetary values on the billing route are nullable decimal strings in nanodollars.

## Hub Pricing Catalog, Overview & Attribution API (`API`)

- `R-API-11` [golden, lint]: The **Hub** shall initialize its active **Price Catalog** from the **Cached Catalog** or an empty catalog when unavailable, allow replacing it at runtime without restarting, and compute all API-equivalent costs, subscription plan totals, ROI basis points, and percentage shares across HTTP endpoints strictly in integer `u64`/`u128` arithmetic without floating-point operations.
- `R-API-12` [golden, negative]: When `GET /api/v1/overview` is requested with optional repeatable `tool` filters and `range` in `24h`, `7d`, `30d`, `90d`, or `all` (default `30d`), the **Hub** shall respond `200` with exact token totals, API-equivalent cost, resolved subscription plan prices and ROI (`roi_bps`), per-tool summaries, daily burn series, fleet machine summaries, unpriced model diagnostics and `auto_review_estimates` grouped by target model; if `range` is unrecognized, then the **Hub** shall respond `400`.
- `R-API-13` [golden, negative]: When `GET /api/v1/attribution` is requested with `by` in `machine`, `project`, `tool`, `model`, `subagent`, `day` or (Phase 3) `provider` or `account` (default `project`) and optional `range`, repeatable `tool`, `machine_id`, and `subagents` filters, the **Hub** shall respond `200` with exact integer cost, token, share basis points, and per-tool breakdown rows summing to the filtered total; if any query filter parameter is unrecognized, then the **Hub** shall respond `400`.

## Sessions, Traces & Machines API (`API`)

- `R-API-14` [golden, negative]: When `GET /api/v1/sessions` is requested with optional `tool`, `machine_id`, and `q` filters, the **Hub** shall respond `200` with matching **Session** summaries including exact `cost_nanodollars`, `subagent_count`, and `has_traces`; when `GET /api/v1/sessions/{machine_id}/{session_id}` is requested, the **Hub** shall respond `200` with the **Session** summary, nested subagent tree, and ordered step waterfall, or `404` if no matching **Session** exists.
- `R-API-15` [golden, negative]: When `GET /api/v1/traces/search` is requested with `q` and optional `tool`, `machine_id`, `project`, `session_id`, `since_us`, and `until_us` filters, the **Hub** shall respond `200` with ranked FTS5 hits; when `GET /api/v1/traces/sessions/{machine_id}/{session_id}` is requested, the **Hub** shall respond `200` with ordered transcript turns, or `404` if no `trace_chunks` exist for that **Session**.
- `R-API-16` [golden, negative]: When `DELETE /api/v1/traces` receives a valid deletion target (`machine_id`, `project`, `(machine_id, session_id)` with optional `tool`, or `older_than_days >= 1`), the **Hub** shall delete only the matching `trace_chunks`, blobs, and FTS5 entries, preserve all `usage_events` and **Sessions** rows, and respond `200` with `deleted_chunks`, `deleted_sessions`, and `usage_events_preserved = true`; if the request specifies no target, an incompatible combination of targets, `session_id` without `machine_id`, or `older_than_days = 0`, then the **Hub** shall respond `400` and delete nothing.
- `R-API-17` [golden]: When `GET /api/v1/machines` is requested, the **Hub** shall respond `200` with every **Machine** carrying status `"revoked"` when `revoked_at_us` is set, `"online"` when not revoked and `last_seen_at_us` is within `10 minutes` (`600_000_000` microseconds) of the current clock, and `"offline"` otherwise, together with `event_count_24h`, `cost_nanodollars_30d`, `active_tools`, and telemetry metadata.

## SSE Stream, Embedded SPA Fallback & Graceful Shutdown (`API`)

- `R-API-18` [golden]: While a client is connected to `GET /api/v1/stream`, the **Hub** shall stream `text/event-stream` Server-Sent Events emitting `usage_updated` when ingest stores events and with `event_count = 0` for the **Local Machine** when active **Rate Cards** change, `machine_heartbeat` when a **Machine** heartbeats, `config_changed` when `PUT /api/v1/config` or a background **Tokonomi Config** reload activates a new **Revision**, and periodic `ping` events.
- `R-API-19` [golden, negative]: When a request does not match an API route, the **Hub** shall resolve it through `tokonomi_web_assets::resolve_asset(&EmbeddedAssets, path, if_none_match)`, returning `200` with `Content-Type`, `Cache-Control`, `ETag`, and asset bytes on `Found`, `304 Not Modified` with `ETag` and `Cache-Control` on `NotModified`, and `404 Not Found` on `NotFound`, and if a request targets any unknown `/api` or `/api/*` path, then the **Hub** shall respond `404` without serving HTML.
- `R-API-20` [golden]: When `tokonomi_hub::serve` receives a shutdown signal (`SIGINT` or Unix `SIGTERM`), the **Hub** shall stop accepting new connections, finish in-flight requests, and return `Ok(())`.
- `R-API-21` [golden, negative]: While `tokonomi hub serve` is running, the **Hub** shall refresh missing or stale sources in the background at startup and when each source reaches 24 hours since its last successful check, publish the merged **Cached Catalog** without restart, and stop refreshing on shutdown. If a source fails, the **Hub** shall retain its last valid rates and retry that source after one minute, doubling the delay up to one hour until success resets the delay.

## Hub CLI & Embedded Local Collection (`HUB`, `POL`)

- `R-HUB-5` [golden]: When invoked as `tokonomi hub machine list`, the CLI shall print one line per **Machine**, including the **Local Machine**, in creation order with its ID, hostname, and `active` or `revoked`, tab-separated.
- `R-HUB-6` [golden]: When invoked as `tokonomi hub traces reindex`, the CLI shall run `HubStore::reindex` against the configured database and report the indexed and skipped chunk counts and each warning.
- `R-HUB-7` [golden, negative]: When invoked as `tokonomi hub traces delete` with exactly one of `--machine <id>`, `--project <project>`, or `--session <machine_id> <tool> <session_id>`, the CLI shall run `HubStore::delete_traces` for that target and report the number of chunks deleted, and if no valid target is given, then the CLI shall return a usage error and delete nothing.
- `R-HUB-8` [golden, negative]: When invoked as `tokonomi dashboard`, the CLI shall reject it as an unknown subcommand with a non-zero exit status, and `tokonomi --help` shall omit `dashboard`.
- `R-HUB-9` [golden]: While `tokonomi hub serve` is running without `--no-scan` and where `hub.local_collection` is `true` (or omitted), the **Hub** process shall start local collection after binding its HTTP listener, watching configured `sources` against the active `--db` path and sibling **Trace Archive** under the host **Capture Policy** (reloading valid **Tokonomi Config** changes live under `R-LFT-7`), capturing **Usage Events** and **Trace Chunks**, pruning local trace retention (`R-LFT-19`), polling authorized local **Account Connections** (`R-CONN-1` through `R-CONN-4`), and updating **Local Machine** telemetry (`R-LFT-3`), without reading `credentials.json` or sending outbound requests to any remote **Hub**.
- `R-HUB-10` [golden]: Where `--no-scan` is passed to `tokonomi hub serve` or `hub.local_collection` is `false` in **Tokonomi Config** at startup, the **Hub** process shall serve HTTP without starting local collection, without scanning local sources, and without updating **Local Machine** `last_seen_at_us`.
- `R-HUB-11` [golden, negative]: If the **Hub** fails to bind its HTTP listener on startup, then `tokonomi hub serve` shall return an error without starting local collection; while running with local collection active, when `SIGINT` or `SIGTERM` arrives, the **Hub** process shall stop both the HTTP server and local collection and return `Ok(())`.
- `R-HUB-12` [golden, negative]: If the embedded local collector encounters a startup or runtime watcher failure while `tokonomi hub serve` is running, then the **Hub** process shall write the error to `stderr` and continue serving HTTP requests without terminating.
- `R-POL-10` [golden]: When invoked as `tokonomi hub install-service` (with optional `--config`, `--db`, and `--no-scan` flags), the CLI shall install through the `ServiceInstaller` boundary a macOS `launchd` plist (`sh.tokonomi.hub` under `Library/LaunchAgents/sh.tokonomi.hub.plist`) with `RunAtLoad` and `KeepAlive`, or a Linux `systemd --user` unit (`tokonomi-hub.service` under `.config/systemd/user/tokonomi-hub.service`) with `Restart=on-failure`, each executing `tokonomi hub serve` with the configured `--config` and `--db` paths and passing `--no-scan` when `--no-scan` was given.
- `R-POL-11` [golden]: When invoked with `--help`, `-h`, or `help`, the CLI shall list all `hub` subcommands: `serve`, `token create`, `machine list`, `machine revoke`, `traces reindex`, `traces delete`, and `install-service`.
