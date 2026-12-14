//! Tokonomi Store: the local SQLite database shared by the Agent and Hub on one machine, holding machine identity, usage events, sessions, trace chunks, scan cursors and sync bookkeeping.
//! Behavior: spec/store.md

mod error;
mod unified;

pub use error::StoreError;
pub use tokonomi_core::model::SubagentFilter;
pub use unified::*;
