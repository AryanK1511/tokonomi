# One Diesel store for the Agent and Hub

The Agent and Hub share one SQLite database under [ADR 0005](0005-unified-local-first-store-and-config.md), but the current store manages migrations by hand while the Hub opens a second connection through Diesel. For v1, `crates/store` will own both sets of queries and run embedded Diesel migrations on open, starting with a single fresh schema. Pre-release databases have no upgrade path.

Use Diesel's typed queries for routine reads and writes and SQL through Diesel for full-text search and complex reports. Integrations may still use rusqlite to read third-party databases whose schemas Tokonomi does not control.

## Considered Options

- **Keep both store crates.** This saves a rewrite but leaves two places to maintain connection settings and query behavior for the same database.
- **Consolidate on rusqlite with a migration library.** This simplifies the current migration code but requires rewriting the Hub's typed queries and loses their compile-time checks.
