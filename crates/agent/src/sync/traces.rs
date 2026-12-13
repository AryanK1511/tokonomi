use std::time::{Duration, Instant};

use jiff::Timestamp;
use thiserror::Error;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::config::{
    CapturePolicy, EffectiveSyncFilter, SyncPolicy, resolve_effective_sync_filter,
};
use tokonomi_core::model::sha256_hex;
use tokonomi_core::redact::redact_trace_bytes;
use tokonomi_core::trace::{compress_redacted_chunk, decode_chunk, throttle_delay_us};
use tokonomi_store::StoreError;
use tokonomi_store::{LocalTraceChunkRecord, TokonomiStore};

use crate::auth::{AgentAuthError, HubClient};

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
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct TraceSyncer {
    started: Instant,
    backfill_bytes: u64,
}

enum Upload {
    Bytes { body: Vec<u8>, sha256: String },
    Skip(String),
}

fn prepare_upload(
    blobs: &dyn ChunkBlobStore,
    chunk: &LocalTraceChunkRecord,
    filter: &EffectiveSyncFilter,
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
    if !filter.needs_re_redaction {
        return Ok(Upload::Bytes {
            body: stored,
            sha256: chunk.sha256.clone(),
        });
    }
    let raw = match decode_chunk(&stored) {
        Ok(raw) => raw,
        Err(err) => {
            return Ok(Upload::Skip(format!(
                "skipping trace chunk {}: blob fails to decompress: {err}",
                chunk.blob_key
            )));
        }
    };
    let encoded = compress_redacted_chunk(&redact_trace_bytes(&raw, &filter.remote_redaction))?;
    Ok(Upload::Bytes {
        body: encoded.compressed,
        sha256: encoded.sha256,
    })
}

impl TraceSyncer {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            backfill_bytes: 0,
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
        let mut filter = resolve_effective_sync_filter(capture, sync, remote);
        if !filter.sync_traces {
            return Ok(outcome);
        }
        let mut offset = 0usize;
        loop {
            let pending = store.list_local_unsynced_chunks(offset + SYNC_BATCH)?;
            let batch: Vec<_> = pending.into_iter().skip(offset).collect();
            if batch.is_empty() {
                return Ok(outcome);
            }
            for chunk in batch {
                if !filter.allows_trace(chunk.tool, chunk.project.as_deref()) {
                    offset += 1;
                    continue;
                }
                let (body, sha256) = match prepare_upload(blobs, &chunk, &filter)? {
                    Upload::Bytes { body, sha256 } => (body, sha256),
                    Upload::Skip(warning) => {
                        outcome.chunks_skipped += 1;
                        outcome.warnings.push(warning);
                        offset += 1;
                        continue;
                    }
                };
                self.throttle(body.len(), backfill, sleep);
                let headers = [
                    ("X-Tokonomi-Tool", chunk.tool.as_str().to_owned()),
                    ("X-Tokonomi-Session-Id", chunk.session_id.clone()),
                    ("X-Tokonomi-Source-Hash", chunk.source_hash.clone()),
                    ("X-Tokonomi-Seq", chunk.seq.to_string()),
                    ("X-Tokonomi-Sha256", sha256),
                ];
                match client.post_trace_chunk(&headers, &body) {
                    Ok(resp) if resp.status == 200 => {
                        let Some(remote) = client.policy().filter(|p| p.traces) else {
                            return Ok(outcome);
                        };
                        filter = resolve_effective_sync_filter(capture, sync, remote);
                        // Trace headers omit the project, so project exclusions apply only before sending.
                        if !remote.allows_tool(chunk.tool) {
                            offset += 1;
                            continue;
                        }
                        store.mark_local_chunk_synced(
                            chunk.tool,
                            &chunk.source_hash,
                            chunk.seq,
                            now_wall.as_microsecond(),
                        )?;
                        outcome.chunks_uploaded += 1;
                    }
                    Ok(resp) if resp.status == 413 => {
                        outcome.chunks_skipped += 1;
                        outcome.warnings.push(format!(
                            "skipping trace chunk {}: hub responded HTTP 413 (payload too large), chunk remains queued",
                            chunk.blob_key
                        ));
                        offset += 1;
                        let Some(remote) = client.policy().filter(|p| p.traces) else {
                            return Ok(outcome);
                        };
                        filter = resolve_effective_sync_filter(capture, sync, remote);
                    }
                    Err(AgentAuthError::ReEnrollRequired) => {
                        outcome.stopped = true;
                        return Ok(outcome);
                    }
                    failure => {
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AgentEndpoint, Credentials, HubResponse, HubTransport};
    use crate::capture::capturer::TraceCapturer;
    use tokonomi_core::{blob::LocalFsBlobStore, model::Tool};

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
            let expected = if session.1 == "first" {
                "ticket42"
            } else {
                "[REDACTED]"
            };
            assert_eq!(raw, format!("{expected}\n").as_bytes());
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
        let capture = CapturePolicy::default();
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
        let capture = CapturePolicy::default();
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
        let capture = CapturePolicy::default();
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
                r#"{"collection_policy":{"exclude_trace_projects":["private"],"redaction":{"extra_patterns":["ticket42"]}}}"#,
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
    fn refreshes_exclusions_and_redaction_between_trace_uploads()
    -> Result<(), Box<dyn std::error::Error>> {
        let (out, pending) = drain_with_failure("large")?;
        assert_eq!(out.chunks_uploaded, 2);
        assert_eq!(out.chunks_skipped, 1);
        assert_eq!(out.warnings.len(), 1);
        assert!(out.warnings[0].contains("413"));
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
        assert_eq!(pending, ["private", "unavailable", "last"]);
        Ok(())
    }
}
