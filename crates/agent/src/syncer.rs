//! Agent synchronization and retry state. Behavior in spec/agent.md.

pub use crate::sync::backoff::{
    BACKOFF_MAX_SECS, BACKOFF_MIN_SECS, BackoffState, JitterRng, SystemJitterRng,
};
pub use crate::sync::events::{
    EventSyncer, LocalQueueStats, MAX_INGEST_BATCH, SyncError, SyncOutcome, query_local_queue_stats,
};
