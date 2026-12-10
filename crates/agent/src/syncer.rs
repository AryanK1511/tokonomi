use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::LocalStore;

use crate::policy::{CollectionPolicy, MAX_INGEST_BATCH_SIZE, extract_policy_from_response};
use crate::transport::{HubTransport, INGEST_PATH, TransportError, validate_hub_url};

pub const BACKOFF_MIN_SECS: u64 = 1;
pub const BACKOFF_MAX_SECS: u64 = 60;

pub trait JitterRng {
    fn next_u64(&mut self) -> u64;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct SystemJitterRng;

impl JitterRng for SystemJitterRng {
    fn next_u64(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::from(d.subsec_nanos()))
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407)
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct BackoffState {
    failures: u32,
}

impl BackoffState {
    pub fn new() -> Self {
        Self { failures: 0 }
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn record_failure(&mut self, rng: &mut dyn JitterRng) -> Duration {
        let shift = self.failures.min(6);
        self.failures = self.failures.saturating_add(1);

        let min_ms = BACKOFF_MIN_SECS * 1_000;
        let max_ms = BACKOFF_MAX_SECS * 1_000;
        let raw_ms = (min_ms << shift).min(max_ms);
        let low_ms = (raw_ms * 80 / 100).max(min_ms);
        let high_ms = (raw_ms * 120 / 100).min(max_ms);
        let span = high_ms.saturating_sub(low_ms);
        let jittered_ms = if span == 0 {
            low_ms
        } else {
            low_ms + (rng.next_u64() % (span + 1))
        };
        Duration::from_millis(jittered_ms)
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IngestEvent {
    pub event_id: String,
    pub tool: Tool,
    pub model: String,
    pub session_id: String,
    pub is_subagent: bool,
    pub subagent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub timestamp_us: i64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
    pub cache_write_1h_tokens: u64,
}

impl IngestEvent {
    pub fn from_usage_event(event: &UsageEvent, project: Option<String>) -> Self {
        Self {
            event_id: event.event_id.clone(),
            tool: event.tool,
            model: event.model.clone(),
            session_id: event.session_id.clone(),
            is_subagent: event.is_subagent,
            subagent_id: event.subagent_id.clone(),
            project,
            timestamp_us: event.timestamp.as_microsecond(),
            input_tokens: event.tokens.input_tokens,
            output_tokens: event.tokens.output_tokens,
            thinking_tokens: event.tokens.thinking_tokens,
            cache_read_tokens: event.tokens.cache_read_tokens,
            cache_write_5m_tokens: event.tokens.cache_write_5m_tokens,
            cache_write_1h_tokens: event.tokens.cache_write_1h_tokens,
        }
    }
}

#[derive(Serialize)]
struct IngestPayload<'a> {
    machine_id: &'a str,
    events: Vec<IngestEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyncOutcome {
    Idle,
    Synced {
        batches_sent: u64,
        events_synced: u64,
        policy_updated: bool,
    },
    BackedOff {
        retry_after: Duration,
    },
    RetryScheduled {
        delay: Duration,
        status: Option<u16>,
        reason: String,
    },
    Revoked,
}

#[derive(Debug, Error)]
pub enum SyncError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("SQLite queue error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug)]
pub struct EventSyncer {
    hub_url: String,
    machine_id: String,
    machine_secret: String,
    backoff: BackoffState,
    revoked: bool,
    policy: CollectionPolicy,
    next_retry_at: Option<Instant>,
}

impl EventSyncer {
    pub fn new(
        hub_url: String,
        machine_id: String,
        machine_secret: String,
        allow_insecure_http: bool,
        policy: CollectionPolicy,
    ) -> Result<Self, SyncError> {
        let normalized_url = validate_hub_url(&hub_url, allow_insecure_http)?;
        Ok(Self {
            hub_url: normalized_url,
            machine_id,
            machine_secret,
            backoff: BackoffState::new(),
            revoked: false,
            policy,
            next_retry_at: None,
        })
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked
    }

    pub fn policy(&self) -> &CollectionPolicy {
        &self.policy
    }

    pub fn backoff_failures(&self) -> u32 {
        self.backoff.failures()
    }

    pub fn drain_once<F>(
        &mut self,
        store: &mut LocalStore,
        transport: &dyn HubTransport,
        project_lookup: F,
        now_mono: Instant,
        now_wall: Timestamp,
        rng: &mut dyn JitterRng,
    ) -> Result<SyncOutcome, SyncError>
    where
        F: Fn(&UsageEvent) -> Option<String>,
    {
        if self.revoked {
            return Ok(SyncOutcome::Revoked);
        }

        if let Some(retry_at) = self.next_retry_at {
            if now_mono < retry_at {
                return Ok(SyncOutcome::BackedOff {
                    retry_after: retry_at.saturating_duration_since(now_mono),
                });
            }
        }

        let endpoint = format!("{}{INGEST_PATH}", self.hub_url);
        let mut batches_sent = 0u64;
        let mut events_synced = 0u64;
        let mut policy_updated = false;

        loop {
            let batch_limit = self.policy.max_batch_size.clamp(1, MAX_INGEST_BATCH_SIZE);
            let batch = store.fetch_unsent_batch(batch_limit)?;
            if batch.is_empty() {
                break;
            }

            let event_ids: Vec<String> = batch.iter().map(|ev| ev.event_id.clone()).collect();
            let ingest_events: Vec<IngestEvent> = batch
                .iter()
                .map(|ev| IngestEvent::from_usage_event(ev, project_lookup(ev)))
                .collect();
            let body = serde_json::to_vec(&IngestPayload {
                machine_id: &self.machine_id,
                events: ingest_events,
            })?;

            match transport.post_json(&endpoint, Some(&self.machine_secret), &body) {
                Ok(resp) if resp.status == 200 => {
                    store.mark_synced(&event_ids, now_wall)?;
                    self.backoff.reset();
                    self.next_retry_at = None;
                    batches_sent = batches_sent.saturating_add(1);
                    events_synced = events_synced
                        .saturating_add(u64::try_from(event_ids.len()).unwrap_or(u64::MAX));
                    if let Some(new_policy) = extract_policy_from_response(&resp.body) {
                        if new_policy != self.policy {
                            self.policy = new_policy;
                            policy_updated = true;
                        }
                    }
                }
                Ok(resp) if resp.status == 401 => {
                    self.revoked = true;
                    return Ok(SyncOutcome::Revoked);
                }
                Ok(resp) => {
                    let delay = self.backoff.record_failure(rng);
                    self.next_retry_at = Some(now_mono + delay);
                    return Ok(SyncOutcome::RetryScheduled {
                        delay,
                        status: Some(resp.status),
                        reason: resp.body_text(),
                    });
                }
                Err(err) => {
                    let delay = self.backoff.record_failure(rng);
                    self.next_retry_at = Some(now_mono + delay);
                    return Ok(SyncOutcome::RetryScheduled {
                        delay,
                        status: None,
                        reason: err.to_string(),
                    });
                }
            }
        }

        if batches_sent == 0 {
            Ok(SyncOutcome::Idle)
        } else {
            Ok(SyncOutcome::Synced {
                batches_sent,
                events_synced,
                policy_updated,
            })
        }
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LocalQueueStats {
    pub total_events: u64,
    pub synced_events: u64,
    pub unsynced_events: u64,
    pub last_synced_at_secs: Option<i64>,
}

pub fn query_local_queue_stats(db_path: &Path) -> Result<LocalQueueStats, SyncError> {
    if !db_path.exists() {
        return Ok(LocalQueueStats::default());
    }
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    let (total, synced, last_synced): (i64, i64, Option<i64>) = conn.query_row(
        "SELECT COUNT(*), COUNT(synced_at), MAX(synced_at) FROM usage_events",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let total_u64 = u64::try_from(total).unwrap_or(0);
    let synced_u64 = u64::try_from(synced).unwrap_or(0);
    Ok(LocalQueueStats {
        total_events: total_u64,
        synced_events: synced_u64,
        unsynced_events: total_u64.saturating_sub(synced_u64),
        last_synced_at_secs: last_synced,
    })
}

pub fn reset_local_sync_state(db_path: &Path) -> Result<u64, SyncError> {
    // Ensure schema is initialized via LocalStore if DB exists or is new
    let _store = LocalStore::open(db_path)?;
    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    let affected = conn.execute("UPDATE usage_events SET synced_at = NULL", [])?;
    Ok(u64::try_from(affected).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::HubResponse;
    use tempfile::TempDir;

    struct ZeroRng;
    impl JitterRng for ZeroRng {
        fn next_u64(&mut self) -> u64 {
            0
        }
    }

    struct MaxRng;
    impl JitterRng for MaxRng {
        fn next_u64(&mut self) -> u64 {
            u64::MAX
        }
    }

    #[test]
    fn backoff_exponential_bounds_and_system_rng() {
        let mut sys = SystemJitterRng;
        let first_sys = sys.next_u64();
        let varies = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(1));
            sys.next_u64() != first_sys
        });
        assert!(varies);

        let mut b_low = BackoffState::new();
        let mut z = ZeroRng;
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(1_000));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(1_600));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(3_200));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(6_400));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(12_800));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(25_600));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(48_000));
        assert_eq!(b_low.record_failure(&mut z), Duration::from_millis(48_000));

        let mut b_high = BackoffState::new();
        let mut m = MaxRng;
        assert_eq!(b_high.record_failure(&mut m), Duration::from_millis(1_150));
        assert_eq!(b_high.record_failure(&mut m), Duration::from_millis(2_200));
        for _ in 0..8 {
            let d = b_high.record_failure(&mut m);
            assert!(d <= Duration::from_secs(60));
        }
    }

    #[test]
    fn syncer_rejects_insecure_url_and_stats_handles_missing_db()
    -> Result<(), Box<dyn std::error::Error>> {
        let err = EventSyncer::new(
            "http://remote.example.com".to_owned(),
            "m".to_owned(),
            "tks_1".to_owned(),
            false,
            CollectionPolicy::default(),
        );
        assert!(matches!(err, Err(SyncError::Transport(_))));

        let dir = TempDir::new()?;
        let stats = query_local_queue_stats(&dir.path().join("absent.sqlite"))?;
        assert_eq!(stats, LocalQueueStats::default());
        Ok(())
    }

    struct FixedTransport(u16);

    impl HubTransport for FixedTransport {
        fn post_json(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _json_body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            Ok(HubResponse {
                status: self.0,
                body: Vec::new(),
            })
        }

        fn post_binary(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _content_type: &str,
            _headers: &[(&str, &str)],
            _body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            Ok(HubResponse {
                status: self.0,
                body: Vec::new(),
            })
        }
    }

    fn event(key: &str) -> UsageEvent {
        UsageEvent {
            event_id: key.to_owned(),
            tool: Tool::ClaudeCode,
            model: "m".to_owned(),
            session_id: "s".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: tokonomi_core::model::TokenCounts::default(),
        }
    }

    #[test]
    fn server_error_schedules_retry_that_gates_next_drain() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut store = LocalStore::open_in_memory()?;
        store.upsert_event(&event("e1"))?;
        let mut syncer = EventSyncer::new(
            "https://hub.example.com".to_owned(),
            "m".to_owned(),
            "tks_1".to_owned(),
            false,
            CollectionPolicy::default(),
        )?;
        assert!(!syncer.is_revoked());
        let now = Instant::now();
        let first = syncer.drain_once(
            &mut store,
            &FixedTransport(503),
            |_| None,
            now,
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        assert!(matches!(
            first,
            SyncOutcome::RetryScheduled {
                status: Some(503),
                ..
            }
        ));
        let second = syncer.drain_once(
            &mut store,
            &FixedTransport(200),
            |_| None,
            now,
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        assert_eq!(
            second,
            SyncOutcome::BackedOff {
                retry_after: Duration::from_millis(1_000)
            }
        );
        Ok(())
    }

    #[test]
    fn queue_stats_and_resync_round_trip_on_disk() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("t.sqlite");
        {
            let mut store = LocalStore::open(&db)?;
            for key in ["a", "b", "c"] {
                store.upsert_event(&event(key))?;
            }
            store.mark_synced(
                &["a".to_owned(), "b".to_owned()],
                Timestamp::from_second(42)?,
            )?;
        }
        assert_eq!(
            query_local_queue_stats(&db)?,
            LocalQueueStats {
                total_events: 3,
                synced_events: 2,
                unsynced_events: 1,
                last_synced_at_secs: Some(42),
            }
        );
        assert_eq!(reset_local_sync_state(&db)?, 3);
        assert_eq!(query_local_queue_stats(&db)?.synced_events, 0);
        Ok(())
    }
}
