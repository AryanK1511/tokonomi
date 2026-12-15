# Tokonomi Specification — Hub: Enrollment, Auth, Ingest, Read API & Hub CLI

> Scope: the self-hosted **Hub** in `tokonomi-hub` and its `tokonomi hub` commands: how a remote **Machine** joins and authenticates, how access is revoked, the audit log, the **Agent**-side enrollment and credentials, trace chunk ingest and background indexing, the read/query REST and SSE API, embedded SPA serving, embedded local log collection, signal shutdown, and the background service.
>
> `TokonomiStore` storage rules are in `spec/store.md`; **Tokonomi Config** and **Collection Policy** are in `spec/config.md`; the request formats the **Agent** sends are in `spec/agent.md`; the embedded asset resolver and SPA are in `spec/web.md`. Deferred: rate limiting.

## Crate Boundaries

- `crates/hub` serves the API, embedded dashboard, SSE and audit log. It runs the trace indexer and refreshes the **Price Catalog**. It opens the **Tokonomi Store** through `crates/store`.
- `crates/agent` handles enrollment, credentials, upload and local collection. `crates/cli` starts the requested services and coordinates shutdown.
- **`crates/core` (`tokonomi-core`)**: credential filtering for diagnostics.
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
- `R-AUTH-2` [negative]: The **Hub** shall persist only SHA-256 digests of **Join Tokens** and **Machine Secrets** used for enrollment and authentication. It shall never copy plaintext credentials from these operations into the **Tokonomi Store**.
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
- `R-AUTH-15` [negative]: If a revocation names a `machine_id` that matches no **Machine**, then the **Hub** shall respond `404` and leave `TokonomiStore` unchanged.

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

## Diagnostic credential protection (`AUTH`)

- `R-AUTH-25` [golden, proptest]: When filtering diagnostic text, the credential filter shall replace every `tkj_` or `tks_` prefix followed by one or more base64url characters with `[REDACTED]` and leave all other text unchanged. This filter shall never transform **Trace** content.

## Trace Chunk Route (`HUB`)

- `R-HUB-1` [golden, negative]: If an authenticated `/api/v1/agent/traces/chunks` request names a Tool absent from the **Machine**'s **Collection Policy** `tools`, then the **Hub** shall respond `200` with the current `collection_policy` and store no blob and no `trace_chunks` row.
- `R-HUB-2` [negative]: If an authenticated trace chunk request with traces enabled lacks any of `X-Tokonomi-Tool`, `X-Tokonomi-Session-Id`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq`, or `X-Tokonomi-Sha256`, or carries an unknown Tool, a non-decimal `seq`, or a `sha256` or **Source Hash** that is not 64 lowercase hexadecimal characters, then the **Hub** shall respond `400` and store nothing.
- `R-HUB-3` [golden, negative]: When an authenticated trace chunk request passes `R-HUB-1` and `R-HUB-2`, the **Hub** shall pass it to `TokonomiStore::put_trace_chunk` with the authenticated **Machine** ID and `parser_version = 1`, and respond `200` with the current `collection_policy` for `Stored` or `AlreadyStored`, `409` for `Conflict`, and `400` for `ChecksumMismatch`.

## Trace Indexer & Live Updates (`HUB`, `LFT`)

- `R-HUB-4` [golden]: While `tokonomi hub serve` is running, the **Hub** shall call `TokonomiStore::index_pending` on a background thread every `5` seconds independently of usage ingestion and **Trace** capture, so a stored **Trace Chunk** becomes searchable without a request.
- `R-LFT-21` [golden]: While `tokonomi hub serve` is running, the **Hub** shall run `index_pending` on startup and every `5` seconds across both **Local Machine** and remote **Machine** `trace_chunks`, and shall check SQLite `PRAGMA data_version` on the same loop, broadcasting an SSE `usage_updated` event whenever another SQLite connection or external process commits new data.

## Machine telemetry and store queries (`API`)

- `R-API-2` [golden]: When `TokonomiStore::record_machine_seen` is called for a **Machine**, `TokonomiStore` shall update `last_seen_at_us` and persist each non-empty `os`, `arch`, and `agent_version` value while preserving existing stored values for any omitted or empty metadata field.
- `R-API-3` [golden]: When `TokonomiStore::list_machine_records` is called, `TokonomiStore` shall return every **Machine** record with `machine_id`, `hostname`, `os`, `arch`, `agent_version`, `last_seen_at_us`, `created_at_us`, and `revoked_at_us` ordered by `(created_at_us ASC, machine_id ASC)`.
- `R-API-4` [golden, proptest]: When `TokonomiStore::query_usage_events` is called with optional inclusive `since_us`, exclusive `until_us`, `tool`, `machine_id`, and `subagents` filters, `TokonomiStore` shall return all matching `usage_events` across **Machines** ordered deterministically by `(timestamp_us ASC, machine_id ASC, event_id ASC)`.
- `R-API-5` [golden]: When `TokonomiStore::list_sessions_filtered` is called with optional `tool`, `machine_id`, and case-insensitive substring `q` matching `session_id`, `project` or any recorded model, `TokonomiStore` shall return all matching **Sessions** ordered deterministically by `(last_event_us DESC, machine_id ASC, tool ASC, session_id ASC)`.
- `R-API-6` [golden, negative]: When `TokonomiStore::get_session_detail` is called for `(machine_id, session_id)` and optional `tool`, `TokonomiStore` shall return the **Session** rollup, all descendant subagent **Sessions**, all ordered `usage_events` steps across the **Session** and its descendants, and whether trace chunks exist; if no matching **Session** exists, then `TokonomiStore` shall return `None`.
- `R-API-7` [golden, negative]: When `TokonomiStore::read_session_transcript` is called for `(machine_id, session_id)` and optional `tool`, `TokonomiStore` shall load matching `trace_chunks` ordered by `(source_hash ASC, seq ASC)`, verify each blob's SHA-256 and decompress it via `ChunkBlobStore`, and return ordered transcript turns (prompts, assistant replies, thinking blocks, tool calls, tool outputs, and timestamps); if a chunk blob is missing, fails its SHA-256 check, fails to decompress, or contains malformed JSON lines, then `TokonomiStore` shall skip the corrupt data and continue extracting remaining turns without returning an error, and if no `trace_chunks` exist for the **Session**, then it shall return `None`.
- `R-API-8` [golden]: When `TokonomiStore::delete_traces` is called with a **Session** target omitting `tool` or an `older_than_us` cutoff, `TokonomiStore` shall remove matching `trace_chunks`, blobs, and FTS5 rows (including child subagent **Sessions**) while leaving `usage_events` and **Sessions** rows unchanged.

## Agent Telemetry & Policy Enforcement (`API`)

- `R-API-9` [golden]: When `POST /api/v1/agent/enroll`, `POST /api/v1/agent/heartbeat`, `POST /api/v1/agent/ingest`, or `POST /api/v1/agent/traces/chunks` succeeds for a **Machine**, the **Hub** shall record `last_seen_at_us` and persist any non-empty `os`, `arch`, and `agent_version` telemetry supplied in enroll or heartbeat JSON bodies without clearing previously stored metadata when omitted.
- `R-API-10` [golden, proptest]: When `POST /api/v1/agent/ingest` receives **Usage Events** whose `project` is excluded by the **Machine**'s **Collection Policy** `exclude_projects` under the matching rules of `R-POL-1`, the **Hub** shall discard those **Usage Events** and respond `200` with the current `collection_policy`, while storing events with empty, missing, or non-matching `project` values.
- `R-API-23` [golden, negative, differential]: When accepting an authenticated correction, the **Hub** shall replace only the sending **Machine**’s eligible superseded contribution under `R-STOR-40`. An incomplete correction shall leave the previous totals intact. Repeated corrections or delayed replays of superseded records shall never restore duplicate usage.

## Integration catalog and reporting

- `R-CAT-1` [golden, negative]: When serving `GET /api/v1/integrations`, the **Hub** shall expose IDs, labels, icons, colors, capabilities and per-**Machine** status without credentials, local paths or executable definitions.
- `R-CAT-2` [golden, differential]: When serving overview burn points and attribution breakdowns, the **Hub** shall return values keyed by **Tool** ID, preserving integer totals and including every contributing **Tool** without fixed per-tool fields.

### Fleet discovery

- `R-CAT-3` [golden, negative]: When a non-revoked **Machine** advertises an unfamiliar valid ID, the **Hub** shall associate its display metadata with that **Machine** without installing code, replacing built-in metadata or expanding an explicit **Collection Policy**.
- `R-CAT-4` [golden, negative]: Where policy permits an advertised **Tool**, the **Hub** shall aggregate its **Usage Events** without a local parser, accept heartbeats without inventory and restrict **Trace Chunk** ingest to supported trace formats.

The catalog returns `integrations`, each with display metadata, capabilities and `machines`. `GET /api/v1/integrations/{id}` supplies editable local settings separately from fleet metadata. Historical IDs lacking metadata remain filterable. Only built-in trace readers accept chunks. The Hub accepts an unfamiliar Tool for ingest only from a Machine that advertised it and only under an explicit matching policy. Inventory does not change the config revision. Tool filters accept registered or historical IDs. Repeated `tool` values form a union. Each burn point and attribution row has a `by_tool_nanodollars` map. Rounding remainders go to the largest fractional contributions with stable ties.

- `R-CAT-5` [golden, negative]: When the web UI sends `PUT /api/v1/integrations/{id}` with `If-Match`, `enabled`, optional `dirs` and optional custom `manifest`, the Hub shall validate the definition and source settings before replacing either on the Local Machine, reject built-in redefinition, enforce the config conflict rules and preserve unrelated settings.

## Usage and charges

- `R-ACCT-1` [golden, negative]: When reporting usage, the **Hub** shall distinguish **Tool**, **Provider** and **Model** per event and preserve unknowns without deriving a provider from a model name.
- `R-ACCT-6` [negative]: The **Hub** shall return `404` for `GET /api/v1/billing` and omit plan detection, subscription information and billing methods from integration and session responses.

## Shared activity filters

- `R-RANGE-1` [golden, differential]: When querying overview, attribution, sessions or machine activity, the **Hub** shall apply the same UTC time window to all **Machines**. Use either a rolling `range` (`24h`, `7d`, `30d` by default, `90d`, `all`) or explicit microsecond timestamps `since_us` inclusive and `until_us` exclusive. The UI resolves custom and calendar ranges to exact bounds.
- `R-RANGE-2` [golden, differential]: Where activity filters are present, the **Hub** shall match at the **Usage Event** level, combining repeated values within a dimension by union and different dimensions by intersection. Dimensions are `tool`, `machine_id`, `project`, `model`, `provider` and `subagents`. An empty selection of events yields zero activity totals. Machine inventory and current status remain available.
- `R-RANGE-3` [negative]: If an activity query combines a preset with explicit bounds, supplies only one bound, has a nonpositive duration, or contains an invalid range, interval, filter or `time_zone`, then the **Hub** shall return `400` with the offending parameter.
- `R-RANGE-4` [golden, proptest]: When bucketing activity, the **Hub** shall use `interval=minute|hour|day|week|month|auto` in the **Reporting Time Zone**, align weeks to Monday, and clip each bucket to the query bounds. Each point carries its exact start and exclusive end in UTC. Every selected event belongs to one bucket, including across offset changes and repeated local hours.
- `R-RANGE-5` [golden]: Where `interval` is omitted or `auto`, the **Hub** shall choose minutes through two hours, hours through 24 hours, days through 90 days and months for longer or all-time ranges.

## Hub pricing, overview and attribution API (`API`)

- `R-API-11` [golden, lint]: The **Hub** shall initialize its active **Price Catalog** from the **Cached Catalog** or an empty catalog when unavailable, allow replacing it at runtime without restarting, and compute all API-equivalent costs, **Reported Charges**, and percentage shares across HTTP endpoints strictly in integer `u64`/`u128` arithmetic without floating-point operations.
- `R-API-12` [golden, negative]: When serving `GET /api/v1/overview`, the **Hub** shall return filtered tokens, **API-Equivalent Value** (`cost_nanodollars`), **Reported Charges** (`actual_spend_nanodollars`) under `R-BILL-1`, unpriced counts and models, auto-review estimates, per-tool and machine summaries and a time series with token and value totals per bucket. The same range and filters shall apply to every total under `R-BILL-9`.
- `R-API-13` [golden, negative]: When serving `GET /api/v1/attribution`, the **Hub** shall group matching usage by `project` (default), `machine`, `tool`, `model`, `provider`, `subagent` or `day` and return tokens, integer API-equivalent cost, shares in basis points and per-tool contributions. Unknown values remain in the totals. Unknown groupings or query parameters return `400`.
- `R-API-22` [golden, negative, differential]: When multiple copies share a **Response Identity**, the **Hub** shall credit the original **Machine** and **Session** where recorded origin proves them, otherwise the first copy accepted by the **Hub**. For existing ties with no receipt order it shall use ascending machine ID, session ID and event ID. New origin evidence shall move credit without duplicating it. **Machine** filters shall never transfer credit to another copy.
- `R-API-24` [golden, differential]: When summarizing activity, the **Hub** shall apply `R-API-22` before filtering and grouping, preserve the **Reported Charges** evidence under `R-STOR-38` once and reconcile tokens, charges and **API-Equivalent Value** across Overview, charts, attribution, **Projects**, **Machines** and contributing **Sessions**. Each copy’s session history shall remain accessible and identify where its usage was counted.
- `R-API-25` [golden, negative]: When serving Overview, the **Hub** shall expose filtered tokens and known value by bucket, missing prices and counts, unresolved repairs, and the applied **Rate Cards** by **Model**, source, tier and observation time. The response shall distinguish the last catalog check from the applied price date, identify estimates and reconcile component values to the rounded total.
- `R-DRILL-1` [golden, differential]: When grouping or filtering **Projects**, the **Hub** shall use the normalized Git origin across worktrees and **Machines**, otherwise a path scoped to its **Machine**, otherwise an Unattributed group. Equal display names shall not combine distinct keys.

## Sessions, Traces & Machines API (`API`)

- `R-API-14` [golden, negative]: When serving `GET /api/v1/sessions`, the **Hub** shall return filtered **Session** summaries with tokens, `cost_nanodollars`, unpriced counts, `subagent_count` and `has_traces`. A detail request to `GET /api/v1/sessions/{machine_id}/{session_id}?tool=...` shall return the session summary, descendant tree and ordered steps or `404` for a missing **Session**.
- `R-DRILL-2` [golden, differential]: When listing contributing **Sessions**, the **Hub** shall group each matching event under its highest available ancestor on the same **Machine** and **Tool**, even if only descendants matched. A missing parent leaves its child visible as a root. Cycles shall terminate without dropping or duplicating usage.
- `R-DRILL-3` [golden, differential]: When a chart interval is selected, the **Hub** shall rank groups by descending selected measure (`tokens` or `cost`), breaking ties by machine, tool and session ID. Only matching events within the interval contribute. Root totals shall sum to the selected point for both measures, with rounding residuals assigned by largest fractional remainder and the same tie order. The chart and list shall use the same frozen bounds and allocation for the selected bucket.
- `R-DRILL-4` [golden, negative]: Where a nonblank `q` accompanies a session list request, the **Hub** shall return one group per matching root for case-insensitive session ID, project or model substrings or indexed transcript hits, including child hits. A metadata match shall remain discoverable without a transcript.
- `R-DRILL-5` [golden, negative]: When returning transcript matches, the **Hub** shall include the matching **Session**, snippet and a locator resolving to its exact turn within that session. It shall limit results to the selected scope and label truncated matches. Multiple hits shall not multiply usage. A search with no hits returns an empty list.

For example, a parent uses 100 tokens before the selected hour. During the hour its child uses 60 tokens and an unrelated session uses 40. The point is 100 tokens, with rows of 60 and 40 in that order. Expanding the first row shows the 60-token child. The 100 earlier tokens appear only in the full session history.
- `R-API-15` [golden, negative]: When `GET /api/v1/traces/search` is requested with `q` and optional `tool`, `machine_id`, `project`, `session_id`, `since_us`, and `until_us` filters, the **Hub** shall respond `200` with ranked FTS5 hits; when `GET /api/v1/traces/sessions/{machine_id}/{session_id}` is requested, the **Hub** shall respond `200` with ordered transcript turns, or `404` if no `trace_chunks` exist for that **Session**.
- `R-API-16` [golden, negative]: When `DELETE /api/v1/traces` receives a valid deletion target (`machine_id`, `project`, `(machine_id, session_id)` with optional `tool`, or `older_than_days >= 1`), the **Hub** shall delete only the matching `trace_chunks`, blobs, and FTS5 entries, preserve all `usage_events` and **Sessions** rows, and respond `200` with `deleted_chunks`, `deleted_sessions`, and `usage_events_preserved = true`; if the request specifies no target, an incompatible combination of targets, `session_id` without `machine_id`, or `older_than_days = 0`, then the **Hub** shall respond `400` and delete nothing.
- `R-API-17` [golden]: When `GET /api/v1/machines` is requested, the **Hub** shall respond `200` with every **Machine** carrying status `"revoked"` when `revoked_at_us` is set, `"online"` when not revoked and `last_seen_at_us` is within `10 minutes` (`600_000_000` microseconds) of the current clock, and `"offline"` otherwise, together with telemetry, last contact, active tools, unresolved usage repairs by **Tool**, and the credited event count, tokens and API-equivalent value for the selected activity window. Current enrollment and online status remain independent of historical filters.

## Collection progress

- `R-PROG-2` [golden, negative]: When serving `GET /api/v1/progress`, the **Hub** shall return the **Local Machine** and each enrolled **Remote Machine** with `machine_id`, connection status under `R-API-17`, the last progress update time in UTC microseconds (`updated_at_us`), and a breakdown by **Tool**. Before the first report the timestamp shall be null and the breakdown empty.
- `R-PROG-3` [golden, proptest]: The **Hub** shall report separate `processed` and `total` counts per **Machine** and per **Tool** for usage ingestion and **Trace** capture. Each pass shall count each selected file or database once toward its total and once as processed when its attempt finishes, including unchanged, unavailable or failed sources. Each **Machine** total and processed count shall equal the sum of its **Tool** counts. Counts shall reset independently on the next pass and remain zero for disabled or unsupported work.
- `R-PROG-4` [golden, negative]: The **Hub** shall report search indexing status for each **Tool** from its own indexer and include usage sync and **Trace** sync statuses only for **Remote Machines**. Each stage shall report `disabled` when turned off or unsupported, `running` during work, `error` after a failed attempt until retry and `idle` otherwise. Progress shall omit speeds, time estimates and upload counts.
- `R-PROG-5` [golden, negative]: When the embedded collector advances, the **Hub** shall publish counts and their update time as each source finishes without waiting for pass completion or enrollment.
- `R-PROG-6` [golden, negative]: While a **Remote Machine** is offline, the **Hub** shall retain its last reported counts, sync statuses and update time alongside `offline`. The first progress report after reconnect shall replace the previous report and refresh the timestamp.
- `R-PROG-7` [golden, negative]: When an authenticated heartbeat supplies progress, the **Hub** shall update only the authenticated **Machine** and stamp the report with the **Hub** receipt time. A heartbeat without progress shall leave the prior report and timestamp unchanged.

## SSE Stream, Embedded SPA Fallback & Graceful Shutdown (`API`)

- `R-API-18` [golden]: While a client is connected to `GET /api/v1/stream`, the **Hub** shall stream `text/event-stream` Server-Sent Events emitting `usage_updated` when ingest stores events and with `event_count = 0` for the **Local Machine** when active **Rate Cards** change, `machine_heartbeat` when a **Machine** heartbeats, `config_changed` when `PUT /api/v1/config` or a background **Tokonomi Config** reload activates a new **Revision**, and periodic `ping` events.
- `R-API-19` [golden, negative]: When a request does not match an API route, the **Hub** shall resolve it through the embedded asset resolver in `crates/hub`, returning `200` with `Content-Type`, `Cache-Control`, `ETag`, and asset bytes on `Found`, `304 Not Modified` with `ETag` and `Cache-Control` on `NotModified`, and `404 Not Found` on `NotFound`, and if a request targets any unknown `/api` or `/api/*` path, then the **Hub** shall respond `404` without serving HTML.
- `R-API-20` [golden]: When `tokonomi_hub::serve` receives a shutdown signal (`SIGINT` or Unix `SIGTERM`), the **Hub** shall stop accepting new connections, finish in-flight requests, and return `Ok(())`.
- `R-API-21` [golden, negative]: While `tokonomi hub serve` is running, the **Hub** shall refresh missing or stale sources in the background at startup and when each source reaches 24 hours since its last successful check, publish the merged **Cached Catalog** without restart, and stop refreshing on shutdown. If a source fails, the **Hub** shall retain its last valid rates and retry that source after one minute, doubling the delay up to one hour until success resets the delay.

## Hub CLI & Embedded Local Collection (`HUB`, `POL`)

- `R-HUB-5` [golden]: When invoked as `tokonomi hub machine list`, the CLI shall print one line per **Machine**, including the **Local Machine**, in creation order with its ID, hostname, and `active` or `revoked`, tab-separated.
- `R-HUB-6` [golden]: When invoked as `tokonomi hub traces reindex`, the CLI shall run `TokonomiStore::reindex` against the configured database and report the indexed and skipped chunk counts and each warning.
- `R-HUB-7` [golden, negative]: When invoked as `tokonomi hub traces delete` with exactly one of `--machine <id>`, `--project <project>`, or `--session <machine_id> <tool> <session_id>`, the CLI shall run `TokonomiStore::delete_traces` for that target and report the number of chunks deleted, and if no valid target is given, then the CLI shall return a usage error and delete nothing.
- `R-HUB-8` [golden, negative]: When invoked as `tokonomi dashboard`, the CLI shall reject it as an unknown subcommand with a non-zero exit status, and `tokonomi --help` shall omit `dashboard`.
- `R-HUB-9` [golden]: While `tokonomi hub serve` is running without `--no-scan` and where `hub.local_collection` is `true` (or omitted), the **Hub** process shall start local collection after binding its HTTP listener, watching configured `sources` against the active `--db` path and sibling **Trace Archive** under the host **Capture Policy** (reloading valid **Tokonomi Config** changes live under `R-LFT-7`), running concurrent usage ingestion and **Trace** capture in the same **Hub** process under `R-PASS-1` through `R-PASS-4`, pruning local trace retention (`R-LFT-19`), and updating **Local Machine** telemetry (`R-LFT-3`), without reading `credentials.json` or sending outbound requests to any remote **Hub**.
- `R-HUB-10` [golden]: Where `--no-scan` is passed to `tokonomi hub serve` or `hub.local_collection` is `false` in **Tokonomi Config** at startup, the **Hub** process shall serve HTTP without starting local collection, without scanning local sources, and without updating **Local Machine** `last_seen_at_us`.
- `R-HUB-11` [golden, negative]: If the **Hub** fails to bind its HTTP listener on startup, then `tokonomi hub serve` shall return an error without starting local collection; while running with local collection active, when `SIGINT` or `SIGTERM` arrives, the **Hub** process shall stop both the HTTP server and local collection and return `Ok(())`.
- `R-HUB-12` [golden, negative]: If the embedded local collector encounters a startup or runtime watcher failure while `tokonomi hub serve` is running, then the **Hub** process shall write the error to `stderr` and continue serving HTTP requests without terminating.
- `R-POL-10` [golden]: When invoked as `tokonomi hub install-service` (with optional `--config`, `--db`, and `--no-scan` flags), the CLI shall install through the `ServiceInstaller` boundary a macOS `launchd` plist (`sh.tokonomi.hub` under `Library/LaunchAgents/sh.tokonomi.hub.plist`) with `RunAtLoad` and `KeepAlive`, or a Linux `systemd --user` unit (`tokonomi-hub.service` under `.config/systemd/user/tokonomi-hub.service`) with `Restart=on-failure`, each executing `tokonomi hub serve` with the configured `--config` and `--db` paths and passing `--no-scan` when `--no-scan` was given.
- `R-POL-11` [golden]: When invoked with `--help`, `-h`, or `help`, the CLI shall list all `hub` subcommands: `serve`, `token create`, `machine list`, `machine revoke`, `traces reindex`, `traces delete`, and `install-service`.
