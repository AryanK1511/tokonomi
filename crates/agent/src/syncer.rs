use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokonomi_core::config::{
    CapturePolicy, CollectionPolicy, SyncPolicy, resolve_effective_sync_filter,
};
use tokonomi_core::model::UsageEvent;
use tokonomi_store::error::StoreError;
use tokonomi_store::store::LocalStore;
use tokonomi_store::unified::TokonomiStore;

use crate::auth::{AgentAuthError, AgentEndpoint, HubClient, heartbeat_payload};

pub const MAX_INGEST_BATCH: usize = 500;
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyncOutcome {
    Idle,
    Synced {
        batches_sent: u64,
        events_synced: u64,
    },
    BackedOff {
        retry_after: Duration,
    },
    RetryScheduled {
        delay: Duration,
        reason: String,
    },
    Revoked,
}

#[derive(Debug, Error)]
pub enum SyncError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Default)]
pub struct EventSyncer {
    backoff: BackoffState,
    next_retry_at: Option<Instant>,
}

fn collect_allowed_batch<F>(
    store: &LocalStore,
    policy: &CollectionPolicy,
    project_of: &mut F,
) -> Result<Vec<UsageEvent>, SyncError>
where
    F: FnMut(&UsageEvent) -> Option<String>,
{
    let fetch_limit = if policy.exclude_projects.is_empty() {
        MAX_INGEST_BATCH
    } else {
        usize::MAX
    };
    let rows = store.fetch_unsent_batch_for_tools(fetch_limit, &policy.tools)?;
    let mut allowed = Vec::new();
    for mut event in rows {
        if let Some(project) = project_of(&event) {
            event.project = Some(project);
        }
        if policy.allows_project(event.project.as_deref()) {
            allowed.push(event);
            if allowed.len() == MAX_INGEST_BATCH {
                break;
            }
        }
    }
    Ok(allowed)
}

impl EventSyncer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn backoff_failures(&self) -> u32 {
        self.backoff.failures()
    }

    fn schedule_retry(
        &mut self,
        now_mono: Instant,
        rng: &mut dyn JitterRng,
        reason: String,
    ) -> SyncOutcome {
        let delay = self.backoff.record_failure(rng);
        self.next_retry_at = Some(now_mono + delay);
        SyncOutcome::RetryScheduled { delay, reason }
    }

    pub fn drain_once<F>(
        &mut self,
        store: &mut LocalStore,
        client: &mut HubClient,
        mut project_of: F,
        now_mono: Instant,
        now_wall: Timestamp,
        rng: &mut dyn JitterRng,
    ) -> Result<SyncOutcome, SyncError>
    where
        F: FnMut(&UsageEvent) -> Option<String>,
    {
        if client.is_stopped() {
            return Ok(SyncOutcome::Revoked);
        }
        if let Some(retry_at) = self.next_retry_at {
            if now_mono < retry_at {
                return Ok(SyncOutcome::BackedOff {
                    retry_after: retry_at.saturating_duration_since(now_mono),
                });
            }
        }

        let mut batches_sent = 0u64;
        let mut events_synced = 0u64;
        loop {
            let (endpoint, body, event_ids) = if let Some(policy) = client.policy() {
                let batch = collect_allowed_batch(store, policy, &mut project_of)?;
                if batch.is_empty() {
                    break;
                }
                let ids: Vec<String> = batch.iter().map(|e| e.event_id.clone()).collect();
                let body = serde_json::to_string(&json!({ "events": batch }))?;
                (AgentEndpoint::Ingest, body, ids)
            } else {
                (AgentEndpoint::Heartbeat, heartbeat_payload(), Vec::new())
            };
            match client.post(endpoint, &body) {
                Ok(resp) if resp.status == 200 => {
                    if client.policy().is_none() {
                        let reason = "hub response carried no collection policy".to_owned();
                        return Ok(self.schedule_retry(now_mono, rng, reason));
                    }
                    self.backoff.reset();
                    self.next_retry_at = None;
                    if !event_ids.is_empty() {
                        store.mark_synced(&event_ids, now_wall)?;
                        batches_sent += 1;
                        events_synced += u64::try_from(event_ids.len()).unwrap_or(u64::MAX);
                    }
                }
                Err(AgentAuthError::ReEnrollRequired) => return Ok(SyncOutcome::Revoked),
                Ok(resp) => {
                    let reason = format!("hub responded HTTP {}", resp.status);
                    return Ok(self.schedule_retry(now_mono, rng, reason));
                }
                Err(err) => return Ok(self.schedule_retry(now_mono, rng, err.to_string())),
            }
        }

        if batches_sent == 0 {
            Ok(SyncOutcome::Idle)
        } else {
            Ok(SyncOutcome::Synced {
                batches_sent,
                events_synced,
            })
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit store, client, policies, clocks, and rng keep sync deterministic in tests"
    )]
    pub fn drain_unified_once(
        &mut self,
        store: &mut TokonomiStore,
        client: &mut HubClient,
        capture: &CapturePolicy,
        sync: &SyncPolicy,
        now_mono: Instant,
        now_wall: Timestamp,
        rng: &mut dyn JitterRng,
    ) -> Result<SyncOutcome, SyncError> {
        if client.is_stopped() {
            return Ok(SyncOutcome::Revoked);
        }
        if let Some(retry_at) = self.next_retry_at {
            if now_mono < retry_at {
                return Ok(SyncOutcome::BackedOff {
                    retry_after: retry_at.saturating_duration_since(now_mono),
                });
            }
        }

        let mut batches_sent = 0u64;
        let mut events_synced = 0u64;
        loop {
            let (endpoint, body, event_ids) = if let Some(remote) = client.policy() {
                let filter = resolve_effective_sync_filter(capture, sync, remote);
                let batch: Vec<UsageEvent> = if filter.sync_usage {
                    store
                        .list_local_unsynced_events(usize::MAX)?
                        .into_iter()
                        .filter(|e| filter.allows_usage(e.tool, e.project.as_deref()))
                        .take(MAX_INGEST_BATCH)
                        .collect()
                } else {
                    Vec::new()
                };
                if batch.is_empty() {
                    break;
                }
                let ids: Vec<String> = batch.iter().map(|e| e.event_id.clone()).collect();
                let body = serde_json::to_string(&json!({ "events": batch }))?;
                (AgentEndpoint::Ingest, body, ids)
            } else {
                (AgentEndpoint::Heartbeat, heartbeat_payload(), Vec::new())
            };
            match client.post(endpoint, &body) {
                Ok(resp) if resp.status == 200 => {
                    if client.policy().is_none() {
                        let reason = "hub response carried no collection policy".to_owned();
                        return Ok(self.schedule_retry(now_mono, rng, reason));
                    }
                    self.backoff.reset();
                    self.next_retry_at = None;
                    if !event_ids.is_empty() {
                        store.mark_local_events_synced(&event_ids, now_wall)?;
                        batches_sent += 1;
                        events_synced += u64::try_from(event_ids.len()).unwrap_or(u64::MAX);
                    }
                }
                Err(AgentAuthError::ReEnrollRequired) => return Ok(SyncOutcome::Revoked),
                Ok(resp) => {
                    let reason = format!("hub responded HTTP {}", resp.status);
                    return Ok(self.schedule_retry(now_mono, rng, reason));
                }
                Err(err) => return Ok(self.schedule_retry(now_mono, rng, err.to_string())),
            }
        }

        if batches_sent == 0 {
            Ok(SyncOutcome::Idle)
        } else {
            Ok(SyncOutcome::Synced {
                batches_sent,
                events_synced,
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
    let unified: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_table_info('usage_events') WHERE name = 'machine_id'",
        [],
        |r| r.get(0),
    )?;
    let sql = if unified {
        "SELECT COUNT(*), COUNT(synced_at), MAX(synced_at) FROM usage_events
         WHERE machine_id = (SELECT machine_id FROM machines WHERE is_local = 1)"
    } else {
        "SELECT COUNT(*), COUNT(synced_at), MAX(synced_at) FROM usage_events"
    };
    let (total, synced, last_synced): (i64, i64, Option<i64>) =
        conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let total_u64 = u64::try_from(total).unwrap_or(0);
    let synced_u64 = u64::try_from(synced).unwrap_or(0);
    Ok(LocalQueueStats {
        total_events: total_u64,
        synced_events: synced_u64,
        unsynced_events: total_u64.saturating_sub(synced_u64),
        last_synced_at_secs: last_synced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Credentials, HubResponse, HubTransport};
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;
    use tokonomi_core::model::{TokenCounts, Tool};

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

    type Script = Arc<Mutex<Vec<(String, u16, String)>>>;
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    struct ScriptedTransport {
        replies: Script,
        seen: Seen,
    }

    impl HubTransport for ScriptedTransport {
        fn post(
            &self,
            url: &str,
            _bearer: Option<&str>,
            json_body: &str,
        ) -> Result<HubResponse, String> {
            if let Ok(mut seen) = self.seen.lock() {
                seen.push((url.to_owned(), json_body.to_owned()));
            }
            let mut replies = self.replies.lock().map_err(|e| e.to_string())?;
            if replies.is_empty() {
                return Err("offline".to_owned());
            }
            let (_, status, body) = replies.remove(0);
            Ok(HubResponse { status, body })
        }
    }

    const POLICY: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#;

    fn client(replies: &[(u16, &str)]) -> Result<(HubClient, Seen), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = ScriptedTransport {
            replies: Arc::new(Mutex::new(
                replies
                    .iter()
                    .map(|(s, b)| (String::new(), *s, (*b).to_owned()))
                    .collect(),
            )),
            seen: Arc::clone(&seen),
        };
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_1".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        Ok((HubClient::new(creds, Box::new(transport), false)?, seen))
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
            tokens: TokenCounts::default(),
            project: Some("/work/repo".to_owned()),
            parent_session_id: None,
        }
    }

    #[test]
    fn heartbeat_precedes_ingest_and_projects_are_attributed()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = LocalStore::open_in_memory()?;
        store.upsert_event(&event("e1"))?;
        let (mut hub, seen) = client(&[(200, POLICY), (200, POLICY)])?;
        let mut syncer = EventSyncer::new();
        let outcome = syncer.drain_once(
            &mut store,
            &mut hub,
            |_| Some("github.com/o/r".to_owned()),
            Instant::now(),
            Timestamp::from_second(42)?,
            &mut ZeroRng,
        )?;
        assert_eq!(
            outcome,
            SyncOutcome::Synced {
                batches_sent: 1,
                events_synced: 1
            }
        );
        let seen = seen.lock().map_err(|e| e.to_string())?.clone();
        assert!(seen[0].0.ends_with("/api/v1/agent/heartbeat"));
        assert!(seen[1].0.ends_with("/api/v1/agent/ingest"));
        assert!(seen[1].1.contains("\"project\":\"github.com/o/r\""));
        assert!(store.fetch_unsent_batch(10)?.is_empty());
        Ok(())
    }

    #[test]
    fn missing_policy_server_errors_and_revocation() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = LocalStore::open_in_memory()?;
        store.upsert_event(&event("e1"))?;
        let now = Instant::now();
        let wall = Timestamp::UNIX_EPOCH;

        let (mut hub, _) = client(&[(200, "{}")])?;
        let mut syncer = EventSyncer::new();
        let first = syncer.drain_once(&mut store, &mut hub, |_| None, now, wall, &mut ZeroRng)?;
        assert!(matches!(first, SyncOutcome::RetryScheduled { .. }));

        let (mut hub, _) = client(&[(200, POLICY), (503, "")])?;
        let mut syncer = EventSyncer::new();
        let first = syncer.drain_once(&mut store, &mut hub, |_| None, now, wall, &mut ZeroRng)?;
        assert_eq!(
            first,
            SyncOutcome::RetryScheduled {
                delay: Duration::from_millis(1_000),
                reason: "hub responded HTTP 503".to_owned()
            }
        );
        assert_eq!(syncer.backoff_failures(), 1);
        let gated = syncer.drain_once(&mut store, &mut hub, |_| None, now, wall, &mut ZeroRng)?;
        assert_eq!(
            gated,
            SyncOutcome::BackedOff {
                retry_after: Duration::from_millis(1_000)
            }
        );

        let (mut hub, _) = client(&[(200, POLICY), (401, "")])?;
        let mut syncer = EventSyncer::new();
        let revoked = syncer.drain_once(&mut store, &mut hub, |_| None, now, wall, &mut ZeroRng)?;
        assert_eq!(revoked, SyncOutcome::Revoked);
        let again = syncer.drain_once(&mut store, &mut hub, |_| None, now, wall, &mut ZeroRng)?;
        assert_eq!(again, SyncOutcome::Revoked);
        assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn queue_stats_reflect_synced_rows_on_disk() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("t.sqlite");
        assert_eq!(query_local_queue_stats(&db)?, LocalQueueStats::default());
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
        Ok(())
    }
}
