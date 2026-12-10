# Tokonomi Specification — Agent Runtime, Project Attribution, Event Syncer & Trace Shipper

> Scope: `tokonomi-agent` (`crates/agent`) and CLI onboarding/lifecycle wiring in `tokonomi-cli` (`crates/cli`). Covers JSON agent configuration, `0600` credentials and HTTPS transport guard, live OS filesystem watcher (`notify` + `Debouncer` + `RescanTracker` + missing-directory recovery), project attribution resolver, outbound Event Push Syncer with exponential backoff and Collection Policy caching, redacted zstd Trace Shipper with backfill token-bucket throttling, and `tokonomi join` / `tokonomi agent run|status|resync`.
>
> Out of scope: limit windows, calibration, external notifications, and Hub server implementation.

## Crate Boundaries

- **`crates/agent` (`tokonomi-agent`)**: Synchronous agent runtime (no tokio), JSON config and `0600` credentials persistence, HTTPS transport guard and `HubTransport` trait, live `notify` watcher wired to `Debouncer`/`RescanTracker`/`plan_watch_directories`, project attribution resolver and parent-session tracker, outbound `EventSyncer` with exponential backoff and `CollectionPolicy`, `TraceShipper` with layered redaction, zstd level 3 compression, Antigravity SQLite export, and backfill token-bucket throttle, plus `launchd`/`systemd --user` `ServiceInstaller`.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: Minimal CLI wiring for `tokonomi join`, `tokonomi agent run`, `tokonomi agent status`, and `tokonomi agent resync`, delegating core agent logic to `tokonomi-agent`.

## Endpoints & Formats

- **Enroll**: `POST /api/v1/enroll` with JSON `{"join_token":"tkj_...","hostname":"..."}` returning `200`/`201` JSON `{"machine_id":"...","machine_secret":"tks_...","collection_policy":...}`.
- **Event Ingest**: `POST /api/v1/ingest` with `Authorization: Bearer <machine_secret>` and JSON `{"machine_id":"...","events":[...]}` (at most `500` events ordered by `(timestamp_us, event_id)`), returning `200 OK` (with optional `collection_policy`).
- **Trace Chunk Upload**: `POST /api/v1/traces/chunks` with `Authorization: Bearer <machine_secret>`, compressed zstd level 3 body, and metadata headers `X-Tokonomi-Tool`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq`, `X-Tokonomi-Sha256`, and `X-Tokonomi-Machine-Id`.
- **Source Hash**: 64-character lowercase hexadecimal SHA-256 of the length-prefixed tuple `(tool_id, source_path, file_id, generation_us)`.
- **Oversized Line Marker**: `{"tokonomi_truncated_line_bytes":<N>}\n` where `N` is the original line length in bytes excluding the newline.

---

## Configuration, Credentials & Transport Guard (`AGNT`)

- `R-AGNT-1` [golden, negative]: If the default agent JSON config file (`~/.config/tokonomi/config.json`) does not exist, then the agent config loader shall return built-in defaults; if an explicit config path is missing or contains invalid JSON, then the agent config loader shall return an error without starting collection.
- `R-AGNT-2` [golden, proptest, negative]: If a Hub URL does not use `https://` and is not an `http://` URL whose host is `127.0.0.1`, `localhost`, or `[::1]`, then the transport guard shall refuse to send any join token or machine secret without issuing an HTTP request unless `--allow-insecure-http` is enabled.
- `R-AGNT-3` [golden, negative]: When persisting `credentials.json`, the credentials store shall write `hub_url`, `machine_id`, and `machine_secret` atomically via a temporary file renamed into place with Unix mode `0600`; if an existing `credentials.json` grants any group or other permission bits, then the credentials store shall refuse to load it and return an error instructing the user to run `chmod 600`.
- `R-AGNT-4` [negative]: The credentials type shall redact `machine_secret` in its debug representation so secrets never appear in diagnostic output.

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

## Event Push Syncer & Collection Policy (`AGNT`)

- `R-AGNT-14` [golden, proptest]: When draining **Unsynced Events**, the event push syncer shall fetch batches of at most `500` events ordered by `(timestamp_us, event_id)`, send each batch via `POST /api/v1/ingest` with `Authorization: Bearer <machine_secret>`, and mark those events synced in the **Local Store** only upon receiving HTTP `200 OK`.
- `R-AGNT-15` [golden, proptest, negative]: If `POST /api/v1/ingest` fails with a transport error or HTTP `5xx` status, then the event push syncer shall leave the batch unsynced and schedule retries with exponential backoff bounded between `1 second` and `60 seconds` with jitter, resetting the backoff after the next `200 OK`.
- `R-AGNT-16` [golden, negative]: If `POST /api/v1/ingest` returns HTTP `401`, then the event push syncer shall leave the batch unsynced, stop all further Hub sync retries for the lifetime of the process, and allow local log scanning to continue uninterrupted.
- `R-AGNT-17` [golden]: When a Hub response includes a Collection Policy, the agent shall update its active Collection Policy immediately, persist it to disk so subsequent restarts honor it offline, and apply its `traces_enabled`, `extra_patterns`, and `backfill_rate_limit_bytes_per_sec` settings.
- `R-AGNT-18` [golden]: The default Collection Policy shall enable trace shipping (`traces_enabled = true`) with a `1_048_576` bytes-per-second backfill cap and an empty `extra_patterns` list.

---

## Trace Shipper (`AGNT`)

- `R-AGNT-19` [golden, proptest]: When splitting Claude or Codex JSONL trace bytes into chunks, the trace chunker shall split strictly on newline boundaries targeting `1_048_576` uncompressed bytes per chunk without consuming trailing incomplete lines, emit a single complete line exceeding `1_048_576` bytes alone up to `16_777_216` bytes, and replace any single line exceeding `16_777_216` bytes with the oversized line marker while consuming the original line.
- `R-AGNT-20` [golden, negative]: When exporting an Antigravity conversation SQLite database for trace shipping, the trace shipper shall open the database read-only and incrementally export `steps` rows with `idx > last_step_idx` and `gen_metadata` rows with `idx > last_meta_idx` ordered by `idx ASC` into newline-delimited JSONL, falling back to a base64 JSON line and recording a warning if a protobuf blob is malformed.
- `R-AGNT-21` [golden, proptest]: The trace redactor shall, before compression, replace with `[REDACTED]` all known provider and SaaS secret prefixes (`tkj_`, `tks_`, `sk-ant-`, `sk-`, `sk-proj-`, `AIza`, `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`, `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-`, `sk_live_`, `rk_live_`, `AKIA`, `ASIA`), PEM private key blocks, `Bearer` and `Basic` authorization credentials, URL passwords, environment assignments whose variable name contains `KEY`, `TOKEN`, `SECRET`, or `PASSWORD`, and any configured `extra_patterns`, while remaining idempotent and preserving newline counts.
- `R-AGNT-22` [golden, proptest]: When encoding a trace chunk, the trace shipper shall redact the raw bytes before compressing them with zstd level 3 and return the lowercase 64-character hexadecimal SHA-256 of the compressed payload so decompressing the payload yields the exact redacted bytes.
- `R-AGNT-23` [golden, proptest]: While shipping historical backfill trace chunks, the token-bucket throttle shall enforce a sustained compressed-byte rate cap of `1_048_576` bytes per second, and while shipping live trace chunks it shall return zero delay without depleting the backfill bucket.
- `R-AGNT-24` [golden, negative]: When uploading a trace chunk, the trace shipper shall send `POST /api/v1/traces/chunks` with `Authorization: Bearer <machine_secret>`, `sha256`, `tool`, `source_hash`, and `seq`, advance the trace cursor and increment `seq` only on HTTP `200 OK`, stop trace uploads on HTTP `401`, and skip trace shipping while `CollectionPolicy.traces_enabled` is `false`.
- `R-AGNT-25` [golden, negative]: If a traced source file is truncated below its saved byte offset or replaced with a different file identity, then the trace shipper shall rotate `source_hash` using the current generation timestamp, reset `byte_offset` and `seq` to `0`, and resume shipping from byte `0`.

---

## Onboarding & Lifecycle CLI (`AGNT`)

- `R-AGNT-26` [golden, negative]: When `tokonomi join <url> --token <tkj_...>` succeeds against `POST /api/v1/enroll`, the CLI shall persist `credentials.json` with mode `0600` and install the platform background service unless `--no-service` is passed; if enrollment fails, if the URL violates the HTTPS transport guard, or if `credentials.json` already exists without `--force`, then the CLI shall return an error and leave `credentials.json` absent or unchanged.
- `R-AGNT-27` [golden]: When generating platform background service definitions, the service installer shall emit a valid macOS `launchd` XML plist (`sh.tokonomi.agent`) executing `tokonomi agent run` with `RunAtLoad` and `KeepAlive`, and a valid Linux `systemd --user` unit (`tokonomi-agent.service`) executing `tokonomi agent run` with restart-on-failure, installing and activating the service through the `ServiceInstaller` boundary.
- `R-AGNT-28` [golden]: When invoked as `tokonomi agent status`, the CLI shall report enrollment state, local queue counts (total, synced, unsynced), cached Collection Policy settings, and watched versus missing source directories, supporting `--json` for structured output.
- `R-AGNT-29` [golden]: When invoked as `tokonomi agent resync`, the CLI shall reset `synced_at = NULL` for all rows in `usage_events`, return the count of rows reset, and leave all token counts, event metadata, and source cursors unchanged.
