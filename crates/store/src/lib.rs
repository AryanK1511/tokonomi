//! SQLite connections, schema and queries for the Tokonomi Store.
//! Behavior: spec/store.md

mod connection;
mod credit;
mod limits;
mod prices;
pub use limits::PlanUsage;
mod repair;
pub use credit::Credits;
pub use repair::{Correction, PendingRepair};
mod cursors;
mod error;
mod events;
pub mod hub;
mod inventory;
mod machines;
mod schema;
mod sessions;
mod titles;
mod traces;

pub use connection::{TokonomiStore, peek_local_machine_id};
pub use cursors::{SourceCursor, TraceCursor, effective_jsonl_cursor, effective_trace_cursor};
pub use error::StoreError;
pub use events::{LocalQueueStats, QueryFilter, query_local_queue_stats};
pub use hub::SessionRollup as UnifiedSessionRollup;
pub use inventory::{KnownTools, peek_known_tools};
pub use machines::LocalMachineRecord;
pub use tokonomi_core::model::SubagentFilter;
pub use traces::{LocalTraceChunkRecord, NewLocalTraceChunk, PurgeReport, ResyncReport};

pub use titles::{PendingTitle, TitleResult};
