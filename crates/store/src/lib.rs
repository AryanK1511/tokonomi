//! SQLite connections, schema and queries for the Tokonomi Store.
//! Behavior: spec/store.md

pub mod hub;
mod connection;
mod cursors;
mod events;
mod inventory;
mod machines;
mod schema;
mod sessions;
mod traces;

pub use connection::{TokonomiStore, peek_local_machine_id};
pub use cursors::{SourceCursor, TraceCursor, effective_jsonl_cursor, effective_trace_cursor};
pub use events::{LocalQueueStats,QueryFilter,query_local_queue_stats};
pub use inventory::{KnownTools, peek_known_tools};
pub use machines::LocalMachineRecord;
pub use hub::SessionRollup as UnifiedSessionRollup;
pub use tokonomi_core::model::SubagentFilter;
pub use traces::{LocalTraceChunkRecord, NewLocalTraceChunk, PurgeReport, ResyncReport};
