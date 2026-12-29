# Tokonomi Specification — Store: Tokonomi Store, Trace Pipeline & Trace Archive

> The **Agent** and **Hub** on one **Machine** share a **Tokonomi Store** and **Trace Archive**. See [ADR 0008](../docs/adr/0008-diesel-for-the-tokonomi-store.md) for the storage decision and [Hub](hub.md) for HTTP responses and enrollment.

## Storage boundaries and history

`crates/core` owns trace chunking, export, compression and transcript extraction. `crates/store` owns database initialization, atomic capture, sync state, ingest, account and machine records, session queries, indexing, search and deletion. The on-disk **Trace Archive** stays next to the database.

- `R-DB-1` [lint, golden]: The **Agent**, CLI and **Hub** shall access Tokonomi’s SQLite database through `crates/store` using Diesel with a single set of embedded migrations, starting with one fresh v1 schema. **Integrations** may use rusqlite for read-only access to external tool databases.
- `R-DB-2` [golden, negative]: When opening a v1 database, the **Tokonomi Store** shall apply pending migrations in order once, preserve existing data and identity on reopen and roll back a failed migration before returning an error.
- `R-DB-3` [negative]: If an existing database has a pre-release, unknown or newer schema, then the **Tokonomi Store** shall refuse to open it without changing its contents. Resetting pre-release data is an explicit development operation outside startup.
- `R-HIST-2` [golden]: Where an **Integration** is disabled, removed or absent on the **Hub**, the store shall retain its **Tool** ID and include its history in filtered and overall queries independently of installed parsers.

## Hub Owner and Browser Sessions

- `R-IDENTITY-1` [golden, negative]: When completing setup, the **Tokonomi Store** shall consume the **Setup Code** and create the sole **Hub Owner** in one transaction. Concurrent attempts with the same valid code shall yield exactly one owner and one successful sign-in. A failed transaction shall preserve the prior state.
- `R-IDENTITY-2` [golden, negative]: The **Tokonomi Store** shall persist only salted Argon2id password hashes with a fresh random salt per password and SHA-256 digests of **Setup Codes** and **Browser Session** credentials. Session identifiers exposed for revocation shall not grant access.
- `R-IDENTITY-3` [golden, negative]: When reopening the same v1 **Tokonomi Store** after restart or upgrade, the **Hub** shall retain the **Hub Owner**, **User ID**, credentials and original **Browser Session** expiry and revocation state without requiring setup again.
- `R-IDENTITY-4` [golden, negative]: When updating the **Hub Owner** account, the **Tokonomi Store** shall preserve **User ID**, activity, settings and **Machine** enrollments including **Machine Secrets**. Password replacement and revocation of all **Browser Sessions** shall commit together or leave both unchanged.

## Formats

- **Source Hash**: 64-character lowercase hexadecimal SHA-256 of the length-prefixed tuple `(tool_id, source_path, file_id, generation_us)`, encoded like `compute_event_id` (each field as a big-endian `u64` byte length followed by its UTF-8 bytes; `file_id` empty when unknown; `generation_us` as decimal text).
- **Blob key**: `traces/<machine_id>/<tool_id>/<source_hash>/<seq:08>.zst`, where `<seq:08>` is `seq` zero-padded to at least 8 decimal digits.
- **Antigravity export line**: `{"table":"steps"|"gen_metadata","idx":<i64>,"fields":<tree>}` or, on decode failure, `{"table":…,"idx":…,"b64":"<standard base64>"}`. `<tree>` is a JSON object keyed by protobuf field number (decimal string) whose values are arrays of entries in wire order: varint → number, fixed32/fixed64 → number, length-delimited → nested `<tree>` when the bytes parse fully as a message, else a string when valid UTF-8, else `{"b64":"…"}`.
- **Oversized line marker**: `{"tokonomi_truncated_line_bytes":<N>}` where `N` is the original line length in bytes excluding the newline.

---

## Tokonomi Store & Local Machine Identity (`LFT`)

- `R-LFT-1` [golden]: When the **Tokonomi Store** opens a database at `tokonomi.sqlite` (default `~/.local/share/tokonomi/tokonomi.sqlite`), the **Tokonomi Store** shall open in WAL mode with `busy_timeout >= 5000` ms, `synchronous = NORMAL`, and `foreign_keys = ON`, create `machines`, `join_tokens`, `usage_events`, `sessions`, `trace_chunks`, `trace_fts`, `source_cursors`, `trace_cursors`, `integration_inventory`, and the repair/rate history tables in that one database when it is new, and ensure exactly one **Local Machine** row exists with `is_local = true`, `secret_hash = NULL`, and a persistent `m_` **Machine** ID.
- `R-LFT-5` [golden, proptest]: When the **Agent** commits a local scan batch to the **Tokonomi Store**, the **Tokonomi Store** shall store each **Usage Event** under the **Local Machine** ID with its resolved **Project**, update the **Sessions** rollup for affected `(machine_id, tool, session_id)` keys, and update `source_cursors` inside one atomic SQLite transaction.
- `R-LFT-20` [golden]: When `tokonomi agent resync` runs, the **Tokonomi Store** shall set `synced_at = NULL` on every `usage_events` row and `synced_at_us = NULL` on every `trace_chunks` row belonging to the **Local Machine** only, leaving remote **Machines**' rows, token counts, blobs, and cursors unchanged.

## Usage Metadata & Cursors (`STOR`)

- `R-STOR-2` [golden, proptest]: When the core merger merges two **Usage Events** with the same event ID, the core merger shall keep a non-empty `project` and `parent_session_id` over an absent or empty one and otherwise keep the value of the event with the later timestamp.
- `R-STOR-38` [golden, differential]: When recording or replaying **Usage Events**, the **Tokonomi Store** shall preserve the optional **Provider** and explicit charge per response under the same local and remote merge rules. A missing value shall not erase a known value, and newer explicit values shall replace older values without adding a second charge.
- `R-STOR-40` [golden, negative, differential]: When repairing historical usage, the **Tokonomi Store** shall replace only records linked to the recovered source history, commit the corrected **Usage Events**, recovered subscription readings, affected **Session** totals and **Source Cursors** together, and preserve unrelated history, enrollment, **Trace Cursors** and the **Trace Archive**. A failed replacement shall leave the prior contribution readable and retryable. Repeating a completed replacement shall have no effect.
- `R-STOR-41` [golden, negative]: When an applicable price changes, the **Tokonomi Store** shall retain the previous rates and the new rates with their sources and first observation times across restarts. Refreshing unchanged data, receiving a 304 or losing access to a catalog shall never advance a price’s first observation time or overwrite past prices.
- `R-STOR-3` [golden]: When the Claude parser emits a **Usage Event**, the Claude parser shall set `project` to the non-empty `cwd` of the source `assistant` record (absent otherwise), and the Claude reader shall populate `parent_session_id` from the parent session directory when a subagent records a distinct `session_id`.
- `R-STOR-4` [golden, proptest]: When the Codex parser reads `session_meta`, the Codex parser shall set `project` from non-empty `payload.cwd` and `parent_session_id` from non-empty `payload.parent_thread_id` on every **Usage Event** of that session, carrying both through the resume checkpoint so incremental and single-pass parses agree.
- `R-STOR-5` [golden]: When the Antigravity parser emits a **Usage Event**, the Antigravity parser shall leave `project` absent and set `parent_session_id` to `1.20["root_cascade_id"]` when it is non-empty and differs from `cascade_id`, otherwise to the conversation summary's non-empty `parent_conversation_id`.
- `R-STOR-7` [golden, proptest]: The **Tokonomi Store** shall never delete a `usage_events` row as a result of marking events synced or resetting sync state.
- `R-STOR-8` [golden]: When a **Trace Cursor** is saved, the **Tokonomi Store** shall persist it in `trace_cursors` independently of `source_cursors`, so saving or resetting either cursor for a `source_path` leaves the other unchanged.
- `R-STOR-9` [golden, negative]: If a traced file has no saved **Trace Cursor**, shrinks below the saved `byte_offset`, or reports a `file_id` different from the saved one, then the trace cursor resolver shall return a cursor with `byte_offset = 0`, `last_row_idx` and `last_meta_idx` absent, `next_seq = 0`, and a new **Source Hash** computed with `generation_us` equal to the supplied current time; otherwise it shall return the saved cursor unchanged.

## Agent Trace Pipeline (`STOR`)

- `R-STOR-10` [golden, proptest]: The core trace module shall compute each **Source Hash** as specified in Formats, so equal inputs give equal hashes and a change to any tuple field gives a different hash.
- `R-STOR-11` [proptest]: When splitting pending JSONL bytes into **Trace Chunks**, the chunker shall emit a chunk whenever pending complete lines total at least `1_048_576` bytes, cutting after the last newline at or below `1_048_576` bytes, never including bytes after the last newline, and reporting consumed bytes equal to the sum of emitted raw chunk lengths.
- `R-STOR-12` [golden]: When a single complete line exceeds `1_048_576` bytes, the chunker shall emit it alone as one chunk if it is at most `16_777_216` bytes, and if it exceeds `16_777_216` bytes, then the chunker shall emit the **Oversized line marker** followed by a newline in its place while consuming the original line.
- `R-STOR-13` [golden]: Where tail flushing is requested, the chunker shall also emit the remaining complete lines below `1_048_576` bytes as one final chunk; the Agent shall request tail flushing only when the source has produced no new bytes for at least `300_000_000` microseconds.
- `R-STOR-14` [golden]: When exporting Antigravity rows for tracing, the Antigravity exporter shall emit one **Antigravity export line** per `steps` row with `idx > last_row_idx` and per `gen_metadata` row with `idx > last_meta_idx`, ordered `steps` then `gen_metadata` by `idx ASC`, each terminated by a newline.
- `R-STOR-15` [golden, negative]: If an Antigravity blob fails to parse as protobuf wire format, then the Antigravity exporter shall emit the `b64` form of that row, record a `ParseWarning`, and continue with the next row.
- `R-STOR-18` [proptest, golden]: When encoding a **Trace Chunk**, the encoder shall compress the bytes produced by `R-STOR-11` through `R-STOR-15` with zstd level 3 and return the compressed bytes and their lowercase hexadecimal SHA-256. Decoding shall reproduce the input byte for byte, including credentials, non-UTF-8 bytes and original line endings.
- `R-STOR-19` [golden]: The core trace module shall format blob keys as specified in Formats.
- `R-STOR-20` [proptest]: While uploading historical backfill chunks, the upload throttle shall return a delay that keeps cumulative compressed bytes at or below `1_048_576` bytes per elapsed second, and while uploading live chunks it shall return zero delay.

## Trace Archive (`STOR`)

- `R-STOR-21` [golden]: When `LocalFsBlobStore::put` stores a key, the blob store shall write the bytes to a temporary file under `<root>/traces/` and atomically link it into the key path without overwriting an existing object, so `get` returns either nothing or the complete bytes.
- `R-STOR-22` [golden, negative]: If `put` targets an existing key, then the blob store shall succeed without writing when the stored bytes are identical, and shall return `AlreadyExists` without modifying the object when they differ.
- `R-STOR-23` [negative]: If a key is not a **Blob key** as specified in Formats (including absolute paths, `..` segments, or empty segments), then every `ChunkBlobStore` method of `LocalFsBlobStore` shall return `InvalidKey` without touching the filesystem.
- `R-STOR-24` [golden]: When `delete` is called, the blob store shall remove the object so `exists` returns false, and shall succeed when the key is already absent.

- `R-TITLE-8` [golden, negative]: The **Tokonomi Store** shall persist titles and pending revisions independently of trace upload acknowledgements, scoped to the owning **Machine**, **Tool**, **Session** and retained **Trace Chunk**. Chunk deletion or expiry shall remove its title and pending changes without altering usage. A title removal shall prevent older names from resurfacing.

## Hub-Side Store Operations (`STOR`)

- `R-STOR-26` [golden, proptest]: When ingesting **Usage Events** for a **Machine**, `TokonomiStore` shall upsert on `(machine_id, event_id)` keeping the maximum of each token bucket and of `timestamp_us` and the merged metadata of `R-STOR-2` and `R-STOR-38`, so re-ingesting any subset leaves stored rows unchanged.
- `R-STOR-27` [proptest, differential]: When an ingest commits, `TokonomiStore` shall update the **Sessions** rollup in the same transaction so each `(machine_id, tool, session_id)` row equals the aggregate of its `usage_events`: summed token buckets, `event_count`, minimum and maximum `timestamp_us`, `is_subagent` true if any event is, and `project` and `parent_session_id` from the earliest event carrying a non-empty value.
- `R-STOR-42` [golden, differential]: When matching copies across **Sessions** or **Machines**, the **Tokonomi Store** shall retain each copy’s history and the order in which the **Hub** first accepted the copies for attribution under `R-API-22`. Replays, retries and repairs of the same response shall preserve that order.
- `R-STOR-28` [negative]: If a **Trace Chunk** upload's compressed bytes do not hash to its declared SHA-256, then `TokonomiStore` shall return `ChecksumMismatch` (HTTP `400`) without writing a blob or a `trace_chunks` row.
- `R-STOR-29` [golden, negative]: When a **Trace Chunk** upload repeats an existing `(machine_id, tool, source_hash, seq)`, `TokonomiStore` shall return `AlreadyStored` (HTTP `200`) if the SHA-256 matches, and if it differs, then `TokonomiStore` shall return `Conflict` (HTTP `409`) leaving the stored blob and row unchanged.
- `R-STOR-30` [golden]: When a new valid **Trace Chunk** upload arrives, `TokonomiStore` shall store the uploaded compressed bytes unchanged under the **Blob key** and then insert its `trace_chunks` row with `session_id`, `sha256`, `blob_key`, `compressed_bytes`, `parser_version`, and `indexed_at_us = NULL` before returning `Stored` (HTTP `200`).
- `R-STOR-31` [golden]: When `index_pending` runs, `TokonomiStore` shall decode each **Trace Chunk** with `indexed_at_us = NULL`, add its prompts, assistant replies, tool calls, and the first `4096` bytes of each tool output to the FTS5 index, and set `indexed_at_us`.
- `R-STOR-32` [golden]: When extracting trace documents, the trace extractor shall map Claude `user` text to `prompt`, `assistant` text to `reply`, `tool_use` to `tool_call`, and `tool_result` to `tool_output`; Codex `response_item` messages with role `user` to `prompt` and role `assistant` to `reply`, `function_call` to `tool_call`, and `function_call_output` to `tool_output`; and every string leaf of an Antigravity `steps` export line to `reply`, skipping lines that fail JSON parsing.
- `R-STOR-33` [proptest, negative]: When searching traces, `TokonomiStore` shall treat the query as plain whitespace-separated terms that must all match, return no hits for an empty query, and return no error for any query text.
- `R-STOR-34` [golden]: When searching traces, `TokonomiStore` shall apply the optional `machine_id`, `tool`, `project`, `session_id`, inclusive `since_us`, and exclusive `until_us` filters, cap results at `200`, and order hits by bm25 rank then `(machine_id, tool, source_hash, seq, doc_ordinal)`, each hit carrying `machine_id`, `tool`, `session_id`, `source_hash`, `seq`, `kind`, `timestamp_us`, and a snippet without markup.
- `R-STOR-35` [golden, negative]: When `reindex` runs, `TokonomiStore` shall clear the FTS5 index and re-index every **Trace Chunk** from the **Trace Archive**, and if a chunk's blob is missing, fails its SHA-256 check, or fails to decompress, then `TokonomiStore` shall skip it, report it with a warning, and continue.
- `R-STOR-36` [golden]: When trace deletion targets a session, a project, or a **Machine**, `TokonomiStore` shall remove the blobs, FTS5 documents, and `trace_chunks` rows of the matched sessions and of all their descendant **Subagent Sessions** within the same **Machine** and **Tool**, leaving `usage_events` and **Sessions** rows unchanged.
- `R-STOR-37` [golden]: The `TokonomiStore` shall delete `usage_events` and **Sessions** rows only through an explicit operation that names them, and shall never delete them as part of trace deletion, indexing, or reindexing.

## Subscription readings

- `R-PLAN-4` [golden, negative]: The **Tokonomi Store** shall assign each reading the profile selected for its **Tool** at the observation time, defaulting to local profile 0. Selecting 0 through 99 shall affect subsequent readings without reassigning earlier ones. Only profiles 1 through 99 may opt into sharing. Duplicate observations with identical tool, profile, duration, reset and observation time shall retain the greater percentage.
- `R-PLAN-5` [golden, negative]: When reporting subscriptions, the store shall exclude future observations and return up to 30 observed reset windows per tool, profile and duration in descending order of latest observation. Each window shall report its latest percentage and maximum observed percentage without summing readings across **Machines**.
