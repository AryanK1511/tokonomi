# Tokonomi

> Self-hosted, open-source multi-machine AI subscription ROI tracker (`API-equivalent $ ÷ plan price`).

Tokonomi reads local usage logs from your AI coding tools—with **no OAuth and no API proxies**—and computes your exact API-equivalent spend and subscription ROI across all of your machines. Usage events never contain prompts or source code; optional redacted session traces can be shipped to your own self-hosted Hub when enabled by your machine's collection policy.

See [docs/context.md](docs/context.md), [GLOSSARY.md](GLOSSARY.md), [SPEC.md](SPEC.md), and [`spec/`](spec/) for the product context, domain language, and EARS specifications.

## Supported Tools (v1)

- **Claude Code** (`~/.claude/projects/`): main sessions, subagents (`*/subagents/*.jsonl`), thinking tokens, and 5m / 1h prompt caching.
- **OpenAI Codex** (`~/.codex/sessions/`, excluding `archived_sessions/`): rollout sessions, cached inputs, reasoning output, and subagents.
- **Antigravity** (`~/.gemini/antigravity-cli/conversations/*.db` and Orca-hosted `agy-sessions/*/conversations/*.db`): thinking & visible output and nested subagent conversations.

## Features (v1)

- **Exact integer pricing & ROI**: All costs and ROI ratios are computed in integer nanodollars and basis points (no floating-point arithmetic), with per-event long-context (`> 200k`) tiering, a bundled offline price catalog, automatic `ETag`-cached refreshes from LiteLLM and `models.dev`, and a compiled-in Plan Catalog with custom monthly USD overrides.
- **Local-first queue**: Deduplicated usage events and atomic incremental cursors stored in a WAL-mode SQLite database (`tokonomi.sqlite`).
- **Self-hosted multi-machine Hub**: Single-binary Axum server (`tokonomi hub serve`) backed by SQLite (`hub.sqlite`) with embedded web UI assets, one-time Join Tokens (`tkj_`), revocable Machine Secrets (`tks_`), live-reloaded `hub.json` configuration, and FTS5 search over redacted, zstd-compressed trace chunks.
- **Long-running Agent**: Recursive OS filesystem watcher (`notify`) with 300ms debounce, 5-minute periodic rescans, sleep/wake clock-jump recovery, git remote and `~`-path project attribution (with subagent inheritance), batched event sync with exponential backoff, per-project exclusion enforcement (`exclude_projects` and `exclude_trace_projects`), layered secret redaction, and clean `SIGINT`/`SIGTERM` shutdown.
- **Background services**: Native macOS `launchd` (`~/Library/LaunchAgents/`) and Linux `systemd --user` (`~/.config/systemd/user/`) installation for both the Agent and the Hub.

## Architecture

Tokonomi is organized as a Rust workspace:

| Crate | Purpose |
| --- | --- |
| `crates/core` (`tokonomi-core`) | Pure sans-IO domain model, deterministic SHA-256 event IDs, Claude/Codex/Antigravity parsers, integer pricing & Plan Catalog, collection policy matching, layered secret redaction, and trace chunking/compression. |
| `crates/store` (`tokonomi-store`) | Local SQLite WAL queue (`LocalStore`), atomic source & trace cursors, and read-only Antigravity database reader. |
| `crates/hub-store` (`tokonomi-hub-store`) | Hub SQLite schema & migrations (`HubStore`), session rollups, immutable `ChunkBlobStore` trace archive, and FTS5 trace search index. |
| `crates/agent` (`tokonomi-agent`) | Synchronous Agent runtime, enrollment & `HubClient` transport guard, live watcher, project attribution resolver, `EventSyncer`, `TraceShipper`, status reporting, and `launchd`/`systemd` service installer. |
| `crates/hub` (`tokonomi-hub`) | Self-hosted Axum HTTP server (`/api/v1/agent/*`, admin & config APIs), live `hub.json` reloader, and background trace indexer. |
| `crates/web-assets` (`tokonomi-web-assets`) | Embedded static web UI bundle (`web/`). |
| `crates/cli` (`tokonomi-cli`, binary `tokonomi`) | Unified CLI for `local`, `agent`, `hub`, and `pricing`. |

## Quickstart

Build the CLI from source (requires Rust 1.89+):

```sh
cargo build --release -p tokonomi-cli
```

### 1. Local Usage & ROI (Single Machine)

Scan local tool logs and display token totals, API-equivalent cost, plan price, and ROI:

```sh
# Default summary grouped by tool
tokonomi local

# Breakdown by model, subagent, or UTC day, with filters or JSON output
tokonomi local --by model --month 2026-12
tokonomi local --by day --tool claude_code --exclude-subagents --json
tokonomi local --no-scan --since 2026-12-01 --until 2026-12-31

# Force-refresh cached pricing catalogs (LiteLLM + models.dev)
tokonomi pricing update
```

### 2. Self-Hosted Hub

Start the Hub (creates `~/.config/tokonomi/hub.json` on first run and stores data in `~/.local/share/tokonomi/hub.sqlite`):

```sh
tokonomi hub serve

# Issue a 15-minute one-time join token for a new machine (or re-enroll with --machine <id>)
tokonomi hub token create

# Manage enrolled machines and indexed trace archives
tokonomi hub machine list
tokonomi hub machine revoke <machine_id>
tokonomi hub traces reindex
tokonomi hub traces delete --project github.com/org/repo

# Install Hub as a macOS launchd or Linux systemd --user service
tokonomi hub install-service
```

### 3. Machine Agent

Enroll a machine with a join token printed by the Hub, then run or install the background Agent:

```sh
# Enroll this machine (writes 0600 ~/.config/tokonomi/credentials.json)
tokonomi agent enroll https://hub.example.com tkj_...

# Run a single scan + sync + trace ship pass
tokonomi agent run --once

# Run continuously (stops cleanly on SIGINT / SIGTERM)
tokonomi agent run

# Inspect enrollment, local queue counts, and watched directories
tokonomi agent status
tokonomi agent status --json

# Mark all local usage events unsynced so the Agent re-pushes them to the Hub
tokonomi agent resync

# Install Agent as a macOS launchd or Linux systemd --user service
tokonomi agent install-service
```

## Development & Verification

```sh
# Run the full verification gate (rustfmt, clippy -D warnings, nextest, EARS spec-link check)
scripts/hooks/verify.sh

# Run the test suite directly
cargo nextest run --workspace

# Check EARS requirements and test oracle links
scripts/hooks/check-spec-links.sh
```

## License

[MIT](LICENSE)
