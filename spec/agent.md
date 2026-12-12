# Tokonomi Specification — Agent Runtime, Project Attribution, Event Syncer & Trace Shipper

> Scope: the long-running **Agent** in `tokonomi-agent` (`crates/agent`) and its `tokonomi agent run|status|resync|install-service` wiring in `tokonomi-cli`: live OS filesystem watcher, **Project** attribution, the event push loop, the trace upload loop, and the background service.
>
> Builds on `spec/auth.md` (enrollment, `credentials.json`, transport guard, `HubClient`, heartbeat and `401` handling), `spec/config.md` (**Collection Policy** and redaction), and `spec/storage.md` (**Local Store** **Trace Cursors**, `reset_sync_state`, and the pure trace pipeline in `tokonomi_core::trace`). Those specs own their behavior; this spec only states how the **Agent** composes them. Out of scope: limit windows, calibration, external notifications, and the **Hub** routes that receive these requests.

## Crate Boundaries

- **`crates/agent` (`tokonomi-agent`)**: synchronous runtime (no tokio) holding the **Agent**-side auth client from `spec/auth.md` (re-exported as `tokonomi_cli::agent_auth`), source configuration, the `notify` watcher, the **Project** resolver, `EventSyncer`, `TraceShipper`, status reporting, and the `launchd`/`systemd --user` `ServiceInstaller`.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: argument parsing and wiring for `tokonomi agent run`, `status`, `resync`, and `install-service`.

## Requests

- **Heartbeat**: `POST /api/v1/agent/heartbeat` with body `{}`; the response carries `collection_policy`.
- **Event Ingest**: `POST /api/v1/agent/ingest` with JSON `{"events":[<UsageEvent>...]}`.
- **Trace Chunk Upload**: `POST /api/v1/agent/traces/chunks` with `Content-Type: application/zstd`, the bytes returned by `tokonomi_core::trace::encode_chunk`, and headers `X-Tokonomi-Tool` (Tool ID), `X-Tokonomi-Session-Id`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq` (decimal), and `X-Tokonomi-Sha256` (lowercase hex of the body).

All three carry `Authorization: Bearer <machine_secret>` through `HubClient` (`R-AUTH-23`).

---

## Live OS Filesystem Watcher (`AGNT`)

- `R-AGNT-5` [golden]: When the live watcher starts, the watcher shall register recursive OS filesystem watches for every existing directory returned by `plan_watch_directories`, execute an immediate startup scan, and coalesce incoming OS change notifications through the `300 ms` `Debouncer` before triggering incremental scans of the affected paths.
- `R-AGNT-6` [golden]: While the live watcher is running, the watcher shall trigger a full scan on each `5 minute` periodic interval and immediately upon detecting a wall-clock sleep/wake jump exceeding `30 seconds` relative to monotonic time via `RescanTracker`.
- `R-AGNT-7` [golden, negative]: If one or more configured source directories do not exist when the live watcher starts, then the watcher shall continue watching existing directories without error and shall register newly created missing directories on a subsequent periodic rescan.
- `R-AGNT-8` [golden]: When a shutdown signal is triggered, the live watcher shall stop watching directories, exit the event loop cleanly without error, and return its completed run summary.

---

## Project Attribution Resolver (`AGNT`)

- `R-AGNT-9` [golden, proptest]: When resolving a project from a `cwd`, the project attribution resolver shall walk upward to the nearest `.git` directory or worktree `.git` file and normalize its `remote.origin.url` to `<host>/<owner>/<repo>` with an ASCII-lowercase host and with credentials, port, leading/trailing slashes, and trailing `.git` stripped.
- `R-AGNT-10` [golden]: If a `cwd` has no enclosing `.git` with a `remote.origin.url`, then the project attribution resolver shall fall back to the `~`-normalized directory path relative to the user home directory without matching sibling prefix directories.
- `R-AGNT-11` [golden, negative]: If `cwd` is absent or empty, then the project attribution resolver shall return `None`.
- `R-AGNT-12` [golden]: While resolving repeated queries for the same `cwd`, the project attribution resolver shall serve results from its in-memory cache without re-reading `.git/config` from disk.
- `R-AGNT-13` [golden]: When a subagent session omits `cwd`, the session project tracker shall inherit the resolved project of its parent session while leaving `compute_event_id` unchanged (`INV-2`).

---

## Event Push Syncer (`AGNT`)

- `R-AGNT-14` [golden]: While the **Agent** has loaded credentials but holds no **Collection Policy** in the current process, the event push syncer shall send a heartbeat before any ingest request, and if the heartbeat response carries no `collection_policy`, then the event push syncer shall treat the attempt as failed.
- `R-AGNT-15` [golden, negative]: When draining **Unsynced Events**, the event push syncer shall send batches of at most `500` events whose Tool is in the **Collection Policy** `tools`, ordered by `(timestamp_us, event_id)`, with each event's `project` replaced by its resolved **Project**, and shall mark a batch synced in the **Local Store** only after an HTTP `200` response.
- `R-AGNT-16` [golden, proptest, negative]: If a heartbeat or ingest request fails with a transport error or a status other than `200` or `401`, then the event push syncer shall leave the events unsynced and send no further request until a backoff delay elapses that starts at `1` second, doubles per consecutive failure up to `60` seconds with jitter between `80%` and `120%`, and resets after the next `200`.
- `R-AGNT-17` [golden, negative]: If the **Hub** responds `401`, then the event push syncer shall leave the events unsynced and send no further request for the lifetime of the process, while the **Agent** keeps scanning local sources.

---

## Trace Shipper (`AGNT`)

- `R-AGNT-18` [golden]: When shipping a Claude Code or Codex JSONL source, the trace shipper shall read from the source's **Trace Cursor** `byte_offset`, split the bytes after that offset with `split_jsonl_chunks`, flushing complete lines short of a full chunk only when `should_flush_tail` holds for the file's modification time and never shipping an unterminated final line, skip Codex sources under `archived_sessions`, and advance `byte_offset` and `next_seq` only after every chunk of the pass receives HTTP `200`.
- `R-AGNT-19` [golden]: When shipping an Antigravity conversation database other than `conversation_summaries.db`, the trace shipper shall open it read-only, export the `steps` and `gen_metadata` rows after the cursor's `last_row_idx` and `last_meta_idx` with `export_antigravity_rows`, and advance those indices and `next_seq` only after every chunk of the pass receives HTTP `200`.
- `R-AGNT-20` [golden]: When uploading a trace chunk, the trace shipper shall apply the **Collection Policy** redaction (`redact_with_policy`) to UTF-8 chunks, encode the result with `encode_chunk`, and send it as a Trace Chunk Upload whose session ID is the file stem, or for Codex the trailing 36-character session UUID of the stem.
- `R-AGNT-21` [golden, negative]: If a trace chunk upload fails, then the trace shipper shall keep the persisted **Trace Cursor** at its pre-pass `byte_offset`, row indices, `next_seq`, and **Source Hash**, so the next pass resends the same `seq` values under the same **Source Hash**.
- `R-AGNT-22` [golden, negative]: Where the **Collection Policy** has `traces = false` or omits a Tool, the trace shipper shall send no trace chunk request for that Tool's sources and leave their **Trace Cursors** unchanged.
- `R-AGNT-23` [golden]: While shipping during the startup backfill, the trace shipper shall wait `throttle_delay_us(total_backfill_bytes, elapsed_us, true)` before each upload, and while shipping after a live change it shall not wait.

---

## Lifecycle CLI (`AGNT`)

- `R-AGNT-24` [golden]: When invoked as `tokonomi agent run --once`, the CLI shall scan every configured source whose Tool has `sources.<tool>.enabled = true` into the **Tokonomi Store** and capture its **Trace Chunks** locally regardless of any remote **Collection Policy**, and, if `credentials.json` exists, obtain a **Collection Policy** and upload only the **Unsynced Events** and **Unsynced Chunks** allowed by the effective sync filter (`R-LFT-9`); if `credentials.json` is absent, then the CLI shall send no request.
- `R-AGNT-25` [golden]: When invoked as `tokonomi agent install-service`, the CLI shall install through the `ServiceInstaller` boundary a macOS `launchd` plist (`sh.tokonomi.agent`) with `RunAtLoad` and `KeepAlive`, or a Linux `systemd --user` unit (`tokonomi-agent.service`) with `Restart=on-failure`, each executing `tokonomi agent run` with the given `--config` and `--credentials` paths.
- `R-AGNT-26` [golden]: When invoked as `tokonomi agent status`, the CLI shall report enrollment state (or the credentials error), the **Local Machine**'s **Tokonomi Store** queue counts (total, synced, unsynced), and watched versus missing source directories, as JSON when `--json` is passed.
- `R-AGNT-27` [golden]: When invoked as `tokonomi agent resync`, the CLI shall reset sync state on the configured **Tokonomi Store** as specified in `R-LFT-20` and report the number of **Usage Event** rows reset.
