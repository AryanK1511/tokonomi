# Diesel for the Local Store

> Superseded by [ADR 0005](0005-unified-local-first-store-and-config.md). The Local Store and its Diesel migrations were removed. The Tokonomi Store (`crates/store/src/unified.rs`) uses rusqlite with one embedded schema, and `tokonomi-hub-store` keeps Diesel only for its queries.

The Local Store had no schema versioning, and its SQL was checked only at runtime. We use Diesel (SQLite backend) for the Local Store: `schema.rs` lets the compiler check every query, and forward-only migrations are compiled into the binary and applied when the store opens. The Antigravity reader stays on rusqlite, because it reads a third-party schema that we neither own nor migrate.

## Considered Options

- **rusqlite + `rusqlite_migration`**: The smallest change, but the SQL stays unchecked until runtime.
- **SQLx**: Checks SQL at compile time but is async-first, which would force tokio onto a synchronous CLI that has no other use for it.
