# Tokonomi

Tokonomi tracks AI coding activity from tool logs on one or more machines. It connects usage and costs to sessions, projects and optional traces.

## Language

**Tool**:
The application or custom agent a person uses to run a **Session**, such as Cursor or Claude Code.
_Avoid_: Agent, provider

**Provider**:
The service that served a model response, when known. The **Model** name alone does not identify the service.
_Avoid_: Model developer, billing vendor

**Model**:
The named model that generated a response, independent of the **Tool** and **Provider**.
_Avoid_: Provider, model family

**Reported Charges**:
The sum of explicit charges recorded by a **Tool** for the selected **Usage Events**. A recorded zero is a known amount. Missing charges contribute no amount.
_Avoid_: Total spend, estimated cost

**API-Equivalent Value**:
The estimated price of recorded token usage at the applicable **Rate Cards**, independent of what the user paid.
_Avoid_: Actual spend, savings

**Reporting Time Zone**:
The time zone that defines calendar boundaries and displayed timestamps for activity from all **Machines** in a dashboard view. It comes from the browser unless the user selects an override.
_Avoid_: Machine time, server time

**Integration**:
A way for Tokonomi to collect activity from a coding **Tool** on a **Machine**. A built-in **Integration** ships with Tokonomi, and a declarative **Integration** uses user-defined source and field mappings.
_Avoid_: Tool, account connection

**Integration Manifest**:
The portable definition of an **Integration**, including its identity, branding, capabilities and source defaults. A custom **Integration Manifest** also describes how to map source fields, while per-**Machine** preferences live in **Tokonomi Config**.
_Avoid_: User preferences, Tokonomi Config

**Usage Event**:
One **Tool**’s record of the tokens consumed by a single model response in a **Session**. Copies in other **Sessions** or on other **Machines** can describe the same response.
_Avoid_: Log line, request

**Response Identity**:
Evidence that two **Usage Events** describe the same response from the same **Tool**, even when recorded in different **Sessions** or on different **Machines**.
_Avoid_: File position, token count

**Source Cursor**:
The saved position for reading **Usage Events** from one **Tool** log file or database, including the parser checkpoint.
_Avoid_: Offset, bookmark

**Tokonomi Store**:
The single SQLite database (`tokonomi.sqlite`) on one **Machine** that holds its own **Usage Events**, **Source Cursors**, **Trace Cursors**, **Sessions**, **Trace Chunks**, FTS5 search index, and—when running a **Hub**—the **Hub Owner** account, **Browser Sessions**, enrolled **Machines** and hashes of **Setup Codes** and **Join Tokens**.
_Avoid_: Local Store, Hub Store, local queue, hub DB

**Unsynced Event**:
A **Usage Event** belonging to the **Local Machine** in the **Tokonomi Store** that a configured remote **Hub** has not yet received at its current token counts.
_Avoid_: Unsent event, pending event

**Unsynced Chunk**:
A **Trace Chunk** belonging to the **Local Machine** in the **Tokonomi Store** (`synced_at_us IS NULL`) that a configured remote **Hub** has not yet received.
_Avoid_: Pending blob, unsent chunk

**Session**:
One conversation in one **Tool** on one **Machine**, identified by the tool's session ID.
_Avoid_: Conversation, thread, cascade

**Subagent Session**:
A **Session** with its own ID that a parent **Session** started to perform part of its work. Its usage contributes to the parent’s total even when the parent itself was idle during the selected interval.
_Avoid_: Separate task, duplicate session

**Project**:
The repository or workspace a **Session** ran in, shared across worktrees and **Machines** with the same normalized Git origin. Without an origin, a **Project** is identified by its **Machine** and home-relative or absolute directory path.
_Avoid_: Repo, workspace, cwd

**Trace Cursor**:
The saved local capture position for one traced log file or database, including its current **Source Hash** and next chunk sequence number.
_Avoid_: Upload offset

**Source Hash**:
The opaque ID of one continuous byte stream of one traced source; it changes whenever the file is truncated or replaced.
_Avoid_: File hash, source ID

**Trace Chunk**:
One immutable, zstd-compressed sequence of whole lines from a **Tool** log or database export, identified by `(machine_id, tool, source_hash, seq)`.
_Avoid_: Trace blob, log segment

**Trace Archive**:
The immutable object store (`traces/` next to `tokonomi.sqlite`) on a **Machine** that holds **Trace Chunks** under S3-style keys, shared directly by the local **Agent** and local **Hub**.
_Avoid_: Blob store, bucket, encrypted archive

**Rate Card**:
The known integer prices in microdollars per million tokens for a **Model** and optional **Provider**, including any long-context rates. An absent rate is unknown. An explicit zero is a known price.
_Avoid_: Price entry, rate row

**Price Catalog**:
A timestamped collection of **Rate Cards** that distinguishes sources and **Providers** for the same **Model**.
_Avoid_: Price table, pricing database

**Cached Catalog**:
The on-disk **Price Catalog** refreshed from upstream LiteLLM and `models.dev` feeds with HTTP `ETag` metadata.
_Avoid_: Local cache, downloaded prices

**Hub**:
The self-hosted server (`tokonomi hub serve`) that serves the web UI over the **Tokonomi Store** and **Trace Archive**, optionally runs local log collection on its host **Machine**, indexes **Trace Chunks** into FTS5, and receives **Usage Events** and **Trace Chunks** from enrolled remote **Agents**.
_Avoid_: Server, backend, dashboard

**Hub Owner**:
The person whose account grants full access to a **Hub**’s dashboard, activity and settings. The account has a permanent **User ID**.
_Avoid_: Machine owner, admin

**User ID**:
The permanent identifier of a person’s account on a **Hub**, independent of their name, email address and sign-in method.
_Avoid_: Email, Machine ID

**Browser Session**:
An authenticated sign-in to the **Hub** that a browser retains across visits.
_Avoid_: Session, login token

**Agent**:
The background process on one **Machine** that scans tool logs into the **Tokonomi Store** and **Trace Archive** and—when enrolled with a remote **Hub**—pushes **Unsynced Events** and **Unsynced Chunks**.
_Avoid_: Collector, daemon, client

**Machine**:
One computer tracked in the **Tokonomi Store**, identified by an `m_` machine ID.
_Avoid_: Host, device, node

**Local Machine**:
The single **Machine** row (`is_local = true`, `secret_hash = NULL`) in a **Tokonomi Store** representing the computer hosting that database, generated persistently on first open.
_Avoid_: Self machine, host row

**Remote Machine**:
A computer enrolled with a **Hub** on another computer. Its **Agent** reads local coding tool logs and syncs permitted usage and **Traces** to the **Hub**.
_Avoid_: Cloud agent, managed session

**Setup Code**:
A one-time code issued on the **Hub** host to authorize creation of the **Hub Owner** account.
_Avoid_: Join Token, invitation code

**Join Token**:
A one-time, short-lived token that the **Hub** shows in its UI to register a new remote **Machine** or re-enroll an existing one.
_Avoid_: Invite code, enrollment key

**Machine Secret**:
The long-lived, revocable credential an **Agent** uses to authenticate to a remote **Hub**. The **Hub** stores only its hash.
_Avoid_: API key, agent token

**Tokonomi Config**:
The single `config.json` file on a **Machine** (`~/.config/tokonomi/config.json`) that holds **Agent** sources, watcher settings, **Capture Policy**, **Sync Policy**, and optional **Hub** server, local collection, and fleet logging overrides, editable by people, AI tools, and the web UI.
_Avoid_: Hub Config, hub.json, local config, hub.toml

**Initial Config**:
The **Tokonomi Config** the CLI writes when none exists: the defaults, with an absolute `db_path` and an empty `sources` object that inherits default folders.
_Avoid_: Bootstrap config, generated config, seed config

**Revision**:
The lowercase hex SHA-256 digest of the **Tokonomi Config** file bytes, used as its `ETag`.
_Avoid_: Version, etag value

**Capture Policy**:
The local logging rules in **Tokonomi Config** (`capture`) that govern what the **Agent** saves into the local **Tokonomi Store** and **Trace Archive** while offline or unenrolled: traces toggle, **Project** exclusions and an optional trace retention window. Which Tools are captured at all is set per Tool in `sources`.
_Avoid_: Local logging config, offline filter

**Sync Policy**:
The local upload toggles in **Tokonomi Config** (`sync.usage`, `sync.traces`) that govern whether the **Agent** pushes local **Unsynced Events** and **Unsynced Chunks** to an enrolled remote **Hub**.
_Avoid_: Upload toggle, push flags

**Collection Policy**:
The logging rules resolved by a **Hub** from `hub.logging` defaults and a remote **Machine**'s overrides: traces toggle, enabled **Tools** and **Project** exclusions.
_Avoid_: Sync config, agent filter

**Trace**:
Original **Session** transcript content (prompts, replies, tool calls and outputs) captured locally into the **Trace Archive** and optionally synced to a remote **Hub**.
_Avoid_: Transcript upload, raw log, conversation

## Distribution

**Tokonomi Build**:
One platform's executable with the **Hub**, **Agent** and dashboard, identified by its target version, source commit, platform and executable digest.
_Avoid_: Release, installer

**Tokonomi Release**:
A named set of **Tokonomi Builds** for all supported platforms. A release candidate and the stable release promoted from it have different labels and share the same **Tokonomi Builds**.
_Avoid_: Build, channel, **Revision**
