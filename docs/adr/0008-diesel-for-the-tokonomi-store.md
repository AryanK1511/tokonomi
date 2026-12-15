# One Diesel store for the Agent and Hub

Under [ADR 0005](0005-unified-local-first-store-and-config.md), the Agent and Hub share one SQLite database. [`crates/store`](../../crates/store) owns all Tokonomi database queries and runs [embedded Diesel migrations](../../crates/store/migrations) on open. V1 starts with a fresh schema. It refuses incompatible pre-release databases and preserves their contents.

Use Diesel's typed queries for routine reads and writes and SQL through Diesel for full-text search and complex reports. Integrations may use rusqlite to read third-party databases whose schemas Tokonomi does not control.

## Considered Options

- **Keep both store crates.** This saves a rewrite but leaves two places to maintain connection settings and query behavior for the same database.
- **Consolidate on rusqlite with a migration library.** This simplifies the current migration code but requires rewriting the Hub's typed queries and loses their compile-time checks.
