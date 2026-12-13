//! SQLite connections, schema and queries for the Tokonomi Store.
//! Behavior: spec/store.md

mod connection;
mod cursors;
mod events;
mod machines;
mod schema;
mod sessions;
mod traces;

pub(crate) use connection::table_exists;
pub use connection::{TokonomiStore, peek_local_machine_id};
pub use cursors::{SourceCursor, TraceCursor, effective_jsonl_cursor, effective_trace_cursor};
pub use events::QueryFilter;
pub use machines::LocalMachineRecord;
pub use schema::UNIFIED_SCHEMA_VERSION;
pub use sessions::{REFRESH_SESSION_SQL, UnifiedSessionRollup};
pub use traces::{LocalTraceChunkRecord, NewLocalTraceChunk, PurgeReport, ResyncReport};
