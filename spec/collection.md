# Tokonomi Specification — Collection: Parsers, Local Scan, Pricing & `tokonomi local`

> Scope: turning local tool logs into priced **Usage Events**. Covers the domain model, deterministic event IDs, the Claude Code / Codex / Antigravity parsers, deduplication, exact integer pricing and ROI, scan commits and cursors in the **Tokonomi Store**, the scan watcher, and the `tokonomi local` and `tokonomi pricing update` commands.
>
> The database layout lives in `spec/store.md`, the config file in `spec/config.md`, and the long-running **Agent** in `spec/agent.md`.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: Pure, sans-IO domain types, SHA-256 deterministic event IDs, stable **Tool** identifiers, monotonic event merger, and integer nanodollar pricing/ROI engine.
- **`crates/integrations` (`tokonomi-integrations`)**: explicit registry, manifests, icons, shared readers and source-specific decoding including the original JSONL parsers and read-only Antigravity SQLite and protobuf reader.
- **`crates/store` (`tokonomi-store`)**: **Usage Event** upserts, atomic cursor/checkpoint commits and query aggregations over the **Tokonomi Store**.
- `crates/agent` owns scanning, watching, capture and sync. `crates/cli` parses commands, starts processes and renders local reports. `crates/hub` owns HTTP and embedded dashboard assets.

## V1 delivery and acceptance

Each phase has its own testable outcome. Requirements stay in the subsystem that owns the behavior.

| Phase | Outcome | Acceptance check |
| --- | --- | --- |
| 1. Billing and config | One subscription model for the CLI and Hub | Mixed API, subscription and unknown usage, shared fees and exclusions agree across both reports (`R-PAY-3`, `R-BILL-3`, `R-BILL-7`). |
| 2. Storage and crates | Six Rust crates and one SQLite store | Start fresh, reopen through both entry points and build without the Hub (`R-ARCH-1`, `R-DB-1`, `R-DB-2`). |
| 3. Integrations | One registry for local coding tools | Add a fixture reader and switch providers mid-session (`R-INT-3`, `R-INT-8`). |
| 4. Collection and sync | Offline capture and multi-machine reporting | Reconnect and retry without duplicate usage or trace copies (`R-SYNC-1`, `R-STOR-26`, `R-STOR-29`). |
| 5. Sessions and projects | Interval totals, nested sessions and transcript search | Find a child-only match and reconcile a spike across worktrees (`R-DRILL-1` through `R-DRILL-5`). |
| 6. Dashboard | One time selection across five activity pages | Select a spike, inspect a transcript, then return to the same selection (`R-NAV-1`, `R-NAV-3`, `R-VIEW-9`). |

- `R-ARCH-1` [lint, golden]: The Rust workspace shall contain only `core`, `integrations`, `store`, `agent`, `hub` and `cli` under `crates/`. The CLI build without its `hub` feature shall run local and Agent commands without linking the **Hub** or building web assets.

## Integration registry

Keep each built-in **Integration** in one folder under `crates/integrations/src/<id>/` with its manifest, icon and decoder. Cover each advertised capability with redacted success and failure fixtures. Use a single explicit registration in `registry.rs` and share recurring file formats under `sources/`.

- `R-INT-1` [golden, negative]: The registry shall expose one **Integration Manifest** per stable ID with display name, icon, color, capabilities and source defaults, rejecting duplicate built-in IDs and IDs outside `[a-z][a-z0-9_]{0,63}`.
- `R-INT-2` [differential]: When reading the original three **Tools**, the registry-backed scanner shall preserve their wire IDs, event IDs, token buckets, timestamps, **Session** relationships, **Project** attribution, warnings and resumable **Source Cursors** for identical inputs.
- `R-INT-3` [golden, lint]: When a new **Tool** uses an existing source format, its folder and registration shall suffice for discovery, incremental collection, pricing, CLI filtering, policy enforcement, sync, Hub aggregation and web UI display without another tool list, schema column or tool-specific branch outside the registry and integration folders.
- `R-INT-4` [negative]: If an **Integration** lacks a capability, then collection shall omit its unsupported data and continue collecting supported data without synthesizing **Sessions**, token counts or prices.

## Local readers and declarative collection

- `R-INT-5` [golden, negative]: When a custom JSONL record maps a timestamp, **Session** ID, native response ID, **Model** and token counts, the shared reader shall apply built-in normalization, deterministic IDs, cursor commits and pricing, retaining optional **Provider** and **Project** mappings.
- `R-INT-6` [negative]: If a complete record lacks required fields or contains invalid counts, then the declarative reader shall report its location without record content, skip it and continue, leaving an incomplete trailing line for the next pass.

- `R-INT-7` [golden, negative, differential]: When importing additional local formats, the scanner shall count only measured usage with stable response identity, keep mutable snapshots idempotent across updates, ignore mirrored totals and exclude content and unsupported trace formats.

- `R-INT-8` [golden, negative]: When a coding **Tool** reports different **Providers** or **Models** within one **Session**, its **Integration** shall preserve each response’s own values and leave a missing provider unknown. OpenCode reads `providerID` or `model.providerID` alongside `modelID` or `model.id`.
- `R-INT-9` [lint, negative]: The registry shall expose only coding **Tool** integrations. The CLI shall omit and reject `tokonomi account` commands and collection shall neither read provider credentials nor poll account, quota or managed-agent endpoints.

## Explicit Non-Goals

- V1 covers coding activity on machines running Tokonomi. Managed cloud imports, standalone API monitoring, OAuth, account balances, executable plugins, generic ingestion and independent integration updates are outside v1.
- Never proxy or intercept API requests between coding tools and model providers.
- Never require OAuth, provider API keys, or external network access for local collection or `tokonomi local`.
- Never store prompt text, assistant completions, tool inputs, or source code in `UsageEvent` or `usage_events`; redacted **Trace Chunks** are stored only in the **Trace Archive** and the **Tokonomi Store** FTS5 index (see `spec/store.md`).
- Never backfill legacy compressed archives or Codex `archived_sessions`.

---

## Universal Invariants

- `INV-1` [proptest, lint]: All six token buckets in a `UsageEvent` (`input_tokens`, `output_tokens`, `thinking_tokens`, `cache_read_tokens`, `cache_write_5m_tokens`, `cache_write_1h_tokens`) are non-negative and mutually disjoint so total tokens equals their exact sum without double-counting cached input or thinking output.
- `INV-2` [proptest, golden]: Deterministic event IDs are pure functions of `(tool, session_id, native_key)` encoded as 64-character lowercase hexadecimal SHA-256 digests; re-parsing identical input across restarts or machines produces identical event IDs.
- `INV-3` [lint, negative]: `UsageEvent` values and `usage_events` rows never store prompt text, assistant message bodies, tool arguments, tool output, or source code; **Trace** content is persisted only after secret redaction as zstd-compressed **Trace Chunks** in the **Trace Archive** and in the **Tokonomi Store** FTS5 index, and leaves a **Machine** only while both its **Sync Policy** and the remote **Hub**'s **Collection Policy** allow traces.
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

## Pricing Engine, Price Catalog & ROI (`PR`)

- `R-PR-1` [lint, proptest, differential]: The pricing engine shall compute token costs in integer nanodollars using `u128` intermediate arithmetic from rates specified in integer microdollars per 1,000,000 tokens, rounding half-up (`(picodollars + 500) / 1_000`) without floating-point operations.
- `R-PR-3` [golden, negative]: If a model does not match any **Rate Card** in the active **Price Catalog** after exact lookup, fallback normalization and any applicable R-PR-10 estimate, then the pricing engine shall return `cost_nanodollars = 0` and record the model in `unpriced_models` and `unpriced_events` without failing the query.
- `R-PR-4` [golden, proptest]: When computing **Subscription ROI** for a positive known monthly cost, the pricing engine shall return `roi_bps` equal to the integer quotient of `api_value_nanodollars * 10_000` and `effective_cost_nanodollars` (10,000 represents 1×).
- `R-PR-5` [golden, proptest]: When pricing a set of **Usage Events** on read, the pricing engine shall evaluate long-context thresholds (`> 200_000` tokens) per **Usage Event** — applying whole-request `above_200k` rates for Anthropic, Google, and xAI models whenever `input + cache_read + cache_write_5m + cache_write_1h > 200_000`, and marginal `above_200k` rates for other tiered models — accumulating exact `u128` picodollars across events before rounding half-up once per aggregate so updated **Price Catalogs** reprice historical usage without rewriting stored events.
- `R-PR-6` [golden, proptest, lint]: When ingesting upstream LiteLLM (`USD/token`) or `models.dev` (`USD/1M tokens`) catalog JSON into a **Price Catalog**, the pricing engine shall parse decimal and scientific-notation rates strictly via integer arithmetic into `u64` microdollars per 1,000,000 tokens without floating-point operations, skipping entries that lack valid non-negative `input` or `output` rates, and deriving omitted secondary rates from vendor multipliers (`thinking = output`; Anthropic and default `cache_read = 1/10` input, `cache_write_5m = 5/4` input, `cache_write_1h = 2` input; OpenAI and Google `cache_read = 1/10` input, `cache_write_5m = input`, `cache_write_1h = input`).
- `R-PR-7` [golden]: When assembling the active **Price Catalog**, the pricing engine shall merge LiteLLM **Rate Cards** as primary with `models.dev` **Rate Cards** filling only absent model IDs, using only valid cached sources. If neither source is available, the active **Price Catalog** shall be empty and usage shall be reported as unpriced.
- `R-PR-8` [golden, proptest]: When a raw model ID misses exact lookup in the active **Price Catalog**, the pricing engine shall normalize the ID deterministically in stages — first structural normalization (ASCII lowercase, stripping a known provider prefix among `anthropic/`, `openai/`, `google/`, `gemini/`, `vertex_ai/`, `bedrock/`, `openrouter/<provider>/`, replacing `.` and `@` with `-`, and stripping trailing `-YYYYMMDD` date stamps), then stripping a trailing effort or alias suffix (`-h`, `-l`, `-m`, `-high`, `-low`, `-medium`, `-latest`) — returning the first matching **Rate Card** without guessing rates for unrecognized model families or codenames.
- `R-PR-9` [golden, negative]: If an upstream catalog payload fails JSON decoding, has an invalid root structure, or yields zero valid **Rate Cards**, then the catalog parser shall reject the payload with an error rather than returning an empty **Price Catalog**.
- `R-PR-10` [golden, negative]: When a Codex **Usage Event** records exactly `codex-auto-review` without a matching **Rate Card**, the pricing engine shall estimate API-equivalent cost using the event UTC date and the [ccusage timeline](https://github.com/ccusage/ccusage/blob/main/rust/adapters/codex/src/codex-auto-review-fallbacks.json). Use `gpt-5` before 2025-09-15, then `gpt-5-codex` from 2025-09-15, `gpt-5.1-codex` from 2025-11-13, `gpt-5.2-codex` from 2025-12-11, `gpt-5.3-codex` from 2026-02-05, `gpt-5.4` from 2026-03-05 and `gpt-5.6-luna` from 2026-07-30, inclusive. The engine shall preserve the recorded model and tokens, count estimates by target model in `auto_review_estimates`, and leave the event unpriced if the target is unavailable.

---

## Billing method, spend and monthly ROI

- `R-BILL-1` [golden, negative]: When a **Tool** records an explicit provider charge, the pricing engine shall report it once as **Actual Spend**. It shall distinguish zero from a missing charge and keep list-price estimates separate.
- `R-BILL-2` [golden, differential]: When computing **Effective Cost**, the pricing engine shall use the full configured monthly price or one twelfth of the annual price, including for the current partial month. Reports for past months use the current plan settings without payment history.
- `R-BILL-3` [golden, negative]: When reporting **Subscription ROI**, the pricing engine shall use all attributed usage within the selected calendar month in the **Reporting Time Zone**, up to now for the current month, independent of activity filters. It shall return no ratio for a zero or unknown denominator or missing rates on included usage.
- `R-BILL-4` [proptest, differential]: When allocating an annual price in integer nanodollars, the pricing engine shall assign the quotient by twelve to each calendar month and one extra nanodollar to each of the first remainder months so all twelve sum to the annual price.
- `R-BILL-5` [golden, negative]: When classifying a **Usage Event**, the pricing engine shall prefer explicit recorded **Billing Method** and plan evidence, then a compatible manual mapping, then a unique compatible **Subscription** supported by the source’s plan evidence. A conflicting mapping cannot override a recorded method. A provider, model, price estimate or installed plan alone is insufficient evidence. Unresolved billing stays unknown and an ambiguous **Subscription** stays unassigned.
- `R-BILL-6` [golden, differential]: When reporting **Estimated API Spend**, the pricing engine shall price only API-billed events lacking actual charges using their **Rate Cards**. Missing rates leave the estimate unavailable. It shall include usage of every method in token totals and **API-Equivalent Value** with unpriced counts under `R-PR-3`.
- `R-BILL-7` [golden, proptest]: When computing overall **Subscription ROI**, the pricing engine shall divide the combined value attributed to included **Subscriptions** by their combined **Effective Cost**, including the fee for an unused plan once. It shall exclude both sides of opted-out plans and exclude API and unassigned usage. An empty selection yields no ratio.
- `R-BILL-8` [golden, negative]: The CLI and **Hub** shall expose ratios only per included **Subscription** and overall. Exclusion shall leave plan costs, **Sessions**, usage and spend visible. No fee shall be allocated to individual **Tools**, **Projects** or **Machines**.

For example, two machines on one $100 plan generate $180 and $120 of API-equivalent usage this month. The monthly ROI is 3×. Another $40 on an excluded plan and $10 of API usage without a reported charge bring the total API-equivalent value to $350. Only the latter $10 contributes to estimated API spend. The ratio stays at 3×.

## Scan Commits & Cursors (`ST`)

- `R-ST-1` [golden, proptest]: When upserting a `UsageEvent` into the **Tokonomi Store**, the store shall insert new `event_id` rows with `synced_at = NULL`, and on conflict with an existing `event_id` shall update each token bucket to `MAX(existing, incoming)`, update `timestamp` to `MAX(existing, incoming)`, and reset `synced_at = NULL` when the merged event changes, preserving `synced_at` on identical replay.
- `R-ST-2` [golden, proptest]: When committing a source scan batch, the store shall persist all parsed `UsageEvent` upserts and the updated source cursor (`source_path`, `file_id`, `byte_offset`, `last_row_idx`, opaque checkpoint JSON) in one atomic SQLite transaction so a failure mid-batch commits neither partial events nor an advanced cursor.
- `R-ST-3` [golden, negative]: If a tracked JSONL file shrinks below its saved `byte_offset` or its file identity changes due to rotation or replacement, then the scanner shall reset that file's cursor to offset `0` with empty checkpoint state and re-parse from byte `0`.
- `R-ST-4` [golden]: The store shall open the **Tokonomi Store** in WAL mode with `busy_timeout >= 5000` ms and `synchronous = NORMAL` so concurrent readers (`tokonomi local`) and writers (the watcher) operate without returning `SQLITE_BUSY` under contention.
- `R-ST-5` [golden, proptest]: When listing the **Local Machine**'s **Unsynced Events**, the store shall return only rows with `synced_at IS NULL` ordered by `(timestamp, event_id)` up to the requested limit, and when marking events synced it shall set `synced_at` only on the named rows so the remaining **Unsynced Events** keep their order.
- `R-ST-6` [golden, proptest]: When querying **Usage Events** for per-event tiered pricing with optional filters (`since`, `until`, `tool`, `model`, `subagent_filter`), the store shall return all matching **Usage Event** records ordered deterministically by `(timestamp, event_id)` without altering stored token counts.

---

## Watcher, Debounce & Periodic Rescan (`WT`)

- `R-WT-1` [golden, proptest]: When filesystem change notifications arrive for watched tool log directories, the watcher shall coalesce bursts within a configurable debounce window defaulting to `300 ms` before triggering an incremental scan of the affected sources.
- `R-WT-2` [golden]: While running, the watcher shall execute a full scan of all configured tool log directories on startup, on a configurable periodic interval defaulting to `5 minutes`, and immediately upon detecting a sleep/wake clock jump where wall-clock elapsed time exceeds monotonic elapsed time by more than `30 seconds`.
- `R-WT-3` [negative, golden]: If one or more configured tool log directories do not exist when the watcher starts, then the watcher shall continue watching existing directories without exiting and shall begin scanning missing directories once they appear on a subsequent periodic rescan.

---

## Local CLI & Configuration (`CLI`)

- `R-CLI-1` [golden]: When invoked as `tokonomi local`, the CLI shall scan configured local log directories into the **Tokonomi Store** (unless `--no-scan` is passed), refresh the **Cached Catalog** for each missing, invalid, future-dated or at least `24 hours` old source, query matching **Usage Events**, apply the active **Price Catalog** and plan configuration, and print a deterministic summary with tokens and **API-Equivalent Value** by **Tool**, separate actual and estimated API spend, monthly **Subscription** prices and ROI under `R-BILL-3` through `R-BILL-8`, unpriced model warnings, and a separate estimate notice with counts and target models for auto-review fallbacks.
- `R-CLI-2` [golden]: Where `--json` is passed to `tokonomi local`, the CLI shall output deterministic JSON containing raw token totals, exact integer `cost_nanodollars`, formatted USD strings, separate actual and estimated API amounts, monthly per-subscription and overall `roi_bps`, breakdowns for the requested `--by` grouping (`tool`, `model`, `subagent`, or `day`), `unpriced_models`, `auto_review_estimates`, and an `isFallback` boolean on each breakdown row indicating whether it includes an estimate.
- `R-CLI-3` [golden]: Where filter flags (`--since`, `--until`, `--month`, `--tool`, `--subagents-only`, `--exclude-subagents`) are passed to `tokonomi local`, the CLI shall restrict the **Tokonomi Store** query to matching UTC timestamps, tools, and subagent flags. The CLI shall interpret calendar months and day groups in the **Reporting Time Zone** and use `--month` or the current month for ROI.
- `R-CLI-4` [golden, negative]: If the default config file (`~/.config/tokonomi/config.json`) does not exist, then the CLI shall create it with the **Initial Config** as specified in `spec/config.md` (`R-INIT-7` to `R-INIT-13`) and continue with its contents; if an explicit `--config <path>` file is missing, or any config file contains invalid JSON or an unknown key, then the CLI shall exit with a non-zero status code and write a descriptive error to `stderr`.
- `R-CLI-5` [golden, negative]: While refreshing the **Cached Catalog** for any command, the CLI shall fetch due sources in parallel, send each upstream source's stored HTTP `ETag` via `If-None-Match` with a `3 second` timeout, reset the source's freshness timestamp on `304 Not Modified`, validate and atomically replace each source's cache file independently on `200 OK`, and if any source is unreachable, times out, returns invalid data, or has a corrupted cache file on disk, then the CLI shall fall back to any valid **Cached Catalog** including stale data without failing `tokonomi local`.
- `R-CLI-6` [golden, negative]: When invoked as `tokonomi pricing update`, the CLI shall bypass the `24 hour` TTL and fetch LiteLLM and `models.dev` with a `3 second` timeout per source, atomically updating each source that returns a valid catalog or `304 Not Modified`; if both upstream sources fail to return valid data, then the CLI shall preserve any existing **Cached Catalog**, exit with a non-zero status code, and write an error to `stderr` instructing the user to connect to the internet and re-run `tokonomi pricing update`.
