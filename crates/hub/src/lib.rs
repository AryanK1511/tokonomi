//! Serves Agent ingestion and the dashboard API, and manages Hub configuration.
//! Behavior: spec/hub.md

mod api;
pub mod assets;
mod audit;
mod auth;
mod browser;
mod clock;
mod config;
mod enrollment;
mod error;
mod indexer;
mod ingest;
mod owner;
mod query_tokens;
mod routes;
mod server;
mod sse;
mod state;

pub use audit::AuditWriter;
pub use clock::{Clock, SystemClock};
pub use enrollment::IssuedJoinToken;
pub use error::HubError;
pub use indexer::TRACE_INDEX_INTERVAL;
pub use query_tokens::IssuedQueryToken;
pub use routes::router;
pub use server::{serve, serve_with_shutdown, serve_with_startup};
pub use sse::HubStreamEvent;
pub use state::HubState;
pub use tokonomi_store::hub::{
    DeletionReport, IndexReport, MachineInfo, QueryTokenInfo, QueryTokenScope, TraceDeletion,
};

pub(crate) use error::{error_response, store_err};
