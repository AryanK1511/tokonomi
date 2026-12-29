# Tokonomi Specification — Collection: Parsers, Local Scan, Pricing & `tokonomi local`

> Scope: turning local tool logs into priced **Usage Events**. Covers the domain model, deterministic event IDs, the integration registry and parsers, deduplication, exact integer pricing, and the `tokonomi local` and `tokonomi pricing update` commands.
>
> The database layout lives in `spec/store.md`, the config file in `spec/config.md`, and the long-running **Agent** in `spec/agent.md`.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: Pure, sans-IO domain types, SHA-256 deterministic event IDs, stable **Tool** identifiers, monotonic event merger, and integer nanodollar pricing engine.
- **`crates/integrations` (`tokonomi-integrations`)**: explicit registry, manifests, icons, shared readers and source-specific decoding including the original JSONL parsers and read-only Antigravity SQLite and protobuf reader.
- **`crates/store` (`tokonomi-store`)**: **Usage Event** upserts, atomic cursor/checkpoint commits and query aggregations over the **Tokonomi Store**.
- `crates/agent` owns scanning, watching, capture and sync. `crates/cli` parses commands, starts processes and renders local reports. `crates/hub` owns HTTP and embedded dashboard assets.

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

## Local history

- `R-INT-10` [golden, negative, differential]: When scanning an enabled **Integration**, the reader shall include all available records in recognized logs, snapshots and databases regardless of age, preserving original event times, identities, token counts, charges, **Session** relationships and **Project** attribution under the same rules as live usage.
- `R-INT-11` [golden, negative, differential]: When a source has a rotation suffix (`.N` for a positive integer or `.YYYY-MM-DD`), a compression suffix (`.zst` or `.gz`) or both in that order, the **Integration** shall apply its existing directory and filename rules to the underlying name and read the decoded file as its plain counterpart. Only complete standalone database snapshots qualify as compressed databases. Unrelated files and multi-file archive containers remain excluded.
- `R-INT-12` [differential, negative]: When the same response appears in live, rotated, archived, compressed or forked history, the CLI and **Hub** shall count its tokens, value and recorded charge once per report, including after a restart, rename or replay. They shall count new responses after a fork separately.
- `R-INT-13` [golden, negative, differential]: When matching **Usage Events**, each **Integration** shall use a native response ID within its documented scope or equivalent evidence under its format rules. Only a matching **Response Identity** shall join copies across **Sessions** or **Machines**. Equal token counts, timestamps, file positions or sequence numbers alone shall never establish a match.
- `R-INT-14` [negative, proptest]: If evidence is insufficient or conflicts, then the reader shall preserve distinct observations, including equal-sized responses at different positions. Replaying an unchanged observation shall remain idempotent. Matching shall require neither **Trace** capture nor transcript text.

## Explicit Non-Goals

- V1 covers coding activity on machines running Tokonomi. Managed cloud imports, standalone API monitoring, OAuth, account balances, executable plugins, generic ingestion and independent integration updates are outside v1.
- Never proxy or intercept API requests between coding tools and model providers.
- Never require OAuth, provider API keys, or external network access for local collection or `tokonomi local`.
- Never store prompt text, assistant completions, tool inputs, or source code in `UsageEvent` or `usage_events`; the **Trace Archive** holds **Trace Chunks** and the **Tokonomi Store** indexes their searchable text (see `spec/store.md`).

---

## Universal Invariants

- `INV-1` [proptest, lint]: All six token buckets in a `UsageEvent` (`input_tokens`, `output_tokens`, `thinking_tokens`, `cache_read_tokens`, `cache_write_5m_tokens`, `cache_write_1h_tokens`) are non-negative and mutually disjoint so total tokens equals their exact sum without double-counting cached input or thinking output.
- `INV-2` [proptest, golden]: Deterministic event IDs are pure functions of `(tool, session_id, native_key)` encoded as 64-character lowercase hexadecimal SHA-256 digests; re-parsing identical input across restarts or machines produces identical event IDs.
- `INV-3` [lint, negative]: **Usage Events**, usage metadata and parser checkpoints shall contain no credentials, prompts, replies, tool arguments, tool output or source code. Tokonomi shall persist **Trace** content only in compressed **Trace Chunks** in the **Trace Archive** and the **Hub**’s full-text index. **Traces** shall leave a **Machine** only under the effective sync filter (`R-LFT-9`).
- `INV-4` [lint, proptest]: All cost calculations shall use checked or saturating integer arithmetic (`u64`/`u128` nanodollars) with zero floating-point arithmetic (`f32`/`f64`) in pricing code.
- `INV-5` [proptest, differential]: Re-scanning unchanged log files or re-ingesting previously parsed events into `tokonomi-store` is idempotent: stored row counts and aggregated token totals do not change.
- `INV-6` [proptest]: Merging or upserting events with the same deterministic event ID is monotonic: no token bucket count ever decreases.

---

## Common Model & Deterministic IDs (`CORE`)

- `R-CORE-1` [golden, proptest]: The core ID generator shall compute each event ID as the 64-character lowercase hexadecimal SHA-256 digest of the length-prefixed canonical tuple `(tool_id, session_id, native_key)`.
- `R-CORE-2` [proptest]: When two `UsageEvent` records share the same event ID, the core merger shall retain the element-wise maximum of all six token buckets, keep the latest timestamp, and prefer non-empty model and subagent metadata over empty or unknown values.
- `R-CORE-3` [negative, golden]: If a parsed usage record has zero across all six token buckets, then the core normalizer shall discard it without emitting a `UsageEvent`.

---

## Claude Code Parser (`CL`)

Default source roots (overridable via config or CLI): `~/.claude/projects/` and `~/Library/Application Support/Claude/local-agent-mode-sessions/*/*/*/.claude/projects/`. The latter selects Claude Desktop project logs and excludes the session-level `audit.jsonl`, which can repeat the same responses.

- `R-CL-1` [golden, proptest]: When Claude assistant records share both nonempty `message.id` and `requestId`, the reader shall use that pair as **Response Identity** across **Sessions** and **Machines**. Within a **Session**, updates for the same pair shall retain the highest observed count in each bucket. If either ID is missing, then the remaining ID or byte offset alone shall not join different **Sessions**.
- `R-CL-2` [golden]: While scanning a Claude project directory, the Claude parser shall traverse `*/subagents/*.jsonl` and mark events from those files, or records with `isSidechain = true` or a non-empty `agentId`, with `is_subagent = true` and populate `subagent_id` when available.
- `R-CL-3` [golden]: When `message.usage.cache_creation` contains `ephemeral_5m_input_tokens` or `ephemeral_1h_input_tokens`, the Claude parser shall map them to `cache_write_5m_tokens` and `cache_write_1h_tokens` respectively; where `cache_creation` is absent or both fields are zero while `cache_creation_input_tokens` is positive, the Claude parser shall map `cache_creation_input_tokens` to `cache_write_5m_tokens`.
- `R-CL-4` [golden]: When `message.usage.output_tokens_details.thinking_tokens` is present, the Claude parser shall populate `thinking_tokens` with that value and set `output_tokens` to `message.usage.output_tokens.saturating_sub(thinking_tokens)`.
- `R-CL-5` [golden, proptest]: When parsing a Claude JSONL file incrementally from a saved byte offset, the Claude parser shall parse only complete newline-terminated lines starting at that offset and advance the cursor to the byte immediately after the last complete newline without consuming a trailing partial line.
- `R-CL-6` [negative, golden]: If a Claude JSONL line fails JSON parsing, is not `type = "assistant"`, has `message.model = "<synthetic>"`, or omits `message.usage`, then the Claude parser shall skip that line, record a `ParseWarning` for malformed JSON, and continue parsing subsequent lines.

---

## OpenAI Codex Parser (`CX`)

Codex uses the source folders in `R-INIT-3` unless overridden by config or CLI.

- `R-CX-1` [golden]: When reading a Codex rollout JSONL file, the Codex parser shall extract `session_id` from `session_meta` (`payload.id` or `payload.session_id`), track the active `model` from each `turn_context` (`payload.model` or `payload.collaboration_mode.settings.model`), and emit `UsageEvent` records exclusively from `event_msg` records with `payload.type = "token_count"` and non-null `payload.info`, ignoring duplicate `token_usage_record` mirrors.
- `R-CX-2` [golden, proptest]: When `payload.info.last_token_usage` is parsed, the Codex parser shall set `input_tokens = raw.input_tokens.saturating_sub(raw.cached_input_tokens)`, `cache_read_tokens = raw.cached_input_tokens`, `cache_write_5m_tokens = raw.cache_write_input_tokens`, `thinking_tokens = raw.reasoning_output_tokens`, and `output_tokens = raw.output_tokens.saturating_sub(raw.reasoning_output_tokens)` when `last_usage_includes_reasoning` is true or omitted (keeping `output_tokens = raw.output_tokens` when `last_usage_includes_reasoning` is explicitly false).
- `R-CX-3` [golden]: When consecutive `token_count` records in a session report identical `payload.info.total_token_usage`, the Codex parser shall suppress the duplicate snapshot and emit only the first occurrence.
- `R-CX-4` [golden]: When `session_meta` contains a `payload.source` object with a `subagent` field or a non-empty `payload.parent_thread_id`, the Codex parser shall mark all events in that session with `is_subagent = true` and populate `subagent_id` from the subagent label or session ID.
- `R-CX-5` [golden, proptest]: When resuming a Codex rollout, the parser shall carry forward the session ID, active model, provider, subagent metadata, last cumulative usage and any position needed to distinguish records so incremental and full scans yield identical **Usage Events** and event IDs.
- `R-CX-6` [negative, golden]: If a Codex JSONL line fails JSON parsing or a `token_count` has `payload.info = null`, then the Codex parser shall skip that record, record a `ParseWarning` for malformed JSON and continue with subsequent lines.
- `R-CX-7` [golden, differential]: When scanning Codex sources, the **Integration** shall process rollouts in both `sessions` and `archived_sessions` within the selected roots, including `.jsonl` and `.jsonl.zst`, with the same checkpoint rules under `R-CX-5`.
- `R-CX-8` [golden, negative, differential]: When Codex records lack a native response ID, the reader shall match a copied record by original session ID, full response timestamp, cumulative usage snapshot and last response counts. Different rollouts of one **Session** that restart numbering shall retain every distinct response. A fork with a new session ID shall share previous usage only where its recorded lineage and copied history establish the original response. Missing evidence shall follow `R-INT-14`.

---

## Antigravity Parser (`AG`)

Default source roots: `~/.gemini/antigravity-cli/conversations/*.db`, Orca-hosted `agy-sessions/*/conversations/*.db`, and T3 Code `~/.t3/userdata/providers/antigravity/*/antigravity-acp/conversations/*.db` (overridable via config or CLI).

- `R-AG-1` [golden]: When decoding an Antigravity `gen_metadata` protobuf blob, the Antigravity parser shall extract `input_tokens` (field `1.4.2`), `cache_read_tokens` (field `1.4.5`), `thinking_tokens` (field `1.4.10`), `output_tokens` (field `1.4.9`, falling back to `1.4.3.saturating_sub(thinking_tokens)` when `1.4.9` is absent), `model` (field `1.19`, falling back to `1.20["model_enum"]` or `model-<1.3>`), `session_id` (`1.20["cascade_id"]`, falling back to database stem), and native event key (`1.20["request_id"]`, falling back to `1.4.7` or row `idx`).
- `R-AG-2` [golden]: When `1.20["cascade_id"]` differs from non-empty `1.20["root_cascade_id"]`, or the sibling `conversation_summaries.db` records a non-empty `parent_conversation_id` or `nesting_depth > 0`, the Antigravity parser shall mark emitted events with `is_subagent = true` and set `subagent_id` to `cascade_id`.
- `R-AG-3` [golden]: When resolving an event timestamp for a `gen_metadata` row, the Antigravity parser shall decode the protobuf timestamp from the linked `steps.metadata` row referenced by top-level field `2` step indices (preferring completion timestamp field `8`, then creation timestamp field `1`), falling back to the conversation summary timestamp or file modification timestamp when unavailable.
- `R-AG-4` [golden, negative]: If an Antigravity `gen_metadata` row contains no token fields or malformed protobuf bytes, then the Antigravity parser shall ignore that row (recording a `ParseWarning` on malformed protobuf) without emitting a `UsageEvent` or failing the scan.
- `R-AG-5` [golden]: When scanning an Antigravity conversation SQLite database incrementally, the Antigravity reader shall open the database read-only, query all `gen_metadata` rows on initial scan or rows with `idx > last_processed_idx` thereafter ordered by `idx ASC`, and advance the cursor to the highest processed non-negative `idx`.

---

## Pricing Engine and Price Catalog (`PR`)

- `R-PR-1` [lint, proptest, differential]: The pricing engine shall compute token costs in integer nanodollars using `u128` intermediate arithmetic from rates specified in integer microdollars per 1,000,000 tokens, rounding half-up (`(picodollars + 500) / 1_000`) without floating-point operations.
- `R-PR-3` [golden, negative]: If a model does not match any applicable **Rate Card** after exact lookup, fallback normalization and any applicable `R-PR-10` estimate, then the pricing engine shall return `cost_nanodollars = 0` and record the model in `unpriced_models` and `unpriced_events` without failing the query.
- `R-PR-5` [golden, proptest]: When calculating **API-Equivalent Value**, the pricing engine shall apply the selected **Rate Card** under `R-PR-11` to each response separately. For tiered cards it shall apply whole-request `above_200k` rates for Anthropic, Google and xAI when `input + cache_read + cache_write_5m + cache_write_1h > 200_000`, and marginal rates above 200,000 per bucket for other tiered models. It shall sum exact `u128` picodollars before rounding half-up once per aggregate.
- `R-PR-6` [golden, proptest, lint]: When ingesting LiteLLM (USD per token) and `models.dev` (USD per million tokens), the pricing engine shall convert decimal and scientific notation to integer microdollars per million tokens without floating-point arithmetic. It shall skip cards without valid nonnegative input and output prices, preserve explicit zero rates and leave missing cache read, five-minute write and one-hour write prices unknown. Thinking shall use a separate rate when present or the output price when the card covers reasoning as output.
- `R-PR-7` [golden]: When resolving prices after `R-MAN-4`, the pricing engine shall retain separate **Rate Cards** per **Provider** and source. It shall prefer a matching provider’s LiteLLM card, then its `models.dev` card. Where the **Provider** is unknown, it shall prefer the original model publisher’s card for a recognized family, otherwise an unambiguous match. The pricing engine shall recognize Z.ai as the publisher of `glm-` models and DeepSeek as the publisher of `deepseek-` models. Where the recorded **Provider** is `neon_desktop` and no gateway card matches, the engine shall try the original publisher’s card for a recognized family. It shall not apply this fallback to other named providers. It shall never choose a reseller by catalog order or infer a recorded **Provider** from pricing.
- `R-PR-8` [golden, proptest]: When matching a **Model** within the selected provider, the pricing engine shall prefer its exact ID, then normalize case, known provider prefixes, punctuation (`.` and `@` to `-`), trailing `-YYYYMMDD` dates and recognized effort or alias suffixes (`-h`, `-l`, `-m`, `-high`, `-low`, `-medium`, `-latest`) in that order. If no card matches a `glm-` or `deepseek-` model, then the engine shall retry with the decimal separator `p` replaced by `.` in a numeric version immediately after the family name (optional leading `v`, digits on both sides). For an unmatched `deepseek-v4.1-flash-NNNN` with exactly four decimal digits, it shall try `deepseek-v4.1-flash` then `deepseek-flash` within the DeepSeek provider. If a lookup step matches distinct prices, then the engine shall stop and report the model as unpriced under `R-PR-3` without trying another spelling or provider.
- `R-PR-9` [golden, negative]: If an upstream catalog payload fails JSON decoding, has an invalid root structure, or yields zero valid **Rate Cards**, then the catalog parser shall reject the payload with an error rather than returning an empty **Price Catalog**.
- `R-PR-10` [golden, negative]: When a Codex **Usage Event** records exactly `codex-auto-review` without a matching **Rate Card**, the pricing engine shall estimate API-equivalent cost using the event UTC date and the [ccusage timeline](https://github.com/ccusage/ccusage/blob/main/rust/adapters/codex/src/codex-auto-review-fallbacks.json). Use `gpt-5` before 2025-09-15, then `gpt-5-codex` from 2025-09-15, `gpt-5.1-codex` from 2025-11-13, `gpt-5.2-codex` from 2025-12-11, `gpt-5.3-codex` from 2026-02-05, `gpt-5.4` from 2026-03-05 and `gpt-5.6-luna` from 2026-07-30, inclusive. The engine shall preserve the recorded model and tokens, count estimates by target model in `auto_review_estimates`, and leave the event unpriced if the target is unavailable.
- `R-PR-11` [golden, differential]: When pricing a response, the CLI and **Hub** shall use the latest applicable **Rate Card** observed locally at or before the response time. For usage predating available history they shall use the earliest applicable local card, starting with the current catalog on first import, and identify this as an estimate. They shall not fetch historical catalogs. The date-based Codex model selection in `R-PR-10` shall remain unchanged.
- `R-PR-12` [golden, negative]: If a positive token bucket lacks a price, then the pricing engine shall retain all tokens, sum every known component and identify the missing bucket and its token count. Reports shall distinguish partial value, wholly unavailable value and a known zero. An unused bucket with no rate shall not make the result partial.
- `R-PR-13` [golden, negative]: When a missing component has an explicit price for the same **Provider**, **Model** and tier in the secondary catalog, the engine shall use it before declaring it missing. It shall never derive cache prices from input prices or substitute a different cache duration. Previously synthesized cache prices without source evidence shall be treated as unknown until revalidated.

---

## Usage totals and reported charges

- `R-BILL-1` [golden, negative]: When calculating **Reported Charges**, the CLI and **Hub** shall sum each matching **Usage Event**’s explicit charge once, including zero, regardless of whether a **Rate Card** exists. If no matching event has a charge, then the amount shall be absent or null. A missing charge shall never be filled from an estimate.

## Scan Cursors (`ST`)

- `R-ST-3` [golden, negative]: If a tracked JSONL file shrinks below its saved `byte_offset` or its file identity changes due to rotation or replacement, then the scanner shall reset that file's cursor to offset `0` with empty checkpoint state and re-parse from byte `0`.

---

## Local CLI & Configuration (`CLI`)

- `R-CLI-1` [golden]: When invoked as `tokonomi local`, the CLI shall scan configured local log directories into the **Tokonomi Store** (unless `--no-scan` is passed), refresh the **Cached Catalog** for each missing, invalid, future-dated or at least `24 hours` old source, query matching **Usage Events**, apply `R-PR-11` through `R-PR-13`, and print a deterministic summary with tokens and **API-Equivalent Value** by **Tool**, **Reported Charges** only when available, missing model and partial price warnings, and a separate estimate notice with counts and target models for auto-review fallbacks.
- `R-CLI-2` [golden]: Where `--json` is passed to `tokonomi local`, the CLI shall output deterministic JSON containing raw token totals, exact integer `cost_nanodollars`, formatted USD strings, **Reported Charges** (`actual_spend_nanodollars`) under `R-BILL-1`, breakdowns for the requested `--by` grouping (`tool`, `model`, `subagent`, or `day`), `unpriced_models`, missing token buckets and counts, `auto_review_estimates`, and an `isFallback` boolean on each breakdown row indicating whether it includes an estimate.
- `R-CLI-3` [golden]: Where filter flags (`--since`, `--until`, `--month`, `--tool`, `--subagents-only`, `--exclude-subagents`) are passed to `tokonomi local`, the CLI shall restrict the **Tokonomi Store** query to matching UTC timestamps, tools, and subagent flags. The CLI shall interpret calendar months and day groups in the **Reporting Time Zone**.
- `R-CLI-4` [golden, negative]: If the default config file (`~/.config/tokonomi/config.json`) does not exist, then the CLI shall create it with the **Initial Config** as specified in `spec/config.md` (`R-INIT-7` to `R-INIT-13`) and continue with its contents; if an explicit `--config <path>` file is missing, or any config file contains invalid JSON or an unknown key, then the CLI shall exit with a non-zero status code and write a descriptive error to `stderr`.
- `R-CLI-5` [golden, negative]: While refreshing the **Cached Catalog** for any command, the CLI shall fetch due sources in parallel, send each upstream source's stored HTTP `ETag` via `If-None-Match` with a `3 second` timeout, reset the source's freshness timestamp on `304 Not Modified`, validate and atomically replace each source's cache file independently on `200 OK`, and if any source is unreachable, times out, returns invalid data, or has a corrupted cache file on disk, then the CLI shall fall back to any valid **Cached Catalog** including stale data without failing `tokonomi local`.
- `R-CLI-6` [golden, negative]: When invoked as `tokonomi pricing update`, the CLI shall bypass the `24 hour` TTL and fetch LiteLLM and `models.dev` with a `3 second` timeout per source, atomically updating each source that returns a valid catalog or `304 Not Modified`; if both upstream sources fail to return valid data, then the CLI shall preserve any existing **Cached Catalog**, exit with a non-zero status code, and write an error to `stderr` instructing the user to connect to the internet and re-run `tokonomi pricing update`.

## Subscription readings

- `R-PLAN-1` [golden, negative]: When an enabled Codex source supplies primary or secondary `token_count` limits with absent, null or `codex` limit ID, or Claude Code supplies status-line limits, the collector shall convert the reported percentage to basis points (41.25% becomes 4,125) without deriving readings from token counts or prices. A valid reading has 0 to 10,000 basis points, a 300 or 10,080 minute duration, a positive observation time and a later reset within that duration plus 60 seconds. Times use Unix seconds.
- `R-PLAN-2` [golden, negative]: When the user runs `tokonomi integrations claude refresh`, the CLI shall require an enabled source and subscription login, issue a fixed restricted Haiku request with tools and session persistence disabled, and convert each valid streamed window fraction to basis points (0.41 becomes 4,100). Failure or no current windows shall leave prior readings intact. The command shall neither install nor require a status line.
- `R-PLAN-3` [golden, negative]: When enabling Claude Code status-line collection, Tokonomi shall preserve existing commands unless the user explicitly requests `--chain` for a supported simple command. Chaining shall forward the original input even on collection failure. Disabling an unmodified installation shall restore the original command or remove the added line without deleting history.

## Coding tool skill

- `R-SKILL-1` [golden]: When asked for help, the CLI shall advertise `skill install` at the top level, show target names and a scripted example in skill help, and explain stored reports, scan scope, date boundaries, JSON token counts and estimated versus reported costs in local help.
- `R-SKILL-2` [golden, negative]: When invoked as `tokonomi skill install` without targets, the CLI shall offer `codex`, `claude` and `cursor`, mark existing home directories (`.codex`, `.claude`, `.cursor`), accept space-separated names and cancel without writing on a blank line or EOF. Explicit names bypass the prompt.
- `R-SKILL-3` [golden, negative]: When installing, the CLI shall validate all names before writing and install the bundled Tokonomi reporting skill offline at `skills/tokonomi/SKILL.md` under each selected user root (`~/.agents` for Codex, `~/.claude` for Claude Code, `~/.cursor` for Cursor), without scanning logs or changing project files or Tokonomi settings.
- `R-SKILL-4` [golden, negative]: If the destination exists, then the CLI shall leave it untouched, report identical content as already installed and fail with the path for different content. Invalid names, an unavailable absolute home directory or write failures shall produce a nonzero exit and a diagnostic.
