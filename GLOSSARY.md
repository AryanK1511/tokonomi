# Tokonomi

Tokonomi tracks token usage and redacted session traces from local AI coding tool logs, pricing usage at API rates to measure subscription ROI locally or across machines.

## Language

**Tool**:
The application or custom agent a person uses to run a **Session**, such as Cursor or Claude Code.
_Avoid_: Agent, provider

**Provider**:
The service that served a model response, when known. The **Model** name alone does not identify the service.
_Avoid_: Model developer, billing vendor

**Model**:
The named model that generated a response, independent of the **Tool**, **Provider** and **Billing Account**.
_Avoid_: Provider, model family

**Billing Account**:
The subscription, pay-as-you-go account or self-hosted setup to which usage is attributed, when known. A **Tool** can use multiple **Billing Accounts**, and one **Billing Account** can cover multiple **Tools**, **Models** and **Machines**.
_Avoid_: Provider, plan name, account connection

**Actual Spend**:
Charges paid for a **Billing Account**, reported by the billing service or entered manually, attributed to the person or organization paying them.
_Avoid_: API cost, estimated cost

**Effective Cost**:
The cost attributed to a reporting period for a **Billing Account**, including the share of subscription fees covering that period, prepaid credits consumed and metered charges incurred. It is the denominator for subscription ROI.
_Avoid_: Actual spend, payment amount

**API-Equivalent Value**:
The estimated price of recorded token usage at the applicable **Rate Cards**, independent of how the **Billing Account** is charged.
_Avoid_: Actual spend, savings

**Integration**:
A way for Tokonomi to collect usage or subscription data from a **Tool** or **Provider**. A built-in **Integration** ships with Tokonomi, and a declarative **Integration** uses user-defined source and field mappings.
_Avoid_: Tool, account connection

**Integration Manifest**:
The portable definition of an **Integration**, including its identity, branding, capabilities and source defaults. A custom **Integration Manifest** also describes how to map source fields, while per-**Machine** preferences live in **Tokonomi Config**.
_Avoid_: User preferences, Tokonomi Config

**Usage Event**:
One deduplicated record of tokens consumed by a single model response, identified by a deterministic event ID.
_Avoid_: Log line, request

**Source Cursor**:
The saved read position (byte offset, row index, and parser checkpoint) for one tool log file or database.
_Avoid_: Offset, bookmark

**Tokonomi Store**:
The single SQLite database (`tokonomi.sqlite`) on one **Machine** that holds its own **Usage Events**, **Source Cursors**, **Trace Cursors**, **Sessions**, **Trace Chunks**, FTS5 search index, and—when running a **Hub**—enrolled **Machines** and **Join Token** hashes.
_Avoid_: Local Store, Hub Store, local queue, hub DB

**Unsynced Event**:
A **Usage Event** belonging to the **Local Machine** in the **Tokonomi Store** that a configured remote **Hub** has not yet received at its current token counts.
_Avoid_: Unsent event, pending event

**Unsynced Chunk**:
A **Trace Chunk** belonging to the **Local Machine** in the **Tokonomi Store** (`synced_at IS NULL`) that a configured remote **Hub** has not yet received.
_Avoid_: Pending blob, unsent chunk

**Session**:
One conversation in one tool on one **Machine**, identified by the tool's session ID; a subagent conversation with its own ID is a separate **Session** that names its parent.
_Avoid_: Conversation, thread, cascade

**Project**:
The repository or workspace a **Session** ran in. Parsers record the absolute working directory exactly as the tool wrote it; the **Agent** normalizes it to a lowercase git remote without scheme, credentials, or `.git` (or the `~`-normalized path when no remote exists) before storing it in the **Tokonomi Store**.
_Avoid_: Repo, workspace, cwd

**Trace Cursor**:
The saved local capture position for one traced log file or database, including its current **Source Hash** and next chunk sequence number.
_Avoid_: Upload offset

**Source Hash**:
The opaque ID of one continuous byte stream of one traced source; it changes whenever the file is truncated or replaced.
_Avoid_: File hash, source ID

**Trace Chunk**:
One immutable, redacted, zstd-compressed piece of a tool's raw session log, made of whole lines and identified by `(machine_id, tool, source_hash, seq)`.
_Avoid_: Trace blob, log segment

**Trace Archive**:
The immutable object store (`traces/` next to `tokonomi.sqlite`) on a **Machine** that holds **Trace Chunks** under S3-style keys, shared directly by the local **Agent** and local **Hub**.
_Avoid_: Blob store, bucket, encrypted archive

**Rate Card**:
The integer token prices in microdollars per 1,000,000 tokens for one model, comprising base-tier rates and optional long-context (`> 200_000` tokens) rates.
_Avoid_: Price entry, rate row

**Price Catalog**:
A read-only, timestamped collection of **Rate Cards** keyed by model ID.
_Avoid_: Price table, pricing database

**Cached Catalog**:
The on-disk **Price Catalog** refreshed from upstream LiteLLM and `models.dev` feeds with HTTP `ETag` metadata.
_Avoid_: Local cache, downloaded prices

**Hub**:
The self-hosted server (`tokonomi hub serve`) that serves the web UI over the **Tokonomi Store** and **Trace Archive**, optionally runs local log collection on its host **Machine**, indexes **Trace Chunks** into FTS5, and receives **Usage Events** and **Trace Chunks** from enrolled remote **Agents**.
_Avoid_: Server, backend, dashboard

**Agent**:
The background process on one **Machine** that scans tool logs into the **Tokonomi Store** and **Trace Archive** and—when enrolled with a remote **Hub**—pushes **Unsynced Events** and **Unsynced Chunks**.
_Avoid_: Collector, daemon, client

**Account Connection**:
An optional link a user authorizes on one **Machine** so its **Agent** can retrieve usage from a provider account. The credentials stay on that **Machine**.
_Avoid_: Enrollment, account sync

**Machine**:
One computer tracked in the **Tokonomi Store**, identified by an `m_` machine ID.
_Avoid_: Host, device, node

**Local Machine**:
The single **Machine** row (`is_local = true`, `secret_hash = NULL`) in a **Tokonomi Store** representing the computer hosting that database, generated persistently on first open.
_Avoid_: Self machine, host row

**Join Token**:
A one-time, short-lived token that the **Hub** shows in its UI to register a new remote **Machine** or re-enroll an existing one.
_Avoid_: Invite code, enrollment key

**Machine Secret**:
The long-lived, revocable credential an **Agent** uses to authenticate to a remote **Hub**. The **Hub** stores only its hash.
_Avoid_: API key, agent token

**Tokonomi Config**:
The single `config.json` file on a **Machine** (`~/.config/tokonomi/config.json`) that holds **Agent** sources, watcher settings, subscriptions, **Capture Policy**, **Sync Policy**, and optional **Hub** server, local collection, and fleet logging overrides, editable by people, AI tools, and the web UI.
_Avoid_: Hub Config, hub.json, local config, hub.toml

**Initial Config**:
The **Tokonomi Config** the CLI writes when none exists: the defaults, with absolute `db_path` and source folders, plus subscriptions inferred from local Claude Code and Codex files.
_Avoid_: Bootstrap config, generated config, seed config

**Revision**:
The lowercase hex SHA-256 digest of the **Tokonomi Config** file bytes, used as its `ETag`.
_Avoid_: Version, etag value

**Plan Catalog**:
The compiled-in collection of provider subscription plans and their monthly prices in integer nanodollars.
_Avoid_: Plan table, subscription list

**Capture Policy**:
The local logging rules in **Tokonomi Config** (`capture`) that govern what the **Agent** saves into the local **Tokonomi Store** and **Trace Archive** while offline or unenrolled: traces toggle, **Project** exclusions, redaction settings, and optional trace retention window. Which Tools are captured at all is set per Tool in `sources`.
_Avoid_: Local logging config, offline filter

**Sync Policy**:
The local upload toggles in **Tokonomi Config** (`sync.usage`, `sync.traces`) that govern whether the **Agent** pushes local **Unsynced Events** and **Unsynced Chunks** to an enrolled remote **Hub**.
_Avoid_: Upload toggle, push flags

**Collection Policy**:
The logging rules resolved by a **Hub** from `hub.logging` defaults and a remote **Machine**'s overrides: traces toggle, enabled tools, **Project** exclusions, and redaction settings.
_Avoid_: Sync config, agent filter

**Trace**:
Redacted session transcript content (prompts, replies, tool calls and outputs) captured locally into the **Trace Archive** and optionally synced to a remote **Hub**.
_Avoid_: Transcript upload, raw log, conversation
