# Tokonomi Specification — Agent: Watcher, Attribution, Local Capture, Sync & Service

> Scope: the long-running **Agent** in `tokonomi-agent` (`crates/agent`) and its `tokonomi agent run|status|resync|install-service` wiring in `tokonomi-cli`: live OS filesystem watcher, **Project** attribution, offline-capable local trace capture, local trace retention, the event and trace sync loops to a remote **Hub**, **Agent** telemetry, signal shutdown, and the background service.
>
> Enrollment, `credentials.json`, the transport guard, and `401` handling are in `spec/hub.md`; **Capture Policy**, **Sync Policy** and **Collection Policy** are in `spec/config.md`; the **Tokonomi Store**, **Trace Cursors**, and the pure trace pipeline are in `spec/store.md`. Out of scope: calibration, and external notifications.

## Crate Boundaries

- `crates/agent` owns local scans, live source reload, the filesystem watcher, **Project** resolution, capture, retention, enrollment, the **Hub** client, sync and service installation. The CLI and the embedded collector use the same independent usage and **Trace** passes.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: argument parsing and wiring for `tokonomi agent run`, `status`, `resync`, and `install-service`, including OS signal wiring.

## Requests

- **Heartbeat** uses `POST /api/v1/agent/heartbeat` with `os`, `arch`, `agent_version`, `progress` and optional `integrations`. The response carries `collection_policy` and may advertise `capabilities.session_titles`.
- **Event Ingest**: `POST /api/v1/agent/ingest` with JSON `{"events":[<UsageEvent>...], "corrections":[...]?}`.
- **Trace Chunk Upload**: `POST /api/v1/agent/traces/chunks` with `Content-Type: application/zstd`, the compressed **Trace Chunk** bytes, and headers `X-Tokonomi-Tool` (Tool ID), `X-Tokonomi-Session-Id`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq` (decimal), and `X-Tokonomi-Sha256` (lowercase hex of the body).
- **Session title update** uses `POST /api/v1/agent/traces/titles` with a JSON body identifying the **Tool**, **Session**, **Source Hash**, chunk sequence, chunk SHA-256, title revision and title text or an explicit removal.

All four carry `Authorization: Bearer <machine_secret>` through `HubClient` (`R-AUTH-23`).

---

## Discovery and collection

- `R-DISC-1` [golden, negative]: When starting or periodically rescanning, the standalone **Agent** and the **Hub**’s embedded collector shall discover all eligible history under `R-INT-10` through `R-INT-12` at registered or configured roots only, including on upgrade with existing cursors and no reset. Both collectors respect disabled **Tools**, the **Capture Policy** and the existing sync rules. The same discovery applies to usage scans by `tokonomi local` before report filters are applied.
- `R-DISC-2` [negative]: If a source fails to open or decode as a supported format, then the **Agent** shall retain its last committed **Source Cursor**, record a redacted error for that **Integration** and continue scanning other sources.
- `R-DISC-3` [golden]: When a scan succeeds, the **Agent** shall update that **Integration**’s last success time and clear its previous error.
- `R-DISC-5` [golden, negative]: When a full scan discovers multiple sources, each pass shall start with the most recently modified files across **Tools**, break ties by **Tool** ID and path, and preserve each reader’s record order. Source modification times affect scheduling only.
- `R-DISC-6` [golden, negative]: While a historical scan is running, the watcher shall process debounced live changes between historical sources without waiting for the entire scan to finish. After each batch of changes, each pass with pending history shall advance at least one historical source before taking another batch.
- `R-DISC-7` [golden, negative]: When revisiting compressed history, each pass shall skip decoding unchanged files it has finished, retry unfinished sources from its last committed cursor and re-evaluate replaced files. A corrupt or incomplete compressed stream shall follow `R-DISC-2` and `R-PASS-7` without marking that source complete or preventing the next source from being processed.
- `R-DISC-8` [golden, negative, differential]: When the first usage scan after upgrade encounters legacy response identities, the scanner shall revisit affected eligible sources even with completed **Source Cursors**, including compressed history. It shall repair usage under `R-STOR-40` without resetting the database or recapturing **Traces**. Subsequent scans shall resume incremental collection.
- `R-DISC-9` [golden, negative]: If a source is missing, unreadable or cannot be linked to old usage with certainty, then the scanner shall retain the affected history, report the unresolved repair by **Tool** locally and in enrolled heartbeats without source paths or contents and retry when evidence becomes available. It shall never add a replacement alongside the old contribution.

### Concurrent collection

- `R-PASS-1` [golden, negative]: When startup, a rescan or a file change triggers collection, the standalone **Agent** and the **Hub**’s embedded collector shall run usage ingestion and eligible **Trace** capture concurrently. Each pass shall continue while the other is blocked or has no pending input.
- `R-PASS-2` [golden, negative]: When a usage batch commits, the **Tokonomi Store** shall expose its **Usage Events** and updated **Session** totals to readers and eligible events to sync immediately. Slow, blocked or failed **Trace** capture or upload shall not delay subsequent usage commits or the enrolled **Agent**’s delivery of eligible events under the existing authentication and retry rules.
- `R-PASS-3` [differential, negative]: When collection resumes after interruption, each collector shall resume usage from the **Source Cursor** and capture from the **Trace Cursor** independently, even if the source has not changed. For unchanged input the resulting events, totals and **Trace Chunks** shall match one uninterrupted run without duplicates. Neither collector shall stage transcript copies between passes.
- `R-PASS-4` [golden, negative]: If a source disappears, is truncated or is replaced before capture can read the original content, then the collector shall issue a diagnostic identifying the affected **Tool** and reporting the missing **Trace** as unavailable, preserve committed usage and existing chunks, and continue with other sources. Replacement content shall follow `R-ST-3` and `R-STOR-9` without filling the gap with bytes from another generation.
- `R-PASS-7` [golden, negative]: If capture encounters a retryable error for one source, then the collector shall report the failure, continue capturing other sources and retry from the last committed **Trace Cursor** on the next eligible pass without requiring new **Usage Events**.
- `R-PASS-8` [golden, differential, negative]: Where an **Integration** supports **Traces** and the **Capture Policy** permits capture, the collector shall apply the same chunking and export rules to decoded history as to live sources. A moved, rotated or compressed copy of the same **Session** on one **Machine** shall contribute only previously uncaptured content, without duplicating search hits or restoring deleted or expired **Trace Chunks**. Repeated text at distinct positions in the original source remains distinct.

### Fleet discovery

- `R-DISC-4` [golden, negative]: When reporting integration inventory in an authenticated heartbeat, the **Agent** shall send only IDs, display names, colors, safe icons, capabilities, last success times and sanitized status codes, excluding paths, mappings, credentials and record contents.

The authenticated heartbeat accepts an optional `integrations` array. Each entry has `id`, `name`, `color`, optional `icon` (inline PNG), `capabilities`, `status` (detected, disabled, missing or error), optional `last_success_us` and `error` (sanitized code). No source path, local mapping, account identifier or response content is inventory. A failed file takes precedence over sibling successes for the pass. Skipped individual records are warnings. Custom events can carry a normalized git remote as **Project** on sync. Local path fallbacks stay local for these Tools.

- `R-SYNC-1` [golden, differential]: When an enrolled **Agent** first connects or reconnects after offline collection, it shall send eligible local history, including pending records captured before enrollment, under the current sync filter. Retried batches shall produce the same usage totals and **Trace Archive** keys as one successful delivery.
- `R-SYNC-2` [golden, negative]: When syncing a **Usage Event**, the **Agent** shall preserve recorded **Provider**, **Model** and explicit charge separately for each response. It shall omit credentials, raw account identifiers, plans, billing methods and locally computed price estimates.
- `R-SYNC-3` [golden, negative]: Where capture or either upload toggle is disabled, the **Agent** shall suppress only the corresponding operation. Changing a toggle shall leave previously stored history intact. Trace upload remains subject to both policies under `R-LFT-9`.
- `R-SYNC-4` [golden, negative, differential]: When repaired history has already synced, the **Agent** shall send eligible corrections with opaque response and replacement identifiers under the current sync filter. While offline or awaiting acknowledgement it shall preserve pending corrections. Retries and reconnects shall yield the same totals as a single delivery under `R-API-23`.

## Live OS Filesystem Watcher (`AGNT`)

- `R-AGNT-5` [golden]: When the live watcher starts, the watcher shall register recursive OS filesystem watches for every existing directory returned by `plan_watch_directories`, execute an immediate startup scan, and coalesce incoming OS change notifications through the `300 ms` `Debouncer` before triggering incremental scans of the affected paths.
- `R-AGNT-6` [golden]: While the live watcher is running, the watcher shall trigger a full scan on each `5 minute` periodic interval and immediately upon detecting a wall-clock sleep/wake jump exceeding `30 seconds` relative to monotonic time via `RescanTracker`.
- `R-AGNT-7` [golden, negative]: If one or more configured source directories do not exist when the live watcher starts, then the watcher shall continue watching existing directories without error and shall register newly created missing directories on a subsequent periodic rescan.
- `R-AGNT-8` [golden]: When a shutdown signal is triggered, the live watcher shall stop watching directories, exit the event loop cleanly without error, and return its completed run summary.

## Local Machine Telemetry (`LFT`, `POL`)

- `R-LFT-3` [golden]: When the **Agent** completes a local scan or periodic tick, the **Agent** shall update `last_seen_at_us`, `hostname`, `os`, `arch`, and `agent_version` on the **Local Machine** row in the **Tokonomi Store**.
- `R-POL-7` [golden]: When the **Agent** sends a `POST /api/v1/agent/enroll` request, the **Agent** shall include `"os"`, `"arch"`, and `"agent_version"` fields matching the target OS, target CPU architecture, and crate version alongside `join_token` and `hostname`.
- `R-POL-8` [golden]: When `EventSyncer` sends a `POST /api/v1/agent/heartbeat` request, `EventSyncer` shall include `"os"`, `"arch"`, and `"agent_version"` fields matching the target OS, target CPU architecture, and crate version in the JSON payload.
- `R-PROG-1` [golden, negative]: While enrolled, the **Agent** shall report current per-**Tool** collection counts and sync statuses in authenticated heartbeats, during collection and on reconnect, even when no uploads are pending or **Trace** capture is blocked. Progress shall contain only **Tool** IDs, counts and statuses.

## Project Attribution Resolver (`AGNT`)

- `R-AGNT-9` [golden, proptest]: When resolving a project from a `cwd`, the project attribution resolver shall walk upward to the nearest `.git` directory or worktree `.git` file and normalize its `remote.origin.url` to `<host>/<owner>/<repo>` with an ASCII-lowercase host and with credentials, port, leading/trailing slashes, and trailing `.git` stripped.
- `R-AGNT-10` [golden]: If a `cwd` has no enclosing `.git` with a `remote.origin.url`, then the project attribution resolver shall fall back to the `~`-normalized directory path relative to the user home directory without matching sibling prefix directories.
- `R-AGNT-11` [golden, negative]: If `cwd` is absent or empty, then the project attribution resolver shall return `None`.
- `R-AGNT-12` [golden]: While resolving repeated queries for the same `cwd`, the project attribution resolver shall serve results from its in-memory cache without re-reading `.git/config` from disk.
- `R-AGNT-13` [golden]: When a subagent session omits `cwd`, the session project tracker shall inherit the resolved project of its parent session while leaving `compute_event_id` unchanged (`INV-2`).

## Local Trace Capture & Retention (`LFT`)

- `R-LFT-11` [golden]: When `TraceCapturer` scans a trace-capable source allowed by the **Capture Policy** (`capture.traces = true`, `sources.<tool>.enabled = true`, resolved **Project** allowed by `exclude_projects` and `exclude_trace_projects`), `TraceCapturer` shall read from `trace_cursors` even when `credentials.json` is absent or the remote **Hub** is unreachable, split chunks with `split_jsonl_chunks` or `export_antigravity_rows` and `should_flush_tail`, encode the unchanged chunk bytes under `R-STOR-18`, write each blob atomically under `traces/<local_machine_id>/<tool>/<source_hash>/<seq:08>.zst`, and commit the `trace_chunks` rows (`synced_at_us = NULL`, `indexed_at_us = NULL`, `captured_at_us = now`, `project`) and updated `trace_cursors` in one SQLite transaction.
- `R-LFT-12` [golden, negative]: If `TraceCapturer` fails while writing a blob or committing the SQLite transaction, then `TraceCapturer` shall leave `trace_cursors` at its pre-pass offset and `next_seq` while preserving the persisted **Source Hash**, so the next pass writes the same `(source_hash, seq)` idempotently without losing or duplicating **Trace Chunks**.
- `R-LFT-13` [golden, negative]: Where `capture.traces = false`, `sources.<tool>.enabled = false`, or a source's resolved **Project** is excluded by `capture.exclude_projects` or `capture.exclude_trace_projects`, `TraceCapturer` shall write no **Trace Chunk** and shall leave that source's **Trace Cursor** unchanged.
- `R-LFT-14` [golden]: When a previously captured coding-tool log file is deleted from disk, the **Agent** shall leave all stored `usage_events`, `sessions`, `trace_chunks`, and **Trace Archive** `.zst` blobs intact so transcripts remain readable locally and uploadable on subsequent remote **Hub** sync.
- `R-LFT-19` [golden]: Where `capture.trace_retention_days` is set to a positive integer `N`, during periodic scans the **Agent** shall delete every **Trace Chunk** belonging to the **Local Machine** with `captured_at_us < now - N days`—removing its `.zst` blob, matching `trace_fts` rows, and `trace_chunks` row regardless of `synced_at_us`—while leaving `usage_events`, `sessions`, `trace_cursors`, and remote **Machines**' chunks unchanged.

## Event Push Syncer (`AGNT`, `LFT`)

- `R-AGNT-14` [golden]: While the **Agent** has loaded credentials but holds no **Collection Policy** in the current process, the event push syncer shall send a heartbeat before any ingest request, and if the heartbeat response carries no `collection_policy`, then the event push syncer shall treat the attempt as failed.
- `R-AGNT-15` [golden, negative]: When draining **Unsynced Events**, the event push syncer shall send batches of at most `500` events allowed by `R-LFT-9`, ordered by `(timestamp_us, event_id)`, carrying the **Project** resolved at capture (omitting non-portable local path fallbacks for custom **Tools**), and shall mark acknowledged events synced in the **Tokonomi Store** only after an HTTP `200` response.
- `R-AGNT-16` [golden, proptest, negative]: If a heartbeat or ingest request fails with a transport error or a status other than `200` or `401`, then the event push syncer shall leave the events unsynced and send no further request until a backoff delay elapses that starts at `1` second, doubles per consecutive failure up to `60` seconds with jitter between `80%` and `120%`, and resets after the next `200`.
- `R-LFT-15` [golden]: When `EventSyncer` drains **Unsynced Events** to a remote **Hub**, `EventSyncer` shall select only rows where `machine_id` equals the **Local Machine** ID and `synced_at IS NULL` allowed by `R-LFT-9`, and shall never upload rows belonging to other **Machines** stored in the same **Tokonomi Store**.

## Trace Syncer (`LFT`)

- `R-LFT-16` [golden]: When `TraceSyncer` drains **Unsynced Chunks** to a remote **Hub**, `TraceSyncer` shall select only `trace_chunks` where `machine_id` equals the **Local Machine** ID and `synced_at_us IS NULL` allowed by `R-LFT-9` ordered by `(captured_at_us ASC, source_hash ASC, seq ASC)`, send each chunk's exact archived `.zst` bytes and stored SHA-256 from the **Trace Archive** without re-reading raw logs or recompressing, apply backfill throttling (`throttle_delay_us`), upload to `POST /api/v1/agent/traces/chunks`, and set `synced_at_us` only after HTTP `200`.
- `R-LFT-18` [golden, negative]: If a local **Unsynced Chunk**'s `.zst` blob is missing from the **Trace Archive** or fails its stored SHA-256 check during sync, then `TraceSyncer` shall record a warning and skip that chunk without failing or stalling subsequent **Unsynced Chunks**.

## Session titles

- `R-TITLE-1` [golden, negative]: When scanning eligible Claude Code or Codex sources under the **Capture Policy**, the **Agent** shall backfill explicit titles for all discoverable retained **Traces** regardless of age and pick up renames without requiring new usage. It shall prefer a custom title over a generated title, strip control characters, limit titles to 200 characters and never derive a title from a prompt.
- `R-TITLE-2` [golden, negative]: When the source confirms removal of a title, the **Agent** shall use the remaining generated title if present or clear the title. Missing, partial, malformed or unreadable source data alone shall leave the saved title unchanged.
- `R-TITLE-3` [golden, negative]: While the current **Hub** has not advertised `capabilities.session_titles = true` on heartbeat, the **Agent** shall retain pending titles across restarts and continue ordinary usage and **Trace** sync without sending titles. A heartbeat advertising support shall enable automatic catch-up without new activity or a manual resync.
- `R-TITLE-4` [golden, negative]: When sending a pending title change, the **Agent** shall require a previously acknowledged local **Trace Chunk**, recheck the **Capture Policy** and `R-LFT-9` before each send, and send only the title update. It shall keep titles out of request headers and diagnostics and never requeue trace bytes for a title change.
- `R-TITLE-5` [golden, negative]: If delivery fails or the response lacks an explicit acknowledgement for the sent revision, then the **Agent** shall retry eligible pending changes with backoff without blocking other sync. A confirmed missing chunk shall retire that update without restoring the chunk. An older acknowledgement shall never clear a newer change.

## Lifecycle CLI (`AGNT`, `POL`)

- `R-AGNT-24` [golden]: When invoked as `tokonomi agent run --once`, the CLI shall run one usage pass over enabled sources concurrently with one **Trace** pass under the **Capture Policy** and wait for both to finish before returning. With credentials it shall obtain the **Collection Policy** and attempt to sync eligible **Usage Events** and **Trace Chunks** under `R-LFT-9` and `R-PASS-2`. Without credentials it shall send no **Hub** request.
- `R-AGNT-25` [golden]: When invoked as `tokonomi agent install-service`, the CLI shall install through the `ServiceInstaller` boundary a macOS `launchd` plist (`sh.tokonomi.agent`) with `RunAtLoad` and `KeepAlive`, or a Linux `systemd --user` unit (`tokonomi-agent.service`) with `Restart=on-failure`, each executing `tokonomi agent run` with the given `--config` and `--credentials` paths.
- `R-AGNT-26` [golden]: When invoked as `tokonomi agent status`, the CLI shall report enrollment state (or the credentials error), the **Local Machine**'s **Tokonomi Store** queue counts (total, synced, unsynced), and watched versus missing source directories, as JSON when `--json` is passed.
- `R-AGNT-27` [golden]: When invoked as `tokonomi agent resync`, the CLI shall reset sync state on the configured **Tokonomi Store** as specified in `R-LFT-20` and report the number of **Usage Event** rows reset.
- `R-POL-9` [golden]: When `tokonomi agent run` receives `SIGTERM` or `SIGINT`, the **Agent** shall trigger its `ShutdownSignal`, stop the live filesystem watcher without error, exit with status `0`, and print its completed run summary.

## Subscription readings

- `R-PLAN-6` [golden, negative]: When upgrading Codex checkpoints that predate limit collection, the **Agent** shall backfill readings from eligible history including completed compressed segments. A failed or incomplete repair shall not advance the scan marker or publish partial readings. A retry shall commit readings with the repair under `R-STOR-40`.
- `R-PLAN-7` [golden, negative]: While usage sync is enabled, the **Agent** shall upload pending readings only for the currently selected sharing profile of each allowed tool, only when the **Hub** advertises support and no project exclusions apply. Batches shall contain at most 100 readings, separate from events and corrections. A missing or mismatched acknowledgement shall leave the readings pending.
