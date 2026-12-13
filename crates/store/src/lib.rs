//! Tokonomi Store: the local SQLite database shared by the Agent and Hub on one machine, holding machine identity, usage events, sessions, trace chunks, scan cursors and sync bookkeeping.
//! Behavior: spec/store.md

mod antigravity_reader;
mod error;
mod unified;

pub use antigravity_reader::{AntigravityScanResult, read_antigravity_conversation_db};
pub use error::StoreError;
pub use tokonomi_core::model::SubagentFilter;
pub use unified::*;
