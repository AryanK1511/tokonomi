# Unified Local-First Store, Trace Archive, and Config

Every **Machine** keeps its usage, **Sessions**, **Trace Chunks**, FTS5 search index, cursors, and—when hosting a **Hub**—enrolled remote **Machines** and **Join Tokens** in one `tokonomi.sqlite` database alongside one immutable, S3-keyed **Trace Archive** (`traces/<machine_id>/<tool>/<source_hash>/<seq:08>.zst`) behind `ChunkBlobStore`, governed by one `config.json`. On first run, the store creates one persistent **Local Machine** row (`is_local = true`, `secret_hash = NULL`) so the **Agent** captures redacted **Trace Chunks** locally even while offline or unenrolled (surviving 30-day tool log rotation), the local **Hub** / `tokonomi dashboard` reads and searches them directly with zero upload or file duplication, and remote **Hub** sync pushes only the **Local Machine**'s `synced_at IS NULL` rows.

## Considered Options

- **Separate `tokonomi.sqlite` and `hub.sqlite` with Hub-only trace storage (previous ADR 0004):** Prevented capturing traces while the **Hub** was offline, losing transcripts after Claude Code's 30-day log cleanup and forcing self-enrollment plus duplicate `.zst` blobs on a single Mac.
- **Two SQLite databases with a read-only local importer + hard-linked `.zst` blobs:** Avoided duplicating `.zst` bytes, but duplicated SQLite metadata, required watermark/tombstone tracking so Hub trace deletions wouldn't be re-imported, and split single-machine vs. Hub-on-coding-server flows.
- **Separate `config.json` and `hub.json`:** Duplicated `subscriptions` and forced users running both **Agent** and **Hub** on one computer to maintain two overlapping policy files.
- **Trace bytes as SQLite BLOBs or appendable per-session objects:** Bloated `tokonomi.sqlite` and broke S3/R2/MinIO compatibility and idempotent retries.
