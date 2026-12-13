//! Watches tool logs, resolves projects, captures traces and syncs usage to a Hub.
//! Behavior: spec/agent.md

pub mod auth;
pub mod capture;
pub mod config;
pub mod init;
pub mod lifecycle;
pub mod project;
pub mod service;
pub mod sync;
pub mod watcher;

pub use capture::capturer as trace_capturer;
pub use capture::source as trace_source;
pub use config::live as live_config;
pub use sync::traces as trace_syncer;

pub mod syncer {
    pub use crate::sync::backoff::{
        BACKOFF_MAX_SECS, BACKOFF_MIN_SECS, BackoffState, JitterRng, SystemJitterRng,
    };
    pub use crate::sync::events::{
        EventSyncer, LocalQueueStats, MAX_INGEST_BATCH, SyncError, SyncOutcome,
        query_local_queue_stats,
    };
}
