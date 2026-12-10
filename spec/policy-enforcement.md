# Tokonomi Specification — Project Exclusion Policy Enforcement, Agent Telemetry, Signal Shutdown & Hub Service

> Scope: **Project** exclusion matching (`exclude_projects` and `exclude_trace_projects`) in `tokonomi-core`, **Agent**-side enforcement in `EventSyncer`, `TraceShipper`, and `tokonomi agent run`, **Agent** host/version telemetry on enroll and heartbeat requests, OS signal shutdown (`SIGINT` and `SIGTERM`) for `tokonomi agent run`, background service installation for `tokonomi hub install-service`, and updated CLI `--help` output.
>
> Builds on `spec/config.md` (**Collection Policy** fields `exclude_projects` and `exclude_trace_projects`), `spec/agent.md` (**Project** attribution, `EventSyncer`, `TraceShipper`, `LiveWatcher`, `ServiceInstaller`), `spec/auth.md` (enroll and heartbeat requests), and `spec/hub.md` (`tokonomi hub` subcommands).

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: pure **Project** exclusion matching methods `CollectionPolicy::allows_project` and `CollectionPolicy::allows_trace_project`.
- **`crates/agent` (`tokonomi-agent`)**: `EventSyncer` **Project** exclusion with pagination past excluded rows, `TraceShipper` **Project**-aware shipping, enroll and heartbeat telemetry payloads (`os`, `arch`, `agent_version`), OS signal registration on `ShutdownSignal`, and **Hub** service rendering/installation through `ServiceInstaller`.
- **`crates/cli` (`tokonomi-cli`, binary `tokonomi`)**: **Project** resolution before trace shipping in `tokonomi agent run`, OS signal wiring in `tokonomi agent run`, `tokonomi hub install-service`, and updated `tokonomi --help` output.

---

## Pure Project Exclusion Matching (`POL`)

- `R-POL-1` [golden, proptest]: When evaluating a **Project** against `exclude_projects` or `exclude_trace_projects`, `CollectionPolicy` shall treat `None` or an empty **Project** string as allowed, ignore empty or whitespace-only patterns, and match a trimmed non-empty pattern case-insensitively in ASCII when the **Project** equals the pattern, when the pattern ends with `/*` and the **Project** begins with the prefix before `*`, or when the **Project** begins with the pattern immediately followed by `/`.
- `R-POL-2` [golden, proptest]: When `CollectionPolicy::allows_project` is queried, `CollectionPolicy` shall return `false` if any entry in `exclude_projects` matches the **Project** and `true` otherwise; when `CollectionPolicy::allows_trace_project` is queried, `CollectionPolicy` shall return `false` if any entry in `exclude_projects` or `exclude_trace_projects` matches the **Project** and `true` otherwise.

---

## Agent Event Syncer Project Exclusion (`POL`)

- `R-POL-3` [golden, negative]: When draining **Unsynced Events**, `EventSyncer` shall resolve each event's **Project** via the caller-supplied resolver and exclude every event whose resolved **Project** is disallowed by `CollectionPolicy::allows_project`, leaving excluded events in the **Local Store** with `synced_at` unset and sending no `/api/v1/agent/ingest` request when no allowed events remain.
- `R-POL-4` [golden]: While more than `500` **Unsynced Events** at the front of the **Local Store** belong to excluded **Projects**, `EventSyncer` shall advance past those excluded rows to deliver subsequent allowed **Unsynced Events** in batches of at most `500` and terminate with `SyncOutcome::Synced` or `SyncOutcome::Idle` without stalling.

---

## Agent Trace Shipper Project Exclusion (`POL`)

- `R-POL-5` [golden, negative]: Where a source's resolved **Project** is disallowed by `CollectionPolicy::allows_trace_project`, `TraceShipper` shall send no **Trace Chunk** upload for that source (whether JSONL or Antigravity DB) and shall leave its **Trace Cursor** unchanged.
- `R-POL-6` [golden]: When `tokonomi agent run --once` ships traces after scanning and syncing, the **Agent** shall resolve each source's **Project** from the session tracker, **Local Store**, or source metadata before calling `TraceShipper`, so **Projects** in `exclude_trace_projects` still sync **Usage Events** while sending no **Trace Chunks**, and **Projects** in `exclude_projects` send neither **Usage Events** nor **Trace Chunks**.

---

## Agent Telemetry (`POL`)

- `R-POL-7` [golden]: When the **Agent** sends a `POST /api/v1/agent/enroll` request, the **Agent** shall include `"os"`, `"arch"`, and `"agent_version"` fields matching the target OS, target CPU architecture, and crate version alongside `join_token` and `hostname`.
- `R-POL-8` [golden]: When `EventSyncer` sends a `POST /api/v1/agent/heartbeat` request, `EventSyncer` shall include `"os"`, `"arch"`, and `"agent_version"` fields matching the target OS, target CPU architecture, and crate version in the JSON payload.

---

## Agent OS Signal Shutdown (`POL`)

- `R-POL-9` [golden]: When `tokonomi agent run` receives `SIGTERM` or `SIGINT`, the **Agent** shall trigger its `ShutdownSignal`, stop the live filesystem watcher without error, exit with status `0`, and print its completed run summary.

---

## Hub Background Service & CLI Help (`POL`)

- `R-POL-10` [golden]: When invoked as `tokonomi hub install-service`, the CLI shall install through the `ServiceInstaller` boundary a macOS `launchd` plist (`sh.tokonomi.hub` under `Library/LaunchAgents/sh.tokonomi.hub.plist`) with `RunAtLoad` and `KeepAlive`, or a Linux `systemd --user` unit (`tokonomi-hub.service` under `.config/systemd/user/tokonomi-hub.service`) with `Restart=on-failure`, each executing `tokonomi hub serve` with the configured `--config` and `--db` paths.
- `R-POL-11` [golden]: When invoked with `--help`, `-h`, or `help`, the CLI shall list all `hub` subcommands: `serve`, `token create`, `machine list`, `machine revoke`, `traces reindex`, `traces delete`, and `install-service`.
