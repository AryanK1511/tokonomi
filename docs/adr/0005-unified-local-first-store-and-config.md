# Unified Local-First Store, Trace Archive, and Config

Each machine has one `tokonomi.sqlite` database and an adjacent **Trace Archive**. SQLite holds the local machine identity, usage, sessions, cursors, trace metadata and full-text index. A Hub also stores enrollment information and contributions from remote machines in that database. [ADR 0008](0008-diesel-for-the-tokonomi-store.md) covers schema ownership.

On the Hub host, [embedded collection](0007-single-hub-with-embedded-local-collection.md) writes directly to the same store and archive the dashboard reads. A standalone Agent can capture locally while offline or unenrolled. When it connects to a Hub, it uploads eligible pending records from the local machine only. Both processes read the same [configuration format](0004-json-config-as-source-of-truth.md).

## Considered Options

- **Separate `tokonomi.sqlite` and `hub.sqlite` with Hub-only trace storage:** Prevented capturing traces while the **Hub** was offline, risking transcript loss when tool logs rotated and forcing self-enrollment plus duplicate `.zst` blobs on a single Mac.
- **Two SQLite databases with a read-only local importer + hard-linked `.zst` blobs:** Avoided duplicating `.zst` bytes, but duplicated SQLite metadata, required watermark/tombstone tracking so Hub trace deletions wouldn't be re-imported, and split single-machine vs. Hub-on-coding-server flows.
- **Separate `config.json` and `hub.json`:** Duplicated `subscriptions` and forced users running both **Agent** and **Hub** on one computer to maintain two overlapping policy files.
- **Trace bytes as SQLite BLOBs or appendable per-session objects:** Made database backups larger or required tracking partial appends during retries.
