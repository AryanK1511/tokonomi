# Diesel for the Local Store

> Historical decision. [ADR 0005](0005-unified-local-first-store-and-config.md) unified the stores. [ADR 0008](0008-diesel-for-the-tokonomi-store.md) describes the current Diesel migrations and queries.

The original Local Store had no schema versioning, and its SQL was checked only at runtime. We chose Diesel's SQLite backend for typed queries and embedded migrations applied on open. The Antigravity reader continued to use rusqlite for a third-party schema.

## Considered Options

- **rusqlite + `rusqlite_migration`**: The smallest change, but the SQL stays unchecked until runtime.
- **SQLx**: Checks SQL at compile time but is async-first, which would force tokio onto a synchronous CLI that has no other use for it.
