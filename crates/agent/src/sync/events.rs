use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::Serialize;
use thiserror::Error;
use tokonomi_core::config::{CapturePolicy, SyncPolicy};
use tokonomi_core::inventory::InventoryItem;
use tokonomi_core::model::UsageEvent;
use tokonomi_core::progress::{CollectionProgress, StageStatus};

use tokonomi_store::StoreError;
use tokonomi_store::TokonomiStore;

use crate::auth::{AgentAuthError, AgentEndpoint, HubClient, heartbeat_payload};
use crate::sync::backoff::{BackoffState, JitterRng};

pub const MAX_INGEST_BATCH: usize = 500;
const PROGRESS_INTERVAL: Duration = Duration::from_secs(5);
// Leave a minute of margin before the next five-minute rescan.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(240);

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
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Default)]
pub struct EventSyncer {
    backoff: BackoffState,
    next_retry_at: Option<Instant>,
    last_contact: Option<Instant>,
    last_heartbeat: Option<Instant>,
    advertised: Vec<InventoryItem>,
    progress: Option<Arc<Mutex<CollectionProgress>>>,
    last_report: Option<CollectionProgress>,
    progress_only: bool,
}

fn portable_project(project: &str) -> bool {
    let Some((host, repo)) = project.split_once('/') else {
        return false;
    };
    !host.starts_with('.')
        && host.contains('.')
        && !repo.is_empty()
        && !repo.contains("..")
        && !tokonomi_core::redact::contains_secret(project)
        && project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}

impl EventSyncer {
    pub fn track_progress(&mut self, report: Arc<Mutex<CollectionProgress>>, only: bool) {
        self.progress_only = only;
        self.progress = Some(report);
    }

    fn snapshot(&self, client: &HubClient) -> Option<CollectionProgress> {
        let mut snapshot = self.progress.as_ref()?.lock().ok()?.clone();
        if snapshot.tools.is_empty() {
            return None;
        }
        if let Some(remote) = client.policy() {
            for (&tool, stage) in &mut snapshot.tools {
                if !remote.allows_tool(tool) {
                    stage.usage_sync = Some(StageStatus::Disabled);
                }
                if !remote.traces || !remote.allows_tool(tool) {
                    stage.trace_sync = Some(StageStatus::Disabled);
                }
            }
        }
        Some(snapshot)
    }

    fn progress_due(&self, snapshot: &CollectionProgress, now: Instant) -> bool {
        let Some(last) = self.last_heartbeat else {
            return true;
        };
        let elapsed = now.saturating_duration_since(last);
        self.last_report.as_ref() != Some(snapshot)
            // A Hub restart can discard the report between successful heartbeats.
            || elapsed >= HEARTBEAT_INTERVAL
            || (elapsed >= PROGRESS_INTERVAL && snapshot.tools.values().any(|stage| {
                [stage.usage_sync, stage.trace_sync].contains(&Some(StageStatus::Running))
            }))
    }

    fn uploading(&self, batch: &[UsageEvent]) {
        if let Some(report) = &self.progress
            && let Ok(mut report) = report.lock()
        {
            for stage in report.tools.values_mut() {
                if stage.usage_sync == Some(StageStatus::Running) {
                    stage.usage_sync = Some(StageStatus::Idle);
                }
            }
            for event in batch {
                if let Some(stage) = report.tools.get_mut(&event.tool)
                    && stage.usage_sync != Some(StageStatus::Disabled)
                {
                    stage.usage_sync = Some(StageStatus::Running);
                }
            }
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    fn inventory_changed(&self, current: &[InventoryItem]) -> bool {
        // Include status and display changes immediately. A new scan time alone
        // can wait for the next periodic heartbeat, even during continuous uploads.
        self.advertised.len() != current.len()
            || self.advertised.iter().zip(current).any(|(prev, next)| {
                prev.id != next.id
                    || prev.status != next.status
                    || prev.error != next.error
                    || prev.name != next.name
                    || prev.color != next.color
                    || prev.icon != next.icon
                    || prev.capabilities != next.capabilities
            })
    }

    pub fn retry_at(&self) -> Option<Instant> {
        self.next_retry_at
    }

    pub fn backoff_failures(&self) -> u32 {
        self.backoff.failures()
    }

    pub fn record_contact(&mut self, now: Instant) {
        self.last_contact = Some(now);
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

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit store, client, policies, clocks, and rng keep sync deterministic in tests"
    )]
    pub fn drain_once(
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
        if let Some(retry_at) = self.next_retry_at
            && now_mono < retry_at
        {
            return Ok(SyncOutcome::BackedOff {
                retry_after: retry_at.saturating_duration_since(now_mono),
            });
        }

        let only = std::mem::take(&mut self.progress_only);
        if !only && self.next_retry_at.is_none() && self.progress.is_some() {
            self.uploading(&store.list_local_unsynced_events(MAX_INGEST_BATCH)?);
        }
        let mut progress = self.snapshot(client);
        if only
            && progress
                .as_ref()
                .is_none_or(|report| !self.progress_due(report, now_mono))
        {
            return Ok(SyncOutcome::Idle);
        }
        let inventory = store.local_inventory()?;
        let due = |last| now_mono.saturating_duration_since(last) >= HEARTBEAT_INTERVAL;
        let mut heartbeat = progress.is_some() || self.last_contact.is_some_and(due)
            || (!inventory.is_empty() && self.last_heartbeat.is_some_and(due))
            || self.inventory_changed(&inventory)
            // A trace-only pass gets no ingest response. Refresh before sending any
            // queued content so stricter project rules take effect.
            || (sync.traces && client.policy().is_some() && !store.list_local_unsynced_chunks(1)?.is_empty());
        let pending = store.pending_corrections()?;
        let reserved: std::collections::HashSet<_> = pending
            .iter()
            .flat_map(|c| &c.replacement_event_ids)
            .collect();
        let mut replacements = pending.iter().peekable();
        let mut batches_sent = 0u64;
        let mut events_synced = 0u64;
        let mut cursor: Option<(Timestamp, String)> = None;
        loop {
            let mut plans = Vec::new();
            let policy = client.policy().filter(|_| !heartbeat);
            let (endpoint, body, mut batch) = if let Some(remote) = &policy {
                let filter = client.filter(capture, sync, remote);
                if !filter.sync_usage {
                    break;
                }
                let mut batch = Vec::new();
                let mut corrections = Vec::new();
                // Keep a correction and its complete replacement set in the same request.
                while let Some(change) = replacements.peek().copied() {
                    if !batch.is_empty()
                        && batch.len() + change.replacement_event_ids.len() > MAX_INGEST_BATCH
                    {
                        break;
                    }
                    replacements.next();
                    let rows = store.replacement_events(&change.replacement_event_ids)?;
                    if rows.len() == change.replacement_event_ids.len()
                        && rows.len() <= MAX_INGEST_BATCH
                        && rows
                            .iter()
                            .all(|e| filter.allows_usage(e.tool, e.project.as_deref()))
                    {
                        for row in rows {
                            if !batch
                                .iter()
                                .any(|e: &UsageEvent| e.event_id == row.event_id)
                            {
                                batch.push(row);
                            }
                        }
                        corrections.push(change);
                    }
                }
                'pages: while corrections.is_empty() {
                    let page = store.list_local_unsynced_events_after(
                        cursor.as_ref().map(|(ts, id)| (*ts, id.as_str())),
                        MAX_INGEST_BATCH,
                    )?;
                    if page.is_empty() {
                        break;
                    }
                    for e in page {
                        cursor = Some((e.timestamp, e.event_id.clone()));
                        if !reserved.contains(&e.event_id)
                            && filter.allows_usage(e.tool, e.project.as_deref())
                        {
                            batch.push(e);
                            if batch.len() == MAX_INGEST_BATCH {
                                break 'pages;
                            }
                        }
                    }
                }
                if batch.is_empty() && client.supports_plans() && filter.exclude_projects.is_empty()
                {
                    plans = store.pending_plans(&filter.tools)?;
                }
                if batch.is_empty() && plans.is_empty() {
                    break;
                }
                #[derive(Serialize)]
                struct Ingest<'a> {
                    events: &'a [UsageEvent],
                    #[serde(skip_serializing_if = "Vec::is_empty")]
                    plans: &'a Vec<tokonomi_store::PlanUsage>,
                    #[serde(skip_serializing_if = "Vec::is_empty")]
                    corrections: Vec<&'a tokonomi_store::Correction>,
                }
                // Keep original projects for policy rechecks after the reply. A local path is
                // never portable metadata for a custom reader.
                let mut wire = batch.clone();
                for event in &mut wire {
                    if tokonomi_integrations::registry::builtin(event.tool).is_none()
                        && event
                            .project
                            .as_deref()
                            .is_some_and(|p| !portable_project(p))
                    {
                        event.project = None;
                    }
                }
                let body = serde_json::to_string(&Ingest {
                    events: &wire,
                    plans: &plans,
                    corrections,
                })?;
                // The live settings or the other transport's policy may have changed
                // while this page was being assembled. Rebuild from unsynced rows.
                if client
                    .policy()
                    .is_none_or(|p| client.filter(capture, sync, &p) != filter)
                {
                    cursor = None;
                    replacements = pending.iter().peekable();
                    continue;
                }
                self.uploading(&batch);
                (AgentEndpoint::Ingest, body, batch)
            } else {
                let mut payload: serde_json::Value = serde_json::from_str(&heartbeat_payload())?;
                if let Some(report) = &progress {
                    payload["progress"] = serde_json::to_value(report)?;
                }
                if !inventory.is_empty() || !self.advertised.is_empty() {
                    payload["integrations"] = serde_json::to_value(&inventory)?;
                }
                (AgentEndpoint::Heartbeat, payload.to_string(), Vec::new())
            };
            let response = client.post(endpoint, &body);
            if endpoint == AgentEndpoint::Heartbeat
                && !matches!(&response, Ok(resp) if resp.status == 200)
            {
                client.expire_policy();
            }
            let now = if self.progress.is_some() {
                Instant::now().max(now_mono)
            } else {
                now_mono
            };
            match response {
                Ok(resp) if resp.status == 200 => {
                    let Some(remote) = client.policy() else {
                        let reason = "hub response carried no collection policy".to_owned();
                        return Ok(self.schedule_retry(now, rng, reason));
                    };
                    if endpoint == AgentEndpoint::Heartbeat {
                        heartbeat = false;
                        self.last_report = progress.take();
                        self.last_heartbeat = Some(now);
                        self.advertised.clone_from(&inventory);
                    }
                    self.backoff.reset();
                    self.next_retry_at = None;
                    if !plans.is_empty() {
                        let ack: serde_json::Value = serde_json::from_str(&resp.body)?;
                        if ack["plans_saved"].as_u64() != u64::try_from(plans.len()).ok() {
                            break;
                        }
                        store.acknowledge_plans(&plans)?;
                        batches_sent += 1;
                    }
                    if !batch.is_empty() {
                        batches_sent += 1;
                        batch.retain(|e| {
                            remote.allows_tool(e.tool)
                                && remote.allows_project(e.project.as_deref())
                        });
                        let acknowledged = store.acknowledge_local_events(&batch, now_wall)?;
                        events_synced += acknowledged;
                        // Restart only on progress so alternating policies cannot loop forever.
                        if acknowledged > 0 && Some(remote) != policy {
                            cursor = None;
                        }
                    }
                }
                Err(AgentAuthError::ReEnrollRequired) => return Ok(SyncOutcome::Revoked),
                Ok(resp) => {
                    let reason = format!("hub responded HTTP {}", resp.status);
                    return Ok(self.schedule_retry(now, rng, reason));
                }
                Err(_) => {
                    return Ok(self.schedule_retry(
                        now,
                        rng,
                        "hub transport failed, check connectivity".to_owned(),
                    ));
                }
            }
            self.record_contact(now);
            if only {
                break;
            }
            if endpoint == AgentEndpoint::Ingest
                && self
                    .last_heartbeat
                    .is_some_and(|last| now.saturating_duration_since(last) >= PROGRESS_INTERVAL)
            {
                progress = self.snapshot(client);
                heartbeat = progress.is_some();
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

pub use tokonomi_store::LocalQueueStats;

pub fn query_local_queue_stats(db_path: &Path) -> Result<LocalQueueStats, SyncError> {
    Ok(tokonomi_store::query_local_queue_stats(db_path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Credentials, HubResponse, HubTransport};
    use crate::sync::backoff::SystemJitterRng;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;
    use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
    use tokonomi_store::SourceCursor;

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
        rescan: Option<std::path::PathBuf>,
    }

    impl HubTransport for ScriptedTransport {
        fn post(
            &self,
            url: &str,
            _bearer: Option<&str>,
            json_body: &str,
        ) -> Result<HubResponse, String> {
            if let Some(db) = &self.rescan
                && url.ends_with("/ingest")
            {
                let mut updated = event("a");
                updated.tokens.cache_write_1h_tokens = 7;
                TokonomiStore::open(db)
                    .and_then(|mut store| {
                        store.commit_local_scan_batch(&SourceCursor::default(), &[updated])
                    })
                    .map_err(|e| e.to_string())?;
            }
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

    const POLICY: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[]}}"#;

    fn client(replies: &[(u16, &str)]) -> Result<(HubClient, Seen), Box<dyn std::error::Error>> {
        scripted_client(replies, None)
    }

    fn scripted_client(
        replies: &[(u16, &str)],
        rescan: Option<std::path::PathBuf>,
    ) -> Result<(HubClient, Seen), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = ScriptedTransport {
            replies: Arc::new(Mutex::new(
                replies
                    .iter()
                    .map(|(s, b)| (String::new(), *s, (*b).to_owned()))
                    .collect(),
            )),
            rescan,
            seen: Arc::clone(&seen),
        };
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_1".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        Ok((HubClient::new(creds, Box::new(transport), false)?, seen))
    }

    #[test]
    fn profile_upload_requires_capability_and_acknowledgement()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let tool = Tool::ClaudeCode;
        store.select_profile(tool, 2, 1, true)?;
        let row = tokonomi_store::PlanUsage::new(tool, 300, 20, 30, 4000).ok_or("missing")?;
        store.record_plan_usage(&[row])?;
        let advertised =
            r#"{"collection_policy":{"tools":["claude_code"]},"capabilities":{"plan_usage":true}}"#;
        let ack = r#"{"collection_policy":{"tools":["claude_code"]},"plans_saved":1}"#;
        for (capability, reply, count) in [
            (POLICY, POLICY, 1),
            (advertised, POLICY, 1),
            (advertised, ack, 0),
        ] {
            let (mut hub, seen) = client(&[(200, capability), (200, reply)])?;
            let outcome = EventSyncer::new().drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                Instant::now(),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            if count == 0 {
                assert_eq!(
                    outcome,
                    SyncOutcome::Synced {
                        batches_sent: 1,
                        events_synced: 0
                    }
                );
            }
            assert_eq!(store.pending_plans(&[tool])?.len(), count);
            let calls = seen.lock().map_err(|e| e.to_string())?;
            if capability == POLICY {
                assert_eq!(calls.len(), 1);
            } else {
                let body: serde_json::Value = serde_json::from_str(&calls[1].1)?;
                assert_eq!(body["plans"][0]["profile"], 2);
                assert_eq!(body["plans"][0]["used_bps"], 4000);
                assert_eq!(body["events"], serde_json::json!([]));
            }
        }
        Ok(())
    }

    fn event(key: &str) -> UsageEvent {
        UsageEvent {
            provider: None,
            billing_observed_us: None,
            actual_spend_nanodollars: None,
            response_hash: None,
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

    // Covers: R-DISC-3 R-DISC-4
    #[test]
    fn empty_roots_record_success_locally_and_in_heartbeat()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::config::SourcesConfig;
        use crate::scanner::{scan_paths_with, scan_sources};
        use tokonomi_core::inventory::IntegrationStatus;

        let dir = TempDir::new()?;
        let root = dir.path();
        let warp = Tool::literal("warp");
        let sources = SourcesConfig::from([
            (warp, vec![root.to_owned()]),
            (Tool::Antigravity, vec![root.to_owned()]),
            (Tool::Codex, vec![root.join("missing")]),
        ]);
        let mut store = TokonomiStore::open_in_memory()?;
        scan_paths_with(&mut store, &sources, &[root.to_owned()], &mut |_| {})?;
        let partial = store.local_inventory()?;
        assert!(partial.iter().all(|i| i.last_success_us.is_none()));

        assert_eq!(scan_sources(&mut store, &sources)?.files_scanned, 0);
        let inventory = store.local_inventory()?;
        let lookup = |tool| {
            inventory
                .iter()
                .find(|i| i.id == tool)
                .ok_or("missing integration")
        };
        for tool in [warp, Tool::Antigravity] {
            let item = lookup(tool)?;
            assert_eq!(item.status, IntegrationStatus::Detected);
            assert!(item.last_success_us.is_some());
            assert_eq!(item.error, None);
        }
        assert_eq!(lookup(Tool::Codex)?.last_success_us, None);

        let (mut hub, seen) = client(&[(200, POLICY)])?;
        EventSyncer::new().drain_once(
            &mut store,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        let calls = seen.lock().map_err(|e| e.to_string())?;
        let heartbeat: serde_json::Value = serde_json::from_str(&calls[0].1)?;
        assert_eq!(heartbeat["integrations"], serde_json::to_value(inventory)?);
        Ok(())
    }

    // Covers: R-AGNT-15, R-ST-1, R-ST-5
    #[test]
    fn rescan_during_ingest_leaves_only_increased_event_for_next_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("store.sqlite");
        let mut store = TokonomiStore::open(&db)?;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("a"), event("b")])?;
        let (mut hub, seen) = scripted_client(&[(200, POLICY); 3], Some(db))?;
        let mut syncer = EventSyncer::new();
        for remaining in [1, 0] {
            let outcome = syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                Instant::now(),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            assert_eq!(
                outcome,
                SyncOutcome::Synced {
                    batches_sent: 1,
                    events_synced: 1
                }
            );
            let pending = store.list_local_unsynced_events(2)?;
            assert_eq!(pending.len(), remaining);
            if let Some(row) = pending.first() {
                assert_eq!(row.event_id, "a");
                assert_eq!(row.tokens.cache_write_1h_tokens, 7);
            }
        }
        let seen = seen.lock().map_err(|e| e.to_string())?;
        for (index, expected) in [(1, 0), (2, 7)] {
            let body: serde_json::Value = serde_json::from_str(&seen[index].1)?;
            assert_eq!(
                body["events"][0]["tokens"]["cache_write_1h_tokens"],
                expected
            );
        }
        Ok(())
    }

    // Covers: R-PROG-1, R-PROG-6, R-PROG-7
    #[test]
    fn idle_agent_restores_progress_after_hub_restart() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let (mut hub, seen) = client(&[(200, POLICY); 2])?;
        let mut report = CollectionProgress::default();
        let tool = report.tools.entry(Tool::ClaudeCode).or_default();
        tool.usage.total = 3;
        tool.usage.processed = 3;
        tool.capture.total = 2;
        tool.capture.processed = 2;
        tool.usage_sync = Some(StageStatus::Idle);
        tool.trace_sync = Some(StageStatus::Idle);
        let expected = serde_json::to_value(&report)?;
        let report = Arc::new(Mutex::new(report));
        let mut syncer = EventSyncer::new();
        let start = Instant::now() + Duration::from_secs(60);
        for millis in [0, 500, 5_000, 239_500, 240_000, 240_500] {
            syncer.track_progress(report.clone(), true);
            syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                start + Duration::from_millis(millis),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            let mut requests = seen.lock().unwrap();
            if matches!(millis, 0 | 240_000) {
                // Discard the Hub's copy without resetting the Agent or failing a request.
                let (url, body) = requests.pop().ok_or("missing progress heartbeat")?;
                assert!(url.ends_with("/heartbeat"));
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&body)?["progress"],
                    expected
                );
            }
            assert!(requests.is_empty());
        }
        Ok(())
    }

    // Covers: R-PROG-1, R-PROG-4, R-AGNT-16, R-SYNC-1
    #[test]
    fn unchanged_progress_refreshes_during_upload_and_retry_drains_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("queued")])?;
        let (mut hub, seen) = client(&[(200, POLICY), (503, ""), (200, POLICY), (200, POLICY)])?;
        let mut report = CollectionProgress::default();
        report.tools.entry(Tool::ClaudeCode).or_default().trace_sync = Some(StageStatus::Running);
        let report = Arc::new(Mutex::new(report));
        let mut syncer = EventSyncer::new();
        let start = Instant::now() + Duration::from_secs(60);
        let mut tick = |now| {
            syncer.track_progress(report.clone(), syncer.retry_at().is_none_or(|at| now < at));
            let result = syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                now,
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            Ok::<_, SyncError>((result, syncer.retry_at()))
        };
        tick(start)?;
        tick(start + Duration::from_secs(1))?;
        assert_eq!(seen.lock().unwrap().len(), 1);
        let due = start + PROGRESS_INTERVAL;
        let (outcome, retry) = tick(due)?;
        assert!(matches!(outcome, SyncOutcome::RetryScheduled { .. }));
        assert_eq!(retry, Some(due + Duration::from_secs(1)));
        assert!(matches!(tick(due)?.0, SyncOutcome::BackedOff { .. }));
        assert_eq!(seen.lock().unwrap().len(), 2);
        let (outcome, retry) = tick(retry.unwrap())?;
        assert!(matches!(
            outcome,
            SyncOutcome::Synced {
                events_synced: 1,
                ..
            }
        ));
        assert_eq!(retry, None);
        assert!(store.list_local_unsynced_events(1)?.is_empty());
        Ok(())
    }

    // Covers: R-AGNT-14, R-AGNT-15
    #[test]
    fn idle_heartbeat_widens_policy_before_draining() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("pending")])?;
        let (mut hub, seen) = client(&[
            (200, r#"{"collection_policy":{"tools":["codex"]}}"#),
            (200, POLICY),
            (200, POLICY),
        ])?;
        let mut syncer = EventSyncer::new();
        let start = Instant::now();
        for seconds in [0, 1, 239, 300, 301] {
            syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                start + Duration::from_secs(seconds),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            assert_eq!(
                store.list_local_unsynced_events(1)?.is_empty(),
                seconds >= 300
            );
        }
        let requests = seen.lock().map_err(|e| e.to_string())?;
        assert_eq!(requests.len(), 3);
        assert!(requests[0].0.ends_with("/heartbeat"));
        assert!(requests[1].0.ends_with("/heartbeat"));
        assert_eq!(requests[1].1, heartbeat_payload());
        assert!(requests[2].0.ends_with("/ingest"));
        Ok(())
    }

    // Covers: R-AGNT-16, R-AUTH-10
    #[test]
    fn idle_refresh_obeys_backoff_and_revocation_with_uploads_disabled()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let (mut hub, seen) = client(&[(200, POLICY), (503, ""), (401, "")])?;
        let mut syncer = EventSyncer::new();
        let start = Instant::now();
        let mut drain = |seconds| {
            syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy {
                    usage: false,
                    traces: false,
                },
                start + Duration::from_secs(seconds),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )
        };
        assert_eq!(drain(0)?, SyncOutcome::Idle);
        assert!(matches!(drain(300)?, SyncOutcome::RetryScheduled { .. }));
        assert!(matches!(drain(300)?, SyncOutcome::BackedOff { .. }));
        assert_eq!(drain(301)?, SyncOutcome::Revoked);
        assert_eq!(drain(900)?, SyncOutcome::Revoked);
        assert_eq!(seen.lock().map_err(|e| e.to_string())?.len(), 3);
        Ok(())
    }

    #[test]
    fn heartbeat_precedes_ingest_and_stored_projects_are_sent()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("e1")])?;
        let (mut hub, seen) = client(&[(200, POLICY), (200, POLICY)])?;
        let mut syncer = EventSyncer::new();
        let outcome = syncer.drain_once(
            &mut store,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy::default(),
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
        assert!(seen[1].1.contains("\"project\":\"/work/repo\""));
        assert!(store.list_local_unsynced_events(10)?.is_empty());
        Ok(())
    }

    // Covers: R-AGNT-15 R-DRILL-1 R-DISC-4
    #[test]
    fn builtins_keep_project_paths_while_custom_tools_only_sync_portable_projects()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let mut opencode = event("a");
        opencode.tool = Tool::literal("opencode");
        let mut custom = event("b");
        custom.tool = Tool::literal("portable_tool");
        custom.project = Some("~/private/workspace".to_owned());
        let mut git = event("c");
        git.tool = custom.tool;
        git.project = Some("example.org/owner/project".to_owned());
        let mut capture = tokonomi_integrations::config::default_capture();
        capture.tools.push(custom.tool);
        store.commit_local_scan_batch(&SourceCursor::default(), &[opencode, custom, git])?;
        let policy = POLICY
            .replace("claude_code", "opencode")
            .replace("codex", "portable_tool");
        let (mut hub, seen) = client(&[(200, &policy), (200, &policy)])?;
        EventSyncer::new().drain_once(
            &mut store,
            &mut hub,
            &capture,
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::from_second(42)?,
            &mut ZeroRng,
        )?;
        let calls = seen.lock().map_err(|e| e.to_string())?;
        assert_eq!(calls.len(), 2);
        assert!(calls[0].0.ends_with("/heartbeat"));
        assert!(!calls[0].1.contains("/work/repo"));
        assert!(
            !calls
                .iter()
                .any(|(_, body)| body.contains("~/private/workspace"))
        );
        let payload: serde_json::Value = serde_json::from_str(&calls[1].1)?;
        let events = payload["events"].as_array().ok_or("missing events")?;
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["project"], "/work/repo");
        assert!(events[1]["project"].is_null());
        assert_eq!(events[2]["project"], "example.org/owner/project");
        assert!(store.list_local_unsynced_events(10)?.is_empty());
        Ok(())
    }

    // Covers: R-AGNT-15
    #[test]
    fn alternating_tools_without_progress_do_not_restart_the_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let mut codex = event("b");
        codex.tool = Tool::Codex;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("a"), codex])?;
        let claude_only = r#"{"collection_policy":{"tools":["claude_code"]}}"#;
        let codex_only = r#"{"collection_policy":{"tools":["codex"]}}"#;
        let (mut hub, seen) = client(&[(200, claude_only), (200, codex_only), (200, claude_only)])?;
        let mut syncer = EventSyncer::new();
        for _ in 0..2 {
            let outcome = syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                Instant::now(),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            assert_eq!(
                outcome,
                SyncOutcome::Synced {
                    batches_sent: 1,
                    events_synced: 0
                }
            );
            assert_eq!(store.list_local_unsynced_events(2)?.len(), 2);
        }
        let seen = seen.lock().map_err(|e| e.to_string())?;
        assert_eq!(seen.len(), 3);
        for (request, id) in seen[1..].iter().zip(["a", "b"]) {
            let body: serde_json::Value = serde_json::from_str(&request.1)?;
            assert_eq!(body["events"][0]["event_id"], id);
        }
        Ok(())
    }

    // Covers: R-AGNT-15, R-API-10
    #[test]
    fn mixed_ingest_retries_only_policy_rejections_after_widening()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        store.commit_local_scan_batch(
            &SourceCursor::default(),
            &[
                event("a"),
                UsageEvent {
                    provider: None,
                    actual_spend_nanodollars: None,
                    response_hash: None,
                    tool: Tool::Codex,
                    ..event("b")
                },
                UsageEvent {
                    project: Some("private".into()),
                    ..event("c")
                },
            ],
        )?;
        let restricted =
            r#"{"collection_policy":{"tools":["claude_code"],"exclude_projects":["private"]}}"#;
        let (mut hub, seen) = client(&[
            (200, POLICY),
            (200, restricted),
            (200, POLICY),
            (200, POLICY),
        ])?;
        let mut syncer = EventSyncer::new();
        for expected in [1, 2] {
            hub.post(AgentEndpoint::Heartbeat, "{}")?;
            let outcome = syncer.drain_once(
                &mut store,
                &mut hub,
                &tokonomi_integrations::config::default_capture(),
                &SyncPolicy::default(),
                Instant::now(),
                Timestamp::UNIX_EPOCH,
                &mut ZeroRng,
            )?;
            assert_eq!(
                outcome,
                SyncOutcome::Synced {
                    batches_sent: 1,
                    events_synced: expected
                }
            );
        }
        let seen = seen.lock().map_err(|e| e.to_string())?;
        let retry: serde_json::Value = serde_json::from_str(&seen[3].1)?;
        assert_eq!(retry["events"][0]["event_id"], "b");
        assert_eq!(retry["events"][1]["event_id"], "c");
        assert!(store.list_local_unsynced_events(3)?.is_empty());
        Ok(())
    }

    #[test]
    fn widened_policy_revisits_excluded_rows_with_equal_timestamps()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let mut events: Vec<_> = (0..=MAX_INGEST_BATCH)
            .map(|i| event(&format!("a{i:04}")))
            .collect();
        events.push(UsageEvent {
            provider: None,
            actual_spend_nanodollars: None,
            response_hash: None,
            tool: Tool::Codex,
            ..event("z")
        });
        store.commit_local_scan_batch(&SourceCursor::default(), &events)?;
        let (mut hub, seen) = client(&[
            (200, r#"{"collection_policy":{"tools":["codex"]}}"#),
            (200, POLICY),
            (200, "{}"),
            (200, "{}"),
        ])?;
        let outcome = EventSyncer::new().drain_once(
            &mut store,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        assert_eq!(
            outcome,
            SyncOutcome::Synced {
                batches_sent: 3,
                events_synced: 502
            }
        );
        let seen = seen.lock().map_err(|e| e.to_string())?;
        for (request, expected) in seen.iter().skip(1).zip(["z", "a0000", "a0500"]) {
            let body: serde_json::Value = serde_json::from_str(&request.1)?;
            assert_eq!(body["events"][0]["event_id"], expected);
        }
        Ok(())
    }

    #[test]
    fn mixed_exclusions_cap_batches_at_limit_in_order() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let events: Vec<_> = (0..2 * MAX_INGEST_BATCH + 2)
            .map(|i| UsageEvent {
                provider: None,
                actual_spend_nanodollars: None,
                response_hash: None,
                tool: if i % 2 == 0 {
                    Tool::ClaudeCode
                } else {
                    Tool::Codex
                },
                ..event(&format!("{i:05}"))
            })
            .collect();
        store.commit_local_scan_batch(&SourceCursor::default(), &events)?;
        let claude_only = r#"{"collection_policy":{"tools":["claude_code"]}}"#;
        let (mut hub, seen) = client(&[(200, claude_only); 3])?;
        let outcome = EventSyncer::new().drain_once(
            &mut store,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        assert_eq!(
            outcome,
            SyncOutcome::Synced {
                batches_sent: 2,
                events_synced: 501
            }
        );
        let seen = seen.lock().map_err(|e| e.to_string())?;
        let ids: Vec<Vec<String>> = seen
            .iter()
            .skip(1)
            .map(|(_, body)| {
                let v: serde_json::Value = serde_json::from_str(body)?;
                Ok(v["events"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|e| e["event_id"].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default())
            })
            .collect::<Result<_, serde_json::Error>>()?;
        assert_eq!(ids[0].len(), MAX_INGEST_BATCH);
        assert_eq!(ids[0][0], "00000");
        assert_eq!(ids[0][MAX_INGEST_BATCH - 1], "00998");
        assert_eq!(ids[1], vec!["01000".to_owned()]);
        Ok(())
    }

    #[test]
    fn missing_policy_server_errors_and_revocation() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        store.commit_local_scan_batch(&SourceCursor::default(), &[event("e1")])?;
        let now = Instant::now();
        let wall = Timestamp::UNIX_EPOCH;
        let (cap, sync) = (
            tokonomi_integrations::config::default_capture(),
            SyncPolicy::default(),
        );

        let (mut hub, _) = client(&[(200, "{}")])?;
        let mut syncer = EventSyncer::new();
        let first =
            syncer.drain_once(&mut store, &mut hub, &cap, &sync, now, wall, &mut ZeroRng)?;
        assert!(matches!(first, SyncOutcome::RetryScheduled { .. }));

        let (mut hub, _) = client(&[(200, POLICY), (503, "")])?;
        let mut syncer = EventSyncer::new();
        let first =
            syncer.drain_once(&mut store, &mut hub, &cap, &sync, now, wall, &mut ZeroRng)?;
        assert_eq!(
            first,
            SyncOutcome::RetryScheduled {
                delay: Duration::from_millis(1_000),
                reason: "hub responded HTTP 503".to_owned()
            }
        );
        assert_eq!(syncer.backoff_failures(), 1);
        let gated =
            syncer.drain_once(&mut store, &mut hub, &cap, &sync, now, wall, &mut ZeroRng)?;
        assert_eq!(
            gated,
            SyncOutcome::BackedOff {
                retry_after: Duration::from_millis(1_000)
            }
        );

        let (mut hub, _) = client(&[(200, POLICY), (401, "")])?;
        let mut syncer = EventSyncer::new();
        let revoked =
            syncer.drain_once(&mut store, &mut hub, &cap, &sync, now, wall, &mut ZeroRng)?;
        assert_eq!(revoked, SyncOutcome::Revoked);
        let again =
            syncer.drain_once(&mut store, &mut hub, &cap, &sync, now, wall, &mut ZeroRng)?;
        assert_eq!(again, SyncOutcome::Revoked);
        assert_eq!(store.list_local_unsynced_events(10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn queue_stats_reflect_synced_rows_on_disk() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("t.sqlite");
        assert_eq!(query_local_queue_stats(&db)?, LocalQueueStats::default());
        {
            let mut store = TokonomiStore::open(&db)?;
            let events: Vec<UsageEvent> = ["a", "b", "c"].into_iter().map(event).collect();
            store.commit_local_scan_batch(&SourceCursor::default(), &events)?;
            store.mark_local_events_synced(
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

    #[test]
    fn retry_warning_omits_transport_details() -> Result<(), Box<dyn std::error::Error>> {
        let (mut hub, _) = client(&[])?;
        let outcome = EventSyncer::new().drain_once(
            &mut TokonomiStore::open_in_memory()?,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut ZeroRng,
        )?;
        assert!(matches!(outcome, SyncOutcome::RetryScheduled { reason, .. }
            if reason.contains("transport") && !reason.contains("offline")));
        Ok(())
    }
}
