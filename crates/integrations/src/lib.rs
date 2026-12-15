//! Registered coding tool readers and integration discovery.
//! Behavior in spec/collection.md, spec/agent.md and spec/config.md.

pub mod config;
pub mod custom;
pub mod history;
mod icons;
pub mod parsers;
mod sources;
pub mod t3;
pub(crate) use sources::files as reader;
pub mod registry;
pub(crate) use registry::tools;

pub use reader::tail as read_jsonl_tail;
pub use tools::antigravity::database::{
    AntigravityScanResult, read_antigravity_conversation_db, read_antigravity_trace_db,
};
