# Tokonomi

Tokonomi tracks token usage from local AI coding tool logs and prices it at API rates to measure subscription ROI across machines.

## Language

**Usage Event**:
One deduplicated record of tokens consumed by a single model response, identified by a deterministic event ID.
_Avoid_: Log line, request

**Source Cursor**:
The saved read position (byte offset, row index, and parser checkpoint) for one tool log file or database.
_Avoid_: Offset, bookmark

**Local Store**:
The SQLite database on one machine that holds deduplicated **Usage Events** and **Source Cursors**.
_Avoid_: Local queue, local SQLite queue

**Unsynced Event**:
A **Usage Event** in the **Local Store** that the hub has not yet received at its current token counts.
_Avoid_: Unsent event, pending event

**Session**:
One conversation in one tool on one **Machine**, identified by the tool's session ID; a subagent conversation with its own ID is a separate **Session** that names its parent.
_Avoid_: Conversation, thread, cascade

**Project**:
The repository or workspace a **Session** ran in. Parsers record the absolute working directory exactly as the tool wrote it; the **Agent** normalizes it to a lowercase git remote without scheme, credentials, or `.git` (or the absolute path when no remote exists) before attributing it to a **Usage Event** sent to the **Hub**.
_Avoid_: Repo, workspace, cwd

**Trace Cursor**:
The saved upload position for one traced log file or database, including its current **Source Hash** and next chunk sequence number.
_Avoid_: Upload offset

**Source Hash**:
The opaque ID of one continuous byte stream of one traced source; it changes whenever the file is truncated or replaced.
_Avoid_: File hash, source ID

**Trace Chunk**:
One immutable, redacted, zstd-compressed piece of a tool's raw session log, made of whole lines and identified by `(machine_id, tool, source_hash, seq)`.
_Avoid_: Trace blob, log segment

**Trace Archive**:
The immutable object store on the **Hub** that holds every **Trace Chunk** under an S3-style key.
_Avoid_: Blob store, bucket, encrypted archive

**Rate Card**:
The integer token prices in microdollars per 1,000,000 tokens for one model, comprising base-tier rates and optional long-context (`> 200_000` tokens) rates.
_Avoid_: Price entry, rate row

**Price Catalog**:
A read-only, timestamped collection of **Rate Cards** keyed by model ID.
_Avoid_: Price table, pricing database

**Bundled Catalog**:
The compiled-in **Price Catalog** snapshot shipped inside the binary as an offline baseline.
_Avoid_: Built-in table, default prices

**Cached Catalog**:
The on-disk **Price Catalog** refreshed from upstream LiteLLM and `models.dev` feeds with HTTP `ETag` metadata.
_Avoid_: Local cache, downloaded prices

**Hub**:
The self-hosted server that receives **Usage Events** from every **Agent**, stores them per **Machine**, and serves the web UI.
_Avoid_: Server, backend, dashboard

**Agent**:
The background process on one **Machine** that scans tool logs into the **Local Store** and pushes **Unsynced Events** to the **Hub**.
_Avoid_: Collector, daemon, client

**Machine**:
One computer registered with the **Hub**, identified by a hub-assigned machine ID.
_Avoid_: Host, device, node

**Join Token**:
A one-time, short-lived token that the **Hub** shows in its UI to register a new **Machine** or re-enroll an existing one.
_Avoid_: Invite code, enrollment key

**Machine Secret**:
The long-lived, revocable credential an **Agent** uses to authenticate to the **Hub**. The hub stores only its hash.
_Avoid_: API key, agent token

**Hub Store**:
The SQLite database on the **Hub** (`hub.sqlite`) that holds **Machines**, **Join Token** hashes, and received **Usage Events**.
_Avoid_: Hub DB, server database

**Hub Config**:
The `hub.json` file on the **Hub** that is the single source of truth for server URL, subscriptions, logging defaults, and per-**Machine** overrides, editable by people, AI tools, and the web UI.
_Avoid_: Hub settings, server prefs, hub.toml

**Revision**:
The lowercase hex SHA-256 digest of the **Hub Config** file bytes, used as its `ETag`.
_Avoid_: Version, etag value

**Plan Catalog**:
The compiled-in collection of provider subscription plans and their monthly prices in integer nanodollars.
_Avoid_: Plan table, subscription list

**Collection Policy**:
The logging rules for one **Machine**, resolved from the **Hub Config** `logging` defaults and that **Machine**'s overrides: traces toggle, enabled tools, **Project** exclusions, and redaction settings.
_Avoid_: Sync config, agent filter

**Trace**:
Redacted session transcript content (prompts, replies, tool calls and outputs) that an **Agent** sends to its **Hub**.
_Avoid_: Transcript upload, raw log, conversation
