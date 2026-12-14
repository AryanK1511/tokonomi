# Tokonomi Specification — Store: Tokonomi Store, Trace Pipeline & Trace Archive

> Scope: the single **Tokonomi Store** (`tokonomi.sqlite`) shared by the **Agent** and **Hub** on one **Machine**, its **Local Machine** identity, the pure trace pipeline in `tokonomi-core` (**Source Hash**, chunking, Antigravity export, redaction, compression, upload throttle), the **Trace Archive** behind the `ChunkBlobStore` trait (`traces/` next to the database), and the Hub-side ingest, index, search, and deletion operations of `HubStore` in `tokonomi-hub-store`.
>
> Bound to public crate boundaries only. `machines` and `join_tokens` behavior is owned by `spec/hub.md`. HTTP route wiring lives in `tokonomi-hub` (`spec/hub.md`) and maps `HubStore` outcomes to status codes as stated below. Deferred: S3/R2/MinIO backends.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: `ChunkBlobStore` + `LocalFsBlobStore` and the pure trace chunking, export, compression, extraction, and transcript turn extraction.
- **`crates/store` (`tokonomi-store`)**: the **Tokonomi Store** (`tokonomi.sqlite`) and all its forward-only migrations (`machines`, `join_tokens`, `usage_events`, `sessions`, `trace_chunks`, `trace_fts`, `source_cursors`, `trace_cursors`), **Local Machine** bootstrapping, atomic local capture commits, and remote sync queries scoped to the **Local Machine**.
- **`crates/hub-store` (`tokonomi-hub-store`)**: `HubStore`, which opens the **Tokonomi Store** through `TokonomiStore::open` (creating it when missing) and owns the ingest, **Sessions** rollup, trace chunk, index, search, and deletion rules below. It runs no migrations of its own.

## Integration history · Phase 1

- `R-HIST-1` [golden, differential]: When opening a pre-registry **Tokonomi Store**, the store shall preserve **Usage Events**, **Sessions**, both cursor types, sync state and **Trace Archive** keys across repeated opens without requiring a rescan.
- `R-HIST-2` [golden]: Where an **Integration** is disabled, removed or absent on the **Hub**, the store shall retain its **Tool** ID and include its history in filtered and overall queries independently of installed parsers.

## Formats

- **Source Hash**: 64-character lowercase hexadecimal SHA-256 of the length-prefixed tuple `(tool_id, source_path, file_id, generation_us)`, encoded like `compute_event_id` (each field as a big-endian `u64` byte length followed by its UTF-8 bytes; `file_id` empty when unknown; `generation_us` as decimal text).
- **Blob key**: `traces/<machine_id>/<tool_id>/<source_hash>/<seq:08>.zst`, where `<seq:08>` is `seq` zero-padded to at least 8 decimal digits.
- **Antigravity export line**: `{"table":"steps"|"gen_metadata","idx":<i64>,"fields":<tree>}` or, on decode failure, `{"table":…,"idx":…,"b64":"<standard base64>"}`. `<tree>` is a JSON object keyed by protobuf field number (decimal string) whose values are arrays of entries in wire order: varint → number, fixed32/fixed64 → number, length-delimited → nested `<tree>` when the bytes parse fully as a message, else a string when valid UTF-8, else `{"b64":"…"}`.
- **Oversized line marker**: `{"tokonomi_truncated_line_bytes":<N>}` where `N` is the original line length in bytes excluding the newline.

---

## Tokonomi Store & Local Machine Identity (`LFT`)

- `R-LFT-1` [golden]: When the **Tokonomi Store** opens a database at `tokonomi.sqlite` (default `~/.local/share/tokonomi/tokonomi.sqlite`), the **Tokonomi Store** shall open in WAL mode with `busy_timeout >= 5000` ms, `synchronous = NORMAL`, and `foreign_keys = ON`, create `machines`, `join_tokens`, `usage_events`, `sessions`, `trace_chunks`, `trace_fts`, `source_cursors`, and `trace_cursors` in that one database when it is new, and ensure exactly one **Local Machine** row exists with `is_local = true`, `secret_hash = NULL`, and a persistent `m_` **Machine** ID; if the database records a migration newer than the binary knows, or only migrations from before the **Tokonomi Store** schema, then the **Tokonomi Store** shall return an error without modifying the database.
- `R-LFT-5` [golden, proptest]: When the **Agent** commits a local scan batch to the **Tokonomi Store**, the **Tokonomi Store** shall store each **Usage Event** under the **Local Machine** ID with its resolved **Project**, update the **Sessions** rollup for affected `(machine_id, tool, session_id)` keys, and update `source_cursors` inside one atomic SQLite transaction.
- `R-LFT-20` [golden]: When `tokonomi agent resync` runs, the **Tokonomi Store** shall set `synced_at = NULL` on every `usage_events` row and every `trace_chunks` row belonging to the **Local Machine** only, leaving remote **Machines**' rows, token counts, blobs, and cursors unchanged.

## Usage Metadata & Cursors (`STOR`)

- `R-STOR-2` [golden, proptest]: When the core merger merges two **Usage Events** with the same event ID, the core merger shall keep a non-empty `project` and `parent_session_id` over an absent or empty one and otherwise keep the value of the event with the later timestamp.
- `R-STOR-3` [golden]: When the Claude parser emits a **Usage Event**, the Claude parser shall set `project` to the non-empty `cwd` of the source `assistant` record (absent otherwise) and leave `parent_session_id` absent.
- `R-STOR-4` [golden, proptest]: When the Codex parser reads `session_meta`, the Codex parser shall set `project` from non-empty `payload.cwd` and `parent_session_id` from non-empty `payload.parent_thread_id` on every **Usage Event** of that session, carrying both through the resume checkpoint so incremental and single-pass parses agree.
- `R-STOR-5` [golden]: When the Antigravity parser emits a **Usage Event**, the Antigravity parser shall leave `project` absent and set `parent_session_id` to `1.20["root_cascade_id"]` when it is non-empty and differs from `cascade_id`, otherwise to the conversation summary's non-empty `parent_conversation_id`.
- `R-STOR-7` [golden, proptest]: The **Tokonomi Store** shall never delete a `usage_events` row as a result of marking events synced or resetting sync state.
- `R-STOR-8` [golden]: When a **Trace Cursor** is saved, the **Tokonomi Store** shall persist it in `trace_cursors` independently of `source_cursors`, so saving or resetting either cursor for a `source_path` leaves the other unchanged.
- `R-STOR-9` [golden, negative]: If a traced file has no saved **Trace Cursor**, shrinks below the saved `byte_offset`, or reports a `file_id` different from the saved one, then the trace cursor resolver shall return a cursor with `byte_offset = 0`, `last_row_idx` and `last_meta_idx` absent, `next_seq = 0`, and a new **Source Hash** computed with `generation_us` equal to the supplied current time; otherwise it shall return the saved cursor unchanged.

## Agent Trace Pipeline (`STOR`)

- `R-STOR-10` [golden, proptest]: The core trace module shall compute each **Source Hash** as specified in Formats, so equal inputs give equal hashes and a change to any tuple field gives a different hash.
- `R-STOR-11` [proptest]: When splitting pending JSONL bytes into **Trace Chunks**, the chunker shall emit a chunk whenever pending complete lines total at least `1_048_576` bytes, cutting after the last newline at or below `1_048_576` bytes, never including bytes after the last newline, and reporting consumed bytes equal to the sum of emitted raw chunk lengths.
- `R-STOR-12` [golden, proptest]: When a single complete line exceeds `1_048_576` bytes, the chunker shall emit it alone as one chunk if it is at most `16_777_216` bytes, and if it exceeds `16_777_216` bytes, then the chunker shall emit the **Oversized line marker** followed by a newline in its place while consuming the original line.
- `R-STOR-13` [golden]: Where tail flushing is requested, the chunker shall also emit the remaining complete lines below `1_048_576` bytes as one final chunk; the Agent shall request tail flushing only when the source has produced no new bytes for at least `300_000_000` microseconds.
- `R-STOR-14` [golden]: When exporting Antigravity rows for tracing, the Antigravity exporter shall emit one **Antigravity export line** per `steps` row with `idx > last_row_idx` and per `gen_metadata` row with `idx > last_meta_idx`, ordered `steps` then `gen_metadata` by `idx ASC`, each terminated by a newline.
- `R-STOR-15` [golden, negative]: If an Antigravity blob fails to parse as protobuf wire format, then the Antigravity exporter shall emit the `b64` form of that row, record a `ParseWarning`, and continue with the next row.
- `R-STOR-16` [golden]: The trace redactor shall replace with `[REDACTED]` every `tkj_` or `tks_` token, Anthropic `sk-ant-` key, OpenAI `sk-` or `sk-proj-` key, Google `AIza` key, GitHub `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, or `github_pat_` token, Slack `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, or `xoxs-` token, Stripe `sk_live_` or `rk_live_` key, AWS `AKIA` or `ASIA` access key ID, `Bearer` credential, PEM private key block, and value of an assignment whose variable name contains `KEY`, `TOKEN`, `SECRET`, or `PASSWORD` (case-insensitive), leaving all other bytes unchanged.
- `R-STOR-17` [proptest]: The trace redactor shall be idempotent and shall preserve the number of newline bytes in its input.
- `R-STOR-18` [proptest, golden]: When encoding a **Trace Chunk**, the chunk encoder shall redact the raw bytes, compress them with zstd level 3, and return the compressed bytes with their lowercase hexadecimal SHA-256; decoding the compressed bytes shall return exactly the redacted bytes.
- `R-STOR-19` [golden]: The core trace module shall format blob keys as specified in Formats.
- `R-STOR-20` [proptest]: While uploading historical backfill chunks, the upload throttle shall return a delay that keeps cumulative compressed bytes at or below `1_048_576` bytes per elapsed second, and while uploading live chunks it shall return zero delay.

## Trace Archive (`STOR`)

- `R-STOR-21` [golden]: When `LocalFsBlobStore::put` stores a key, the blob store shall write the bytes to a temporary file under `<root>/traces/` and rename it to the key path, so `get` returns either nothing or the complete bytes.
- `R-STOR-22` [golden, negative]: If `put` targets an existing key, then the blob store shall succeed without writing when the stored bytes are identical, and shall return `AlreadyExists` without modifying the object when they differ.
- `R-STOR-23` [negative]: If a key is not a **Blob key** as specified in Formats (including absolute paths, `..` segments, or empty segments), then every `ChunkBlobStore` method of `LocalFsBlobStore` shall return `InvalidKey` without touching the filesystem.
- `R-STOR-24` [golden]: When `delete` is called, the blob store shall remove the object so `exists` returns false, and shall succeed when the key is already absent.

## Hub-Side Store Operations (`STOR`)

- `R-STOR-26` [golden, proptest]: When ingesting **Usage Events** for a **Machine**, `HubStore` shall upsert on `(machine_id, event_id)` keeping the maximum of each token bucket and of `timestamp_us` and the merged metadata of `R-STOR-2`, so re-ingesting any subset leaves stored rows unchanged.
- `R-STOR-27` [proptest, differential]: When an ingest commits, `HubStore` shall update the **Sessions** rollup in the same transaction so each `(machine_id, tool, session_id)` row equals the aggregate of its `usage_events`: summed token buckets, `event_count`, minimum and maximum `timestamp_us`, `is_subagent` true if any event is, and `project` and `parent_session_id` from the earliest event carrying a non-empty value.
- `R-STOR-28` [negative]: If a **Trace Chunk** upload's compressed bytes do not hash to its declared SHA-256, then `HubStore` shall return `ChecksumMismatch` (HTTP `400`) without writing a blob or a `trace_chunks` row.
- `R-STOR-29` [golden, negative]: When a **Trace Chunk** upload repeats an existing `(machine_id, tool, source_hash, seq)`, `HubStore` shall return `AlreadyStored` (HTTP `200`) if the SHA-256 matches, and if it differs, then `HubStore` shall return `Conflict` (HTTP `409`) leaving the stored blob and row unchanged.
- `R-STOR-30` [golden]: When a new valid **Trace Chunk** upload arrives, `HubStore` shall write its blob under the **Blob key** and then insert its `trace_chunks` row with `session_id`, `sha256`, `blob_key`, `compressed_bytes`, `parser_version`, and `indexed_at_us = NULL` before returning `Stored` (HTTP `200`).
- `R-STOR-31` [golden]: When `index_pending` runs, `HubStore` shall decode each **Trace Chunk** with `indexed_at_us = NULL`, add its prompts, assistant replies, tool calls, and the first `4096` bytes of each tool output to the FTS5 index, and set `indexed_at_us`.
- `R-STOR-32` [golden]: When extracting trace documents, the trace extractor shall map Claude `user` text to `prompt`, `assistant` text to `reply`, `tool_use` to `tool_call`, and `tool_result` to `tool_output`; Codex `response_item` messages with role `user` to `prompt` and role `assistant` to `reply`, `function_call` to `tool_call`, and `function_call_output` to `tool_output`; and every string leaf of an Antigravity `steps` export line to `reply`, skipping lines that fail JSON parsing.
- `R-STOR-33` [proptest, negative]: When searching traces, `HubStore` shall treat the query as plain whitespace-separated terms that must all match, return no hits for an empty query, and return no error for any query text.
- `R-STOR-34` [golden]: When searching traces, `HubStore` shall apply the optional `machine_id`, `tool`, `project`, `session_id`, `since_us`, and `until_us` filters, cap results at `200`, and order hits by bm25 rank then `(machine_id, tool, source_hash, seq, doc_ordinal)`, each hit carrying `machine_id`, `tool`, `session_id`, `source_hash`, `seq`, `kind`, `timestamp_us`, and a snippet without markup.
- `R-STOR-35` [golden, negative]: When `reindex` runs, `HubStore` shall clear the FTS5 index and re-index every **Trace Chunk** from the **Trace Archive**, and if a chunk's blob is missing, fails its SHA-256 check, or fails to decompress, then `HubStore` shall skip it, report it with a warning, and continue.
- `R-STOR-36` [golden]: When trace deletion targets a session, a project, or a **Machine**, `HubStore` shall remove the blobs, FTS5 documents, and `trace_chunks` rows of the matched sessions and of sessions whose `parent_session_id` names a matched session, leaving `usage_events` and **Sessions** rows unchanged.
- `R-STOR-37` [golden]: The `HubStore` shall delete `usage_events` and **Sessions** rows only through an explicit operation that names them, and shall never delete them as part of trace deletion, indexing, or reindexing.
