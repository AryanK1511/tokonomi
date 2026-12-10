# Tokonomi Specification — Hub Trace Ingest, Indexing & Hub CLI

> Scope: how `tokonomi-hub` wires the **Hub Store** (`spec/storage.md`) into the running **Hub**: the `/api/v1/agent/traces/chunks` route, the background trace indexer, and the `tokonomi hub machine list`, `traces reindex`, and `traces delete` commands.
>
> Builds on `spec/auth.md` (agent route authentication), `spec/config.md` (**Collection Policy**), `spec/storage.md` (`HubStore`, `ChunkBlobStore`, FTS5 index), and `spec/agent.md` (Trace Chunk Upload headers). The read and query API used by the web UI (overview, attribution, sessions, trace search routes, SSE stream) and static UI serving are deferred to a later spec.

## Crate Boundaries

- **`tokonomi-hub`**: opens `hub.sqlite` only through `HubStore::open` (no migrations of its own) and keeps blobs in a `LocalFsBlobStore` rooted at the directory that holds `hub.sqlite`.
- **`tokonomi-cli`** (`hub` feature): `tokonomi hub` subcommands.

---

## Trace Chunk Route (`HUB`)

- `R-HUB-1` [golden, negative]: If an authenticated `/api/v1/agent/traces/chunks` request names a Tool absent from the **Machine**'s **Collection Policy** `tools`, then the **Hub** shall respond `200` with the current `collection_policy` and store no blob and no `trace_chunks` row.
- `R-HUB-2` [negative]: If an authenticated trace chunk request with traces enabled lacks any of `X-Tokonomi-Tool`, `X-Tokonomi-Session-Id`, `X-Tokonomi-Source-Hash`, `X-Tokonomi-Seq`, or `X-Tokonomi-Sha256`, or carries an unknown Tool, a non-decimal `seq`, or a `sha256` or **Source Hash** that is not 64 lowercase hexadecimal characters, then the **Hub** shall respond `400` and store nothing.
- `R-HUB-3` [golden, negative]: When an authenticated trace chunk request passes `R-HUB-1` and `R-HUB-2`, the **Hub** shall pass it to `HubStore::put_trace_chunk` with the authenticated **Machine** ID and `parser_version = 1`, and respond `200` with the current `collection_policy` for `Stored` or `AlreadyStored`, `409` for `Conflict`, and `400` for `ChecksumMismatch`.

---

## Trace Indexer (`HUB`)

- `R-HUB-4` [golden]: While `tokonomi hub serve` is running, the **Hub** shall call `HubStore::index_pending` on a background thread once every `5` seconds, so a stored **Trace Chunk** becomes searchable without a request.

---

## Hub CLI (`HUB`)

- `R-HUB-5` [golden]: When invoked as `tokonomi hub machine list`, the CLI shall print one line per **Machine** in creation order with its ID, hostname, and `active` or `revoked`, tab-separated.
- `R-HUB-6` [golden]: When invoked as `tokonomi hub traces reindex`, the CLI shall run `HubStore::reindex` against the configured database and report the indexed and skipped chunk counts and each warning.
- `R-HUB-7` [golden, negative]: When invoked as `tokonomi hub traces delete` with exactly one of `--machine <id>`, `--project <project>`, or `--session <machine_id> <tool> <session_id>`, the CLI shall run `HubStore::delete_traces` for that target and report the number of chunks deleted, and if no valid target is given, then the CLI shall return a usage error and delete nothing.
