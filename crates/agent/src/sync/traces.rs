use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokonomi_core::model::Tool;
use tokonomi_core::progress::{CollectionProgress, StageStatus};

use jiff::Timestamp;
use thiserror::Error;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::config::{CapturePolicy, SyncPolicy};
use tokonomi_core::model::sha256_hex;
use tokonomi_core::trace::throttle_delay_us;
use tokonomi_store::StoreError;
use tokonomi_store::{LocalTraceChunkRecord, TokonomiStore};

use super::backoff::{BackoffState, SystemJitterRng};
use crate::auth::{AgentAuthError, AgentEndpoint, HubClient};

const SYNC_BATCH: usize = 256;

#[derive(Debug, Error)]
pub enum TraceSyncError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Blob(#[from] BlobError),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TraceSyncOutcome {
    pub chunks_uploaded: u64,
    pub chunks_skipped: u64,
    pub stopped: bool,
    pub retry_after: Option<Duration>,
    pub title_retry_after: Option<Duration>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct TraceSyncer {
    started: Instant,
    backfill_bytes: u64,
    backoff: BackoffState,
    title_backoff: BackoffState,
    title_retry: Option<Instant>,
    progress: Option<Arc<Mutex<CollectionProgress>>>,
}

enum Upload {
    Bytes { body: Vec<u8>, sha256: String },
    Skip(String),
}

fn prepare_upload(
    blobs: &dyn ChunkBlobStore,
    chunk: &LocalTraceChunkRecord,
) -> Result<Upload, TraceSyncError> {
    let Some(stored) = blobs.get(&chunk.blob_key)? else {
        return Ok(Upload::Skip(format!(
            "skipping trace chunk {}: blob missing from trace archive",
            chunk.blob_key
        )));
    };
    if sha256_hex(&stored) != chunk.sha256 {
        return Ok(Upload::Skip(format!(
            "skipping trace chunk {}: blob fails its sha256 check",
            chunk.blob_key
        )));
    }
    Ok(Upload::Bytes {
        body: stored,
        sha256: chunk.sha256.clone(),
    })
}

impl TraceSyncer {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            backfill_bytes: 0,
            backoff: BackoffState::new(),
            title_backoff: BackoffState::new(),
            title_retry: None,
            progress: None,
        }
    }

    fn drain_titles(
        &mut self,
        store: &TokonomiStore,
        client: &mut HubClient,
        capture: &CapturePolicy,
        sync: &SyncPolicy,
        out: &mut TraceSyncOutcome,
    ) -> Result<(), StoreError> {
        if !client.supports_titles() {
            return Ok(());
        }
        if let Some(delay) = self
            .title_retry
            .and_then(|at| at.checked_duration_since(Instant::now()))
        {
            out.title_retry_after = Some(delay);
            return Ok(());
        }
        let mut failed = false;
        for pending in store.pending_titles()? {
            let c = &pending.chunk;
            let Some(policy) = client.policy() else { break };
            let filter = client.filter(capture, sync, &policy);
            if !filter.capture_traces
                || !filter.allows_trace(c.tool, c.project.as_deref())
                || tokonomi_integrations::registry::trace_format(c.tool).is_none()
            {
                continue;
            }
            let body = serde_json::json!({
                "tool": c.tool, "session_id": c.session_id, "source_hash": c.source_hash,
                "seq": c.seq, "sha256": c.sha256, "title": pending.title,
                "custom": pending.custom, "revision": pending.revision,
            });
            match client.post(AgentEndpoint::TraceTitles, &body.to_string()) {
                Ok(reply)
                    if reply.status == 200
                        && serde_json::from_str::<serde_json::Value>(&reply.body).is_ok_and(
                            |v| {
                                v["missing_chunk"] == true
                                    || v["acknowledged_revision"] == pending.revision
                            },
                        ) =>
                {
                    store.acknowledge_title(&pending)?;
                }
                Err(AgentAuthError::ReEnrollRequired) => {
                    out.stopped = true;
                    break;
                }
                Err(_) => {
                    failed = true;
                    break;
                }
                _ => failed = true,
            }
        }
        if failed {
            let delay = self.title_backoff.record_failure(&mut SystemJitterRng);
            self.title_retry = Some(Instant::now() + delay);
            out.title_retry_after = Some(delay);
            out.warnings
                .push("session title sync incomplete, retrying".into());
        } else {
            self.title_backoff.reset();
            self.title_retry = None;
        }
        Ok(())
    }

    pub fn track_progress(&mut self, progress: Arc<Mutex<CollectionProgress>>) {
        self.progress = Some(progress);
    }

    fn stage(&self, tool: Tool, status: StageStatus) {
        if let Some(report) = &self.progress
            && let Ok(mut report) = report.lock()
            && let Some(entry) = report.tools.get_mut(&tool)
            && entry.trace_sync != Some(StageStatus::Disabled)
        {
            entry.trace_sync = Some(status);
        }
    }

    fn throttle(&mut self, sent: usize, backfill: bool, sleep: &mut dyn FnMut(Duration)) {
        if !backfill {
            return;
        }
        self.backfill_bytes = self
            .backfill_bytes
            .saturating_add(u64::try_from(sent).unwrap_or(u64::MAX));
        let elapsed = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let wait = throttle_delay_us(self.backfill_bytes, elapsed, true);
        if wait > 0 {
            sleep(Duration::from_micros(wait));
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit store, blob store, client, policies, clock, and sleeper keep sync deterministic in tests"
    )]
    pub fn drain_once(
        &mut self,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        client: &mut HubClient,
        capture: &CapturePolicy,
        sync: &SyncPolicy,
        backfill: bool,
        now_wall: Timestamp,
        sleep: &mut dyn FnMut(Duration),
    ) -> Result<TraceSyncOutcome, TraceSyncError> {
        let mut outcome = TraceSyncOutcome::default();
        if client.is_stopped() {
            outcome.stopped = true;
            return Ok(outcome);
        }
        let Some(remote) = client.policy() else {
            return Ok(outcome);
        };
        if !client.filter(capture, sync, &remote).sync_traces {
            return Ok(outcome);
        }
        let mut after = None;
        loop {
            let mut batch = store.list_local_unsynced_chunks_after(after.as_ref(), SYNC_BATCH)?;
            if batch.is_empty() {
                self.drain_titles(store, client, capture, sync, &mut outcome)?;
                return Ok(outcome);
            }
            for chunk in &batch {
                let allowed = |client: &HubClient| {
                    client.policy().is_some_and(|p| {
                        client
                            .filter(capture, sync, &p)
                            .allows_trace(chunk.tool, chunk.project.as_deref())
                    })
                };
                if tokonomi_integrations::registry::trace_format(chunk.tool).is_none()
                    || !allowed(client)
                {
                    continue;
                }
                self.stage(chunk.tool, StageStatus::Running);
                let (body, sha256) = match prepare_upload(blobs, chunk)
                    .inspect_err(|_| self.stage(chunk.tool, StageStatus::Error))?
                {
                    Upload::Bytes { body, sha256 } => (body, sha256),
                    Upload::Skip(warning) => {
                        self.stage(chunk.tool, StageStatus::Error);
                        outcome.chunks_skipped += 1;
                        outcome.warnings.push(warning);
                        continue;
                    }
                };
                self.throttle(body.len(), backfill, sleep);
                if !allowed(client) {
                    self.stage(chunk.tool, StageStatus::Idle);
                    continue;
                }
                let headers = vec![
                    ("X-Tokonomi-Tool", chunk.tool.as_str().to_owned()),
                    ("X-Tokonomi-Session-Id", chunk.session_id.clone()),
                    ("X-Tokonomi-Source-Hash", chunk.source_hash.clone()),
                    ("X-Tokonomi-Seq", chunk.seq.to_string()),
                    ("X-Tokonomi-Sha256", sha256),
                ];
                match client.post_trace_chunk(&headers, &body) {
                    Ok(resp) if resp.status == 200 => {
                        self.backoff.reset();
                        self.stage(chunk.tool, StageStatus::Idle);
                        let Some(remote) = client.policy().filter(|p| p.traces) else {
                            return Ok(outcome);
                        };
                        // Trace headers omit the project, so project exclusions apply only before sending.
                        if !remote.allows_tool(chunk.tool) {
                            continue;
                        }
                        store
                            .acknowledge_trace(chunk, now_wall.as_microsecond())
                            .inspect_err(|_| self.stage(chunk.tool, StageStatus::Error))?;
                        outcome.chunks_uploaded += 1;
                    }
                    Ok(resp) if resp.status == 413 => {
                        self.stage(chunk.tool, StageStatus::Error);
                        outcome.chunks_skipped += 1;
                        outcome.warnings.push(format!(
                            "skipping trace chunk {}: hub responded HTTP 413 (payload too large), chunk remains queued",
                            chunk.blob_key
                        ));
                    }
                    Err(AgentAuthError::ReEnrollRequired) => {
                        self.stage(chunk.tool, StageStatus::Error);
                        outcome.stopped = true;
                        return Ok(outcome);
                    }
                    failure => {
                        self.stage(chunk.tool, StageStatus::Error);
                        outcome.retry_after =
                            Some(self.backoff.record_failure(&mut SystemJitterRng));
                        let reason = match failure {
                            Ok(resp) => format!("hub responded HTTP {}", resp.status),
                            Err(_) => "hub transport failed, check connectivity".to_owned(),
                        };
                        outcome.warnings.push(format!(
                            "trace upload failed, chunk remains queued: {reason}"
                        ));
                        return Ok(outcome);
                    }
                }
            }
            after = batch.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AgentEndpoint, Credentials, HubResponse, HubTransport};
    use crate::capture::capturer::TraceCapturer;
    use tokonomi_core::trace::decode_chunk;
    use tokonomi_core::{blob::LocalFsBlobStore, model::Tool};

    // Covers: R-PASS-6
    #[test]
    fn disabling_sync_during_backfill_leaves_the_chunk_queued()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("held.jsonl");
        std::fs::write(&path, "ticket42\n")?;
        let mut store = TokonomiStore::open_in_memory()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let capture = tokonomi_integrations::config::default_capture();
        let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);
        TraceCapturer::new().capture_jsonl_file(
            &mut store,
            &blobs,
            &capture,
            Tool::ClaudeCode,
            &path,
            None,
            now,
        )?;
        let mut client = HubClient::new(
            Credentials {
                hub_url: "https://hub.example.com".into(),
                machine_id: "m".into(),
                machine_secret: "tks_1".into(),
            },
            Box::new(TighteningHub("{}", Default::default())),
            false,
        )?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        let enabled = Arc::new(AtomicBool::new(true));
        let active = enabled.clone();
        let local = capture.clone();
        client.follow_settings(move |remote| {
            tokonomi_core::config::resolve_effective_sync_filter(
                &local,
                &SyncPolicy {
                    usage: true,
                    traces: active.load(Ordering::SeqCst),
                },
                remote,
            )
        });
        let mut syncer = TraceSyncer::new(Instant::now());
        syncer.backfill_bytes = 60 * tokonomi_core::trace::BACKFILL_BYTES_PER_SEC;
        let outcome = syncer.drain_once(
            &mut store,
            &blobs,
            &mut client,
            &capture,
            &SyncPolicy::default(),
            true,
            now,
            &mut |_| enabled.store(false, Ordering::SeqCst),
        )?;
        assert!(!enabled.load(Ordering::SeqCst));
        assert_eq!(outcome, TraceSyncOutcome::default());
        assert_eq!(store.list_local_unsynced_chunks(1)?.len(), 1);
        Ok(())
    }

    // Covers: R-LFT-17
    #[test]
    fn upload_preserves_each_archived_chunk_after_restart() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("tokonomi.sqlite");
        let blobs = LocalFsBlobStore::new(dir.path());
        let mut store = TokonomiStore::open(&db)?;
        let capture = tokonomi_integrations::config::default_capture();
        let mut now = Timestamp::now();
        for name in ["a", "b", "c", "d"] {
            now += jiff::SignedDuration::from_hours(1);
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, "sk-example ticket42\n")?;
            TraceCapturer::new().capture_jsonl_file(
                &mut store,
                &blobs,
                &capture,
                Tool::ClaudeCode,
                &path,
                None,
                now,
            )?;
        }
        drop(store);
        let mut store = TokonomiStore::open(&db)?;
        let chunks = store.list_local_unsynced_chunks(10)?;
        assert_eq!(chunks.len(), 4);
        for chunk in &chunks {
            let stored = blobs.get(&chunk.blob_key)?.ok_or("missing blob")?;
            for _ in 0..2 {
                let Upload::Bytes { body, sha256 } = prepare_upload(&blobs, chunk)? else {
                    return Err("unexpected skip".into());
                };
                assert_eq!(decode_chunk(&body)?, b"sk-example ticket42\n");
                assert_eq!(sha256, sha256_hex(&body));
                assert_eq!(body, stored);
                assert_eq!(sha256, chunk.sha256);
            }
            assert_eq!(blobs.get(&chunk.blob_key)?, Some(stored));
            store.mark_local_chunk_synced(chunk.tool, &chunk.source_hash, chunk.seq, 1)?;
        }
        store.reset_local_sync_state()?;
        assert_eq!(store.list_local_unsynced_chunks(10)?, chunks);
        Ok(())
    }

    struct TighteningHub(&'static str, std::cell::Cell<bool>);

    impl HubTransport for TighteningHub {
        fn post(&self, _: &str, _: Option<&str>, _: &str) -> Result<HubResponse, String> {
            Ok(HubResponse {
                status: 200,
                body: r#"{"collection_policy":{}}"#.into(),
            })
        }

        fn post_bytes(
            &self,
            _: &str,
            _: Option<&str>,
            headers: &[(&str, String)],
            body: &[u8],
        ) -> Result<HubResponse, String> {
            let raw = decode_chunk(body).map_err(|e| e.to_string())?;
            let session = headers
                .iter()
                .find(|(key, _)| *key == "X-Tokonomi-Session-Id")
                .ok_or("missing session")?;
            assert_eq!(raw, b"ticket42\n");
            assert!(headers.contains(&("X-Tokonomi-Sha256", sha256_hex(body))));
            if session.1 == "unavailable" {
                return Ok(HubResponse {
                    status: 500,
                    body: String::new(),
                });
            }
            if session.1 == "large" {
                assert!(!self.1.replace(true), "retried 413 in the same drain");
                return Ok(HubResponse {
                    status: 413,
                    body: String::new(),
                });
            }
            Ok(HubResponse {
                status: 200,
                body: self.0.into(),
            })
        }
    }

    // Covers: R-LFT-16, R-HUB-1
    #[test]
    fn widening_after_tool_rejection_defers_replay_until_next_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        struct Hub(std::cell::Cell<usize>);
        impl HubTransport for Hub {
            fn post(&self, _: &str, _: Option<&str>, _: &str) -> Result<HubResponse, String> {
                Ok(HubResponse {
                    status: 200,
                    body: r#"{"collection_policy":{}}"#.into(),
                })
            }

            fn post_bytes(
                &self,
                _: &str,
                _: Option<&str>,
                headers: &[(&str, String)],
                _: &[u8],
            ) -> Result<HubResponse, String> {
                let index = self.0.get();
                let expected = ["claude_code", "codex", "claude_code"][index];
                assert!(headers.contains(&("X-Tokonomi-Tool", expected.into())));
                self.0.set(index + 1);
                if index == 0 {
                    return Ok(HubResponse {
                        status: 200,
                        body: r#"{"collection_policy":{"tools":["codex"]}}"#.into(),
                    });
                }
                self.post("", None, "")
            }
        }

        let dir = tempfile::tempdir()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let capture = tokonomi_integrations::config::default_capture();
        let mut store = TokonomiStore::open_in_memory()?;
        let mut capturer = TraceCapturer::new();
        let mut now = Timestamp::now();
        for tool in [Tool::ClaudeCode, Tool::Codex] {
            now += jiff::SignedDuration::from_hours(1);
            let path = dir.path().join(format!("{}.jsonl", tool.as_str()));
            std::fs::write(&path, "{}\n")?;
            capturer.capture_jsonl_file(&mut store, &blobs, &capture, tool, &path, None, now)?;
        }
        let creds = Credentials {
            hub_url: "https://hub.example.com".into(),
            machine_id: "m".into(),
            machine_secret: "tks_1".into(),
        };
        let mut client = HubClient::new(creds, Box::new(Hub(std::cell::Cell::new(0))), false)?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        let mut syncer = TraceSyncer::new(Instant::now());
        for remaining in [1, 0] {
            let out = syncer.drain_once(
                &mut store,
                &blobs,
                &mut client,
                &capture,
                &SyncPolicy::default(),
                false,
                now,
                &mut |_| {},
            )?;
            assert_eq!(out.chunks_uploaded, 1);
            let pending = store.list_local_unsynced_chunks(2)?;
            assert_eq!(pending.len(), remaining);
            if let Some(chunk) = pending.first() {
                assert_eq!(chunk.tool, Tool::ClaudeCode);
            }
        }
        Ok(())
    }

    // Covers: R-LFT-16, R-HUB-1
    #[test]
    fn rejected_trace_retries_after_widening() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let capture = tokonomi_integrations::config::default_capture();
        let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let path = dir.path().join("first.jsonl");
        std::fs::write(&path, "ticket42\n")?;
        for restricted in [
            r#"{"collection_policy":{"traces":false}}"#,
            r#"{"collection_policy":{"tools":["codex"]}}"#,
        ] {
            let mut store = TokonomiStore::open_in_memory()?;
            TraceCapturer::new().capture_jsonl_file(
                &mut store,
                &blobs,
                &capture,
                Tool::ClaudeCode,
                &path,
                Some("first"),
                now,
            )?;
            for (response, uploaded) in [
                (restricted, 0),
                (
                    r#"{"collection_policy":{"exclude_trace_projects":["first"]}}"#,
                    1,
                ),
            ] {
                let creds = Credentials {
                    hub_url: "https://hub.example.com".into(),
                    machine_id: "m".into(),
                    machine_secret: "tks_1".into(),
                };
                let mut client = HubClient::new(
                    creds,
                    Box::new(TighteningHub(response, Default::default())),
                    false,
                )?;
                client.post(AgentEndpoint::Heartbeat, "{}")?;
                let out = TraceSyncer::new(Instant::now()).drain_once(
                    &mut store,
                    &blobs,
                    &mut client,
                    &capture,
                    &SyncPolicy::default(),
                    false,
                    now,
                    &mut |_| {},
                )?;
                assert_eq!(out.chunks_uploaded, uploaded);
                assert_eq!(
                    store.list_local_unsynced_chunks(1)?.is_empty(),
                    uploaded == 1
                );
            }
        }
        Ok(())
    }

    fn drain_with_failure(
        failing: &str,
    ) -> Result<(TraceSyncOutcome, Vec<String>), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let mut store = TokonomiStore::open_in_memory()?;
        let capture = tokonomi_integrations::config::default_capture();
        let mut capturer = TraceCapturer::new();
        let mut now = Timestamp::now();
        for project in ["first", "private", failing, "last"] {
            now += jiff::SignedDuration::from_hours(1);
            let path = dir.path().join(format!("{project}.jsonl"));
            std::fs::write(&path, "ticket42\n")?;
            capturer.capture_jsonl_file(
                &mut store,
                &blobs,
                &capture,
                Tool::ClaudeCode,
                &path,
                Some(project),
                now,
            )?;
        }
        let creds = Credentials {
            hub_url: "https://hub.example.com".into(),
            machine_id: "m".into(),
            machine_secret: "tks_1".into(),
        };
        let mut client = HubClient::new(
            creds,
            Box::new(TighteningHub(
                r#"{"collection_policy":{"exclude_trace_projects":["private"]}}"#,
                Default::default(),
            )),
            false,
        )?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        let out = TraceSyncer::new(Instant::now()).drain_once(
            &mut store,
            &blobs,
            &mut client,
            &capture,
            &SyncPolicy::default(),
            false,
            now,
            &mut |_| {},
        )?;
        let pending = store
            .list_local_unsynced_chunks(4)?
            .into_iter()
            .map(|chunk| chunk.session_id)
            .collect();
        Ok((out, pending))
    }

    #[test]
    fn refreshes_exclusions_between_trace_uploads() -> Result<(), Box<dyn std::error::Error>> {
        let (out, pending) = drain_with_failure("large")?;
        assert_eq!(out.chunks_uploaded, 2);
        assert_eq!(out.chunks_skipped, 1);
        assert_eq!(out.warnings.len(), 1);
        assert!(out.warnings[0].contains("413"));
        assert_eq!(out.retry_after, None);
        assert_eq!(pending, ["private", "large"]);
        Ok(())
    }

    #[test]
    fn server_error_stops_trace_drain() -> Result<(), Box<dyn std::error::Error>> {
        let (out, pending) = drain_with_failure("unavailable")?;
        assert_eq!(out.chunks_uploaded, 1);
        assert_eq!(out.chunks_skipped, 0);
        assert_eq!(out.warnings.len(), 1);
        assert!(out.warnings[0].contains("500"));
        assert!(
            (Duration::from_secs(1)..=Duration::from_millis(1200))
                .contains(&out.retry_after.ok_or("missing retry")?)
        );
        assert_eq!(pending, ["private", "unavailable", "last"]);
        Ok(())
    }
    // Covers: R-LFT-16, R-LFT-18
    #[test]
    fn refreshes_exclusions_across_trace_pages() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let mut store = TokonomiStore::open_in_memory()?;
        let capture = tokonomi_integrations::config::default_capture();
        let mut capturer = TraceCapturer::new();
        let mut now = Timestamp::from_second(4_102_444_800)?; // After the fixture files’ modification times.
        for project in ["first", "private", "last"] {
            now += jiff::SignedDuration::from_hours(1);
            let path = dir.path().join(format!("{project}.jsonl"));
            std::fs::write(&path, "ticket42\n")?;
            capturer.capture_jsonl_file(
                &mut store,
                &blobs,
                &capture,
                Tool::ClaudeCode,
                &path,
                Some(project),
                now,
            )?;
        }
        let local = store.local_machine_id()?;
        let excluded = 2 * SYNC_BATCH + 1;
        let hash = sha256_hex(b"queued");
        for seq in 0..=excluded {
            store.put_remote_trace_chunk(
                &local,
                &tokonomi_store::NewLocalTraceChunk {
                    tool: Tool::ClaudeCode,
                    session_id: "queued".into(),
                    source_hash: hash.clone(),
                    seq: seq.try_into()?,
                    sha256: "unused".into(),
                    blob_key: tokonomi_core::trace::blob_key(
                        &local,
                        Tool::ClaudeCode,
                        &hash,
                        seq.try_into()?,
                    ),
                    compressed_bytes: 1,
                    parser_version: 1,
                    captured_at_us: now.as_microsecond() - 1,
                    project: (seq < excluded).then(|| "private".into()),
                },
            )?;
        }
        let creds = Credentials {
            hub_url: "https://hub.example.com".into(),
            machine_id: "m".into(),
            machine_secret: "tks_1".into(),
        };
        let mut client = HubClient::new(
            creds,
            Box::new(TighteningHub(
                r#"{"collection_policy":{"exclude_trace_projects":["private"]}}"#,
                Default::default(),
            )),
            false,
        )?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        let out = TraceSyncer::new(Instant::now()).drain_once(
            &mut store,
            &blobs,
            &mut client,
            &capture,
            &SyncPolicy::default(),
            false,
            now,
            &mut |_| {},
        )?;
        assert_eq!(out.chunks_uploaded, 2);
        assert_eq!(out.chunks_skipped, 1);
        assert_eq!(out.warnings.len(), 1);
        assert!(out.warnings[0].contains(&format!("{excluded:08}.zst")));
        let pending = store.list_local_unsynced_chunks(excluded + 4)?;
        assert_eq!(pending.len(), excluded + 2);
        assert_eq!(pending[0].session_id, "private");
        Ok(())
    }
}
