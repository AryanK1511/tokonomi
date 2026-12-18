//! Read-only `tokonomi query` CLI commands backed by `tokonomi-client`.
//! Behavior: spec/hub.md

mod args;
mod output;
mod run;

pub(crate) use run::run_query;
pub use run::run_query_with_transport;
