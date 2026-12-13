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
use tokonomi_store::error::StoreError;
use tokonomi_store::unified::{LocalTraceChunkRecord, TokonomiStore};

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
        let filter = resolve_effective_sync_filter(capture, sync, remote);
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
                        store.mark_local_chunk_synced(
                            chunk.tool,
                            &chunk.source_hash,
                            chunk.seq,
                            now_wall.as_microsecond(),
                        )?;
                        outcome.chunks_uploaded += 1;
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
