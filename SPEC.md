# Tokonomi Specification — Local Collection, Queue, Pricing & CLI

> Scope: Vertical Slice 1 (Local Pipeline). Covers `tokonomi-core` (domain model, deterministic event IDs, Claude Code / Codex / Antigravity parsers, deduplication, exact integer pricing & ROI), `tokonomi-store` (sync-ready local SQLite queue, atomic incremental cursors, read-only Antigravity DB reader), and `tokonomi-cli` (filesystem watcher with debounce/periodic/wake rescan, local config, and `tokonomi local` CLI).
>
> Deferred to later specs: Hub HTTP sender (`POST /ingest` & backoff), Hub server, SSE dashboard, and opt-in encrypted archive.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: Pure, sans-IO domain types, SHA-256 deterministic event IDs, incremental JSONL parsers (Claude Code, Codex), Antigravity `gen_metadata`/`steps` protobuf parser, monotonic event merger, and integer nanodollar pricing/ROI engine.
- **`crates/store` (`tokonomi-store`)**: Local SQLite event queue (`synced_at` ready for future Hub sync), atomic cursor/checkpoint store, query aggregations, and read-only Antigravity SQLite conversation reader.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: OS filesystem watcher with debounce, periodic/wake rescan loop, TOML configuration loader, and `tokonomi local` / `tokonomi agent` commands.

## Explicit Non-Goals

- Never proxy or intercept API requests between coding tools and model providers.
- Never require OAuth, provider API keys, or external network access for local collection or `tokonomi local`.
- Never store prompt text, assistant completions, tool inputs, or source code in `UsageEvent` or SQLite.
- Never backfill legacy compressed archives or Codex `archived_sessions`.

---

## Universal Invariants

- `INV-1` [proptest, lint]: All six token buckets in a `UsageEvent` (`input_tokens`, `output_tokens`, `thinking_tokens`, `cache_read_tokens`, `cache_write_5m_tokens`, `cache_write_1h_tokens`) are non-negative and mutually disjoint so total tokens equals their exact sum without double-counting cached input or thinking output.
- `INV-2` [proptest, golden]: Deterministic event IDs are pure functions of `(tool, session_id, native_key)` encoded as 64-character lowercase hexadecimal SHA-256 digests; re-parsing identical input across restarts or machines produces identical event IDs.
- `INV-3` [lint, negative]: `UsageEvent` values and local SQLite tables never store prompt text, assistant message bodies, tool arguments, or source code.
- `INV-4` [lint, proptest]: All cost and ROI calculations use checked or saturating integer arithmetic (`u64`/`u128` nanodollars and basis points) with zero floating-point arithmetic (`f32`/`f64`) in pricing code.
- `INV-5` [proptest, differential]: Re-scanning unchanged log files or re-ingesting previously parsed events into `tokonomi-store` is idempotent: stored row counts and aggregated token totals do not change.
- `INV-6` [proptest]: Merging or upserting events with the same deterministic event ID is monotonic: no token bucket count ever decreases.

---

## Common Model & Deterministic IDs (`CORE`)

- `R-CORE-1` [golden, proptest]: The core ID generator shall compute each event ID as the 64-character lowercase hexadecimal SHA-256 digest of the length-prefixed canonical tuple `(tool_id, session_id, native_key)`.
- `R-CORE-2` [proptest]: When two `UsageEvent` records share the same event ID, the core merger shall retain the element-wise maximum of all six token buckets, keep the latest timestamp, and prefer non-empty model and subagent metadata over empty or unknown values.
- `R-CORE-3` [negative, golden]: If a parsed usage record has zero across all six token buckets, then the core normalizer shall discard it without emitting a `UsageEvent`.

---

## Claude Code Parser (`CL`)

Default source root: `~/.claude/projects/` (overridable via config or CLI).

- `R-CL-1` [golden, proptest]: When multiple `assistant` JSONL records share `(message.id, requestId)`, the Claude parser shall collapse them into one `UsageEvent` retaining the element-wise maximum of all six token buckets (including the highest `output_tokens`).
- `R-CL-2` [golden]: While scanning a Claude project directory, the Claude parser shall traverse `*/subagents/*.jsonl` and mark events from those files, or records with `isSidechain = true` or a non-empty `agentId`, with `is_subagent = true` and populate `subagent_id` when available.
- `R-CL-3` [golden]: When `message.usage.cache_creation` contains `ephemeral_5m_input_tokens` or `ephemeral_1h_input_tokens`, the Claude parser shall map them to `cache_write_5m_tokens` and `cache_write_1h_tokens` respectively; where `cache_creation` is absent or both fields are zero while `cache_creation_input_tokens` is positive, the Claude parser shall map `cache_creation_input_tokens` to `cache_write_5m_tokens`.
- `R-CL-4` [golden]: When `message.usage.output_tokens_details.thinking_tokens` is present, the Claude parser shall populate `thinking_tokens` with that value and set `output_tokens` to `message.usage.output_tokens.saturating_sub(thinking_tokens)`.
- `R-CL-5` [golden, proptest]: When parsing a Claude JSONL file incrementally from a saved byte offset, the Claude parser shall parse only complete newline-terminated lines starting at that offset and advance the cursor to the byte immediately after the last complete newline without consuming a trailing partial line.
- `R-CL-6` [negative, golden]: If a Claude JSONL line fails JSON parsing, is not `type = "assistant"`, has `message.model = "<synthetic>"`, or omits `message.usage`, then the Claude parser shall skip that line, record a `ParseWarning` for malformed JSON, and continue parsing subsequent lines.

---

## OpenAI Codex Parser (`CX`)

Default source root: `~/.codex/sessions/` (overridable via config or CLI; excludes `~/.codex/archived_sessions/`).

- `R-CX-1` [golden]: When reading a Codex rollout JSONL file, the Codex parser shall extract `session_id` from `session_meta` (`payload.id` or `payload.session_id`), track the active `model` from each `turn_context` (`payload.model` or `payload.collaboration_mode.settings.model`), and emit `UsageEvent` records exclusively from `event_msg` records with `payload.type = "token_count"` and non-null `payload.info`, ignoring duplicate `token_usage_record` mirrors.
- `R-CX-2` [golden, proptest]: When `payload.info.last_token_usage` is parsed, the Codex parser shall set `input_tokens = raw.input_tokens.saturating_sub(raw.cached_input_tokens)`, `cache_read_tokens = raw.cached_input_tokens`, `cache_write_5m_tokens = raw.cache_write_input_tokens`, `thinking_tokens = raw.reasoning_output_tokens`, and `output_tokens = raw.output_tokens.saturating_sub(raw.reasoning_output_tokens)` when `last_usage_includes_reasoning` is true or omitted (keeping `output_tokens = raw.output_tokens` when `last_usage_includes_reasoning` is explicitly false).
- `R-CX-3` [golden]: When consecutive `token_count` records in a session report identical `payload.info.total_token_usage`, the Codex parser shall suppress the duplicate snapshot and emit only the first occurrence.
- `R-CX-4` [golden]: When `session_meta` contains a `payload.source` object with a `subagent` field or a non-empty `payload.parent_thread_id`, the Codex parser shall mark all events in that session with `is_subagent = true` and populate `subagent_id` from the subagent label or session ID.
- `R-CX-5` [golden, proptest]: When resuming a Codex rollout file from a saved byte offset and checkpoint state, the Codex parser shall preserve carried-over `session_id`, active `model`, `is_subagent`, `subagent_id`, last `total_token_usage`, and event sequence index so incremental parses produce identical `UsageEvent` records and event IDs to a full single-pass parse.
- `R-CX-6` [negative, golden]: If a Codex JSONL line fails JSON parsing, if `token_count` has `payload.info = null`, or if a rollout file resides under `archived_sessions`, then the Codex parser shall skip malformed or null records (recording a `ParseWarning` on malformed JSON) and exclude `archived_sessions` from active scans.

---

## Antigravity Parser (`AG`)

Default source roots: `~/.gemini/antigravity-cli/conversations/*.db` and Orca-hosted `agy-sessions/*/conversations/*.db` (overridable via config or CLI).

- `R-AG-1` [golden]: When decoding an Antigravity `gen_metadata` protobuf blob, the Antigravity parser shall extract `input_tokens` (field `1.4.2`), `cache_read_tokens` (field `1.4.5`), `thinking_tokens` (field `1.4.10`), `output_tokens` (field `1.4.9`, falling back to `1.4.3.saturating_sub(thinking_tokens)` when `1.4.9` is absent), `model` (field `1.19`, falling back to `1.20["model_enum"]` or `model-<1.3>`), `session_id` (`1.20["cascade_id"]`, falling back to database stem), and native event key (`1.20["request_id"]`, falling back to `1.4.7` or row `idx`).
- `R-AG-2` [golden]: When `1.20["cascade_id"]` differs from non-empty `1.20["root_cascade_id"]`, or the sibling `conversation_summaries.db` records a non-empty `parent_conversation_id` or `nesting_depth > 0`, the Antigravity parser shall mark emitted events with `is_subagent = true` and set `subagent_id` to `cascade_id`.
- `R-AG-3` [golden]: When resolving an event timestamp for a `gen_metadata` row, the Antigravity parser shall decode the protobuf timestamp from the linked `steps.metadata` row referenced by top-level field `2` step indices (preferring completion timestamp field `8`, then creation timestamp field `1`), falling back to the conversation summary timestamp or file modification timestamp when unavailable.
- `R-AG-4` [golden, negative]: If an Antigravity `gen_metadata` row contains no token fields or malformed protobuf bytes, then the Antigravity parser shall ignore that row (recording a `ParseWarning` on malformed protobuf) without emitting a `UsageEvent` or failing the scan.
- `R-AG-5` [golden, proptest]: When scanning an Antigravity conversation SQLite database incrementally, the Antigravity reader shall open the database read-only, query only `gen_metadata` rows with `idx > last_processed_idx` ordered by `idx ASC`, and advance the cursor to the highest processed `idx`.

---

## Pricing Engine & ROI (`PR`)

- `R-PR-1` [lint, proptest, differential]: The pricing engine shall compute token costs in integer nanodollars using `u128` intermediate arithmetic from rates specified in integer microdollars per 1,000,000 tokens, rounding half-up (`(picodollars + 500) / 1_000`) without floating-point operations.
- `R-PR-2` [golden, proptest]: Where a model alias is configured, the pricing engine shall resolve aliases iteratively (terminating with a bounded cycle check) before looking up rates; where a rate override is configured for the resolved model, the pricing engine shall select the override over the built-in price table.
- `R-PR-3` [golden, negative]: If a resolved model is not present in rate overrides or the built-in price table, then the pricing engine shall return `cost_nanodollars = 0` and record the model in `unpriced_models` and `unpriced_events` without failing the query.
- `R-PR-4` [golden, proptest]: When computing subscription ROI for a tool or overall summary, the pricing engine shall compute `roi_bps = (api_cost_nanodollars * 10_000) / plan_price_nanodollars` in integer arithmetic; if `plan_price_nanodollars` is zero or unconfigured, then the pricing engine shall return `None` for ROI.
- `R-PR-5` [golden]: When pricing an aggregated query (pricing on read), the pricing engine shall sum raw token counts per model first and apply the price table to the summed totals so changing rates or aliases reprices historical usage without rewriting stored events.

---

## Local SQLite Queue & Cursor Store (`ST`)

- `R-ST-1` [golden, proptest]: When upserting a `UsageEvent` into the local SQLite queue, the store shall insert new `event_id` rows with `synced_at = NULL`, and on conflict with an existing `event_id` shall update each token bucket to `MAX(existing, incoming)`, update `timestamp` to `MAX(existing, incoming)`, and reset `synced_at = NULL` whenever any token bucket increases (preserving `synced_at` when no token bucket increases).
- `R-ST-2` [golden, proptest]: When committing a source scan batch, the store shall persist all parsed `UsageEvent` upserts and the updated source cursor (`source_path`, `file_id`, `byte_offset`, `last_row_idx`, opaque checkpoint JSON) in one atomic SQLite transaction so a failure mid-batch commits neither partial events nor an advanced cursor.
- `R-ST-3` [golden, negative]: If a tracked JSONL file shrinks below its saved `byte_offset` or its file identity changes due to rotation or replacement, then the scanner shall reset that file's cursor to offset `0` with empty checkpoint state and re-parse from byte `0`.
- `R-ST-4` [golden]: The store shall open the local SQLite database in WAL mode with `busy_timeout >= 5000` ms and `synchronous = NORMAL` so concurrent readers (`tokonomi local`) and writers (the watcher) operate without returning `SQLITE_BUSY` under contention.
- `R-ST-5` [golden, proptest]: When querying the local queue with optional filters (`since`, `until`, `tool`, `model`, `subagent_filter`), the store shall return exact aggregated raw token counts grouped by `(tool, model, is_subagent)` or UTC day, and shall expose unsent batches (`synced_at IS NULL` ordered by `(timestamp, event_id)`) plus `mark_synced` for the future Hub sender.

---

## Watcher, Debounce & Periodic Rescan (`WT`)

- `R-WT-1` [golden, proptest]: When filesystem change notifications arrive for watched tool log directories, the watcher shall coalesce bursts within a configurable debounce window defaulting to `300 ms` before triggering an incremental scan of the affected sources.
- `R-WT-2` [golden]: While running, the watcher shall execute a full scan of all configured tool log directories on startup, on a configurable periodic interval defaulting to `5 minutes`, and immediately upon detecting a sleep/wake clock jump where wall-clock elapsed time exceeds monotonic elapsed time by more than `30 seconds`.
- `R-WT-3` [negative, golden]: If one or more configured tool log directories do not exist when the watcher starts, then the watcher shall continue watching existing directories without exiting and shall begin scanning missing directories once they appear on a subsequent periodic rescan.

---

## Local CLI & Configuration (`CLI`)

- `R-CLI-1` [golden]: When invoked as `tokonomi local`, the CLI shall scan configured local log directories into the SQLite queue (unless `--no-scan` is passed), query the queue, apply active pricing and plan configuration, and print a deterministic summary with per-tool tokens, API-equivalent cost, plan price, ROI, and unpriced model warnings.
- `R-CLI-2` [golden]: Where `--json` is passed to `tokonomi local`, the CLI shall output deterministic JSON containing raw token totals, exact integer `cost_nanodollars`, formatted USD strings, `roi_bps`, breakdowns for the requested `--by` grouping (`tool`, `model`, `subagent`, or `day`), and `unpriced_models`.
- `R-CLI-3` [golden]: Where filter flags (`--since`, `--until`, `--month`, `--tool`, `--subagents-only`, `--exclude-subagents`) are passed to `tokonomi local`, the CLI shall restrict the local queue query to matching UTC timestamps, tools, and subagent flags.
- `R-CLI-4` [golden, negative]: If the default config file (`~/.config/tokonomi/config.toml`) does not exist, then the CLI shall run with built-in defaults; if an explicit `--config <path>` file is missing or contains invalid TOML, then the CLI shall exit with a non-zero status code and write a descriptive error to `stderr`.
