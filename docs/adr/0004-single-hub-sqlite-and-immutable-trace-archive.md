# One Hub SQLite Database and an Immutable, S3-Keyed Trace Archive

The **Hub** keeps usage, **Sessions**, **Trace Chunk** metadata, and the FTS5 search index in one `hub.sqlite`, owned and migrated only by `tokonomi-hub-store`, which hides Diesel behind domain methods so a Postgres backend can replace it later. Raw trace bytes live outside SQLite as immutable, redacted, zstd-compressed objects under S3-style keys (`traces/<machine_id>/<tool>/<source_hash>/<seq:08>.zst`) behind a four-method `ChunkBlobStore` trait, with a zero-config local filesystem backend; S3, R2, or MinIO plug into the same trait. Objects are never appended to, so every backend behaves the same, and the FTS5 index can always be rebuilt from the archive.

## Considered Options

- **Separate `traces_fts.sqlite`:** Keeps the search index away from usage data, but splits transactions, backups, and deletions across two files for no gain at single-user scale.
- **Trace bytes as SQLite BLOBs:** One file to back up, but `hub.sqlite` grows without bound and cannot move to object storage.
- **Appendable per-session objects:** Fewer objects, but S3 has no append, and a rewrite on every upload would make retries non-idempotent.

## Merging with `tokonomi-hub`

`spec/auth.md` (branch `AryanK1511/spec-config`) gives `crates/hub` its own migration `2026-12-09-000000_create_hub_auth`. `tokonomi-hub-store` carries a byte-identical copy of that migration folder under the same version, followed by its own storage migration. When both land, delete the folder from `crates/hub/migrations` and make `HubState::open` delegate to `HubStore::open`; applied databases see no change. Only `tokonomi-hub-store` may embed `hub.sqlite` migrations.
