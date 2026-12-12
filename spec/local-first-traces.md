# Tokonomi Specification — Local-First Traces, Unified Store & Unified Config

> Scope: unifying the SQLite database (`tokonomi.sqlite`) and **Trace Archive** (`traces/`) across **Agent** and **Hub**, persistent **Local Machine** identity, unified **Tokonomi Config** (`config.json`) with **Capture Policy** and **Sync Policy**, unified secret redaction, offline-capable local trace capture (`TraceCapturer`), decoupled remote chunk sync (`TraceSyncer`), local trace retention, live local SSE notifications, and `tokonomi dashboard`.
>
> Supersedes the split `tokonomi.sqlite` / `hub.sqlite` storage boundary in `spec/storage.md`, the separate `hub.json` config path in `spec/config.md`, the Hub-coupled `TraceShipper` capture path in `spec/agent.md`, and Hub-filtered source scanning (`R-AGNT-24`, `R-CFG-31`) where specified below. Preserves `spec/auth.md` remote enrollment/bearer authentication, `spec/storage.md` chunk wire/blob formats, and `spec/hub-api.md` dashboard REST/SSE contracts.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: unified secret redactor (combining `R-AUTH-25`, `R-STOR-16`, and `R-CFG-35`–`R-CFG-39`), unified **Tokonomi Config** (`config.json`) parser/validator, **Capture Policy** / **Sync Policy** / **Collection Policy** intersection helpers, `ChunkBlobStore` + `LocalFsBlobStore`, and pure trace chunking/export/compression/extraction + transcript turn extraction.
- **`crates/store` (`tokonomi-store`)**: single unified **Tokonomi Store** (`tokonomi.sqlite`) owning all forward-only migrations (`machines`, `join_tokens`, `usage_events`, `sessions`, `trace_chunks`, `trace_fts`, `source_cursors`, `trace_cursors`), **Local Machine** bootstrapping, atomic local capture commits, and remote sync queries scoped to the **Local Machine**.
- **`crates/agent` (`tokonomi-agent`)**: live `config.json` reload, capture-time **Project** attribution, `TraceCapturer` (offline-safe local capture into the **Tokonomi Store** + **Trace Archive**), local trace retention sweep, `TraceSyncer` (uploads **Unsynced Chunks** from the **Trace Archive** without re-reading raw tool logs), `EventSyncer` scoped to the **Local Machine**, and self-enrollment guard payload (`local_machine_id`).
- **`crates/hub` (`tokonomi-hub`)**: opens the unified **Tokonomi Store** (`tokonomi.sqlite`) and **Tokonomi Config** (`config.json`), rejects self-enrollment (`409`), runs background `index_pending` every `5` seconds across local and remote chunks, and watches SQLite `PRAGMA data_version` to emit SSE `usage_updated` on external local commits.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: unified default paths (`~/.local/share/tokonomi/tokonomi.sqlite`, `~/.config/tokonomi/config.json`), `tokonomi agent resync` resetting both usage events and trace chunks for the **Local Machine**, and `tokonomi dashboard` alias for `tokonomi hub serve`.

---

## Unified Store & Local Machine Identity (`LFT`)

- `R-LFT-1` [golden]: When the **Tokonomi Store** opens a database at `tokonomi.sqlite` (default `~/.local/share/tokonomi/tokonomi.sqlite`), the **Tokonomi Store** shall open in WAL mode with `busy_timeout >= 5000` ms, `synchronous = NORMAL`, and `foreign_keys = ON`, apply embedded forward-only migrations creating `machines`, `join_tokens`, `usage_events`, `sessions`, `trace_chunks`, `trace_fts`, `source_cursors`, and `trace_cursors` in that one database, and ensure exactly one **Local Machine** row exists with `is_local = true`, `secret_hash = NULL`, and a persistent `m_` **Machine** ID; if the database records a migration unknown to the binary, then the **Tokonomi Store** shall return an error.
- `R-LFT-2` [golden, proptest]: When the **Tokonomi Store** migrates an existing database from an earlier `tokonomi.sqlite` or `hub.sqlite` schema, the **Tokonomi Store** shall preserve every existing `usage_events`, `source_cursors`, `trace_cursors`, `machines`, `join_tokens`, `sessions`, and `trace_chunks` row without altering event IDs or token counts, attributing legacy local `usage_events` rows to the **Local Machine** ID.
- `R-LFT-3` [golden]: When the **Agent** completes a local scan or periodic tick, the **Agent** shall update `last_seen_at_us`, `hostname`, `os`, `arch`, and `agent_version` on the **Local Machine** row in the **Tokonomi Store**, and `GET /api/v1/machines` shall include the **Local Machine** with `is_local = true` and status `"online"` when `last_seen_at_us` is within `10 minutes` (`600_000_000` microseconds) and `"offline"` otherwise.
- `R-LFT-4` [golden, negative]: When `POST /api/v1/agent/enroll` includes `local_machine_id` equal to the **Hub**'s own **Local Machine** ID, the **Hub** shall reject the request with HTTP `409` without consuming the **Join Token** or creating a **Machine**; where `local_machine_id` differs or is absent, the **Hub** shall enroll the remote **Machine** with a Hub-assigned `m_` ID while leaving the remote **Machine**'s local ID unchanged.
- `R-LFT-5` [golden, proptest]: When the **Agent** commits a local scan batch to the **Tokonomi Store**, the **Tokonomi Store** shall store each **Usage Event** under the **Local Machine** ID with its resolved **Project**, update the **Sessions** rollup for affected `(machine_id, tool, session_id)` keys, and update `source_cursors` inside one atomic SQLite transaction.

---

## Unified Config, Capture Policy & Sync Policy (`LFT`)

Default path `~/.config/tokonomi/config.json`. Default shape:

```json
{
  "db_path": null,
  "sources": {},
  "watcher": {
    "debounce_ms": 300,
    "rescan_interval_secs": 300,
    "wake_jump_threshold_secs": 30
  },
  "subscriptions": [],
  "capture": {
    "traces": true,
    "exclude_projects": [],
    "exclude_trace_projects": [],
    "redaction": { "enabled": true, "extra_patterns": [] },
    "trace_retention_days": null
  },
  "sync": {
    "usage": true,
    "traces": true
  },
  "hub": {
    "server": { "url": "http://127.0.0.1:7742" },
    "logging": {
      "traces": true,
      "tools": ["claude_code", "codex", "antigravity"],
      "exclude_projects": [],
      "exclude_trace_projects": [],
      "redaction": { "enabled": true, "extra_patterns": [] }
    },
    "machines": {}
  }
}
```

- `R-LFT-6` [golden, negative]: The **Tokonomi Config** parser shall read `~/.config/tokonomi/config.json` with optional `db_path`, `sources`, `watcher`, `subscriptions`, `capture`, `sync`, and `hub` sections using the defaults above when omitted and parsing `sources` under `R-INIT-1` to `R-INIT-4`; if any unknown key, invalid regex in `extra_patterns`, invalid tool name, invalid `hub.server.url`, invalid subscription, or `capture.trace_retention_days = 0` appears, then the config parser shall reject the file with an error naming the offending field.
- `R-LFT-7` [golden, negative]: While running, the **Agent** shall check the SHA-256 **Revision** of the **Tokonomi Config** file before each scan pass and reload valid changes without restarting; if a modified **Tokonomi Config** fails parsing or validation, then the **Agent** shall keep the last valid config active and continue scanning.
- `R-LFT-8` [golden]: When the **Hub** starts or handles `GET /api/v1/config` and `PUT /api/v1/config`, the **Hub** shall read and atomically write the unified **Tokonomi Config** file (default `~/.config/tokonomi/config.json`) with `ETag` and `If-Match` **Revision** checks while preserving Agent-owned fields (`db_path`, `sources`, `watcher`, `capture`, `sync`) and rejecting unknown keys.
- `R-LFT-9` [golden, proptest]: When computing the effective remote sync filter from a **Machine**'s **Tokonomi Config** and a remote **Hub**'s **Collection Policy**, the **Agent** shall allow usage sync only where `sync.usage = true`, `sources.<tool>.enabled = true` and the Tool is in `collection_policy.tools`, and the **Project** is allowed by both `exclude_projects` lists, and shall allow trace sync only where `sync.traces = true`, `collection_policy.traces = true`, `sources.<tool>.enabled = true` and the Tool is in `collection_policy.tools`, and the **Project** is allowed by both `exclude_projects` and `exclude_trace_projects` lists.

---

## Unified Redaction & Local Trace Capture (`LFT`)

- `R-LFT-10` [golden, proptest]: The unified trace redactor in `tokonomi-core` shall apply `R-AUTH-25` unconditionally regardless of `redaction.enabled`, and where `redaction.enabled = true` shall redact every built-in secret pattern (`R-STOR-16` and `R-CFG-35` through `R-CFG-38`) plus every `redaction.extra_patterns` regex, remaining idempotent and preserving the exact number of newline bytes in the input.
- `R-LFT-11` [golden]: When `TraceCapturer` scans a JSONL or Antigravity source allowed by the **Capture Policy** (`capture.traces = true`, `sources.<tool>.enabled = true`, resolved **Project** allowed by `exclude_projects` and `exclude_trace_projects`), `TraceCapturer` shall read from `trace_cursors` even when `credentials.json` is absent or the remote **Hub** is unreachable, split chunks with `split_jsonl_chunks` or `export_antigravity_rows` and `should_flush_tail`, redact with `capture.redaction`, compress with zstd level 3, write each blob atomically under `traces/<local_machine_id>/<tool>/<source_hash>/<seq:08>.zst`, and commit the `trace_chunks` rows (`synced_at = NULL`, `indexed_at_us = NULL`, `captured_at_us = now`, `project`) and updated `trace_cursors` in one SQLite transaction.
- `R-LFT-12` [golden, negative]: If `TraceCapturer` fails while writing a blob or committing the SQLite transaction, then `TraceCapturer` shall leave `trace_cursors` at its pre-pass offset and `next_seq` while preserving the persisted **Source Hash**, so the next pass writes the same `(source_hash, seq)` idempotently without losing or duplicating **Trace Chunks**.
- `R-LFT-13` [golden, negative]: Where `capture.traces = false`, `sources.<tool>.enabled = false`, or a source's resolved **Project** is excluded by `capture.exclude_projects` or `capture.exclude_trace_projects`, `TraceCapturer` shall write no **Trace Chunk** and shall leave that source's **Trace Cursor** unchanged.
- `R-LFT-14` [golden]: When a previously captured coding-tool log file is deleted from disk, the **Agent** shall leave all stored `usage_events`, `sessions`, `trace_chunks`, and **Trace Archive** `.zst` blobs intact so transcripts remain readable locally and uploadable on subsequent remote **Hub** sync.

---

## Decoupled Remote Sync (`LFT`)

- `R-LFT-15` [golden]: When `EventSyncer` drains **Unsynced Events** to a remote **Hub**, `EventSyncer` shall select only rows where `machine_id` equals the **Local Machine** ID and `synced_at IS NULL` allowed by `R-LFT-9`, and shall never upload rows belonging to other **Machines** stored in the same **Tokonomi Store**.
- `R-LFT-16` [golden]: When `TraceSyncer` drains **Unsynced Chunks** to a remote **Hub**, `TraceSyncer` shall select only `trace_chunks` where `machine_id` equals the **Local Machine** ID and `synced_at IS NULL` allowed by `R-LFT-9` ordered by `(captured_at_us ASC, source_hash ASC, seq ASC)`, read each chunk's `.zst` bytes from the **Trace Archive** without reading raw coding-tool logs, apply backfill throttling (`throttle_delay_us`), upload to `POST /api/v1/agent/traces/chunks`, and set `synced_at` only after HTTP `200`.
- `R-LFT-17` [golden]: Where a remote **Hub**'s `CollectionPolicy.redaction` is no stricter than local `capture.redaction` (not enabling redaction when local disabled it, and adding no `extra_patterns` absent from local config), `TraceSyncer` shall upload the stored `.zst` bytes and `sha256` without decompressing; where the remote **Hub** requires stricter redaction, `TraceSyncer` shall decompress in memory, apply the remote **Hub**'s redaction policy, re-compress with zstd level 3 and fresh `sha256`, and upload the re-redacted bytes while leaving the local `.zst` blob and `trace_chunks` row unchanged.
- `R-LFT-18` [golden, negative]: If a local **Unsynced Chunk**'s `.zst` blob is missing from the **Trace Archive** or fails its stored SHA-256 check during sync, then `TraceSyncer` shall record a warning and skip that chunk without failing or stalling subsequent **Unsynced Chunks**.

---

## Retention, Resync, Live Updates & CLI (`LFT`)

- `R-LFT-19` [golden]: Where `capture.trace_retention_days` is set to a positive integer `N`, during periodic scans the **Agent** shall delete every **Trace Chunk** belonging to the **Local Machine** with `captured_at_us < now - N days`—removing its `.zst` blob, matching `trace_fts` rows, and `trace_chunks` row regardless of `synced_at`—while leaving `usage_events`, `sessions`, `trace_cursors`, and remote **Machines**' chunks unchanged.
- `R-LFT-20` [golden]: When `tokonomi agent resync` runs, the **Tokonomi Store** shall set `synced_at = NULL` on every `usage_events` row and every `trace_chunks` row belonging to the **Local Machine** only, leaving remote **Machines**' rows, token counts, blobs, and cursors unchanged.
- `R-LFT-21` [golden]: While `tokonomi hub serve` or `tokonomi dashboard` is running, the **Hub** shall run `index_pending` on startup and every `5` seconds across both **Local Machine** and remote **Machine** `trace_chunks`, and shall check SQLite `PRAGMA data_version` on the same loop, broadcasting an SSE `usage_updated` event whenever an external process commits new data.
- `R-LFT-22` [golden]: When invoked as `tokonomi dashboard` (with optional `--db` and `--config` flags), the CLI shall start the **Hub** server identically to `tokonomi hub serve`, resolving `--db` under `R-INIT-15` when omitted and defaulting `--config` to `~/.config/tokonomi/config.json`.
