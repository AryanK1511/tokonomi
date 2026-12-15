use std::fs;
use std::io::{BufRead, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::Path;
use tokonomi_integrations::history;

use jiff::{SignedDuration, Timestamp};
use thiserror::Error;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::config::CapturePolicy;
use tokonomi_core::model::{ParseWarning, Tool};
use tokonomi_core::trace::{blob_key, encode_chunk, should_flush_tail, split_jsonl_chunks};
use tokonomi_store::StoreError;
use tokonomi_store::{NewLocalTraceChunk, PurgeReport, TokonomiStore};
use tokonomi_store::{TraceCursor, effective_trace_cursor};

use tokonomi_core::fs::file_identity;

use crate::capture::source::session_id_for;
use tokonomi_integrations::read_antigravity_trace_db;

const TRACE_PARSER_VERSION: i64 = 1;
const SECONDS_PER_DAY: i64 = 86_400;

#[derive(Debug, Error)]
pub enum TraceCaptureError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Blob(#[from] BlobError),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CaptureOutcome {
    pub chunks_captured: u64,
    pub warnings: Vec<ParseWarning>,
}

struct CaptureSource<'a> {
    tool: Tool,
    session_id: String,
    project: Option<&'a str>,
    saved: Option<TraceCursor>,
    stream_key: String,
    stream: Option<TraceCursor>,
    previous: Option<TraceCursor>,
}

impl<'a> CaptureSource<'a> {
    fn load(
        store: &TokonomiStore,
        tool: Tool,
        path: &Path,
        project: Option<&'a str>,
        saved: Option<TraceCursor>,
        first: &[u8],
        blobs: &dyn ChunkBlobStore,
    ) -> Result<Self, StoreError> {
        let session_id = session_id_for(tool, path);
        // File names change during rotation. The first record separates independent
        // streams in the same session. Offsets preserve repeated identical turns.
        let id = tokonomi_core::model::compute_event_id(
            tool,
            &session_id,
            &tokonomi_core::model::sha256_hex(first),
        );
        let stream_key = format!("trace-history:{id}");
        let stream = store.get_trace_cursor(&stream_key)?;
        let mut previous = stream.clone();
        if previous.is_none() && saved.is_none() {
            for (cursor, key) in store.prior_trace_sources(tool, &session_id)? {
                if first.is_empty()
                    || blobs
                        .get(&key)
                        .ok()
                        .flatten()
                        .and_then(|bytes| tokonomi_core::trace::decode_chunk(&bytes).ok())
                        .is_some_and(|chunk| chunk.starts_with(first))
                {
                    previous = Some(cursor);
                    break;
                }
            }
        }
        Ok(Self {
            tool,
            session_id,
            project,
            saved,
            stream_key,
            stream,
            previous,
        })
    }
}

#[derive(Default)]
pub struct TraceCapturer<'a> {
    allowed: Option<&'a dyn Fn() -> bool>,
}

impl std::fmt::Debug for TraceCapturer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceCapturer").finish_non_exhaustive()
    }
}

impl<'a> TraceCapturer<'a> {
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn guarded(allowed: &'a dyn Fn() -> bool) -> Self {
        Self {
            allowed: Some(allowed),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit store, blob store, policy, and clock keep capture deterministic in tests"
    )]
    pub fn capture_jsonl_file(
        &mut self,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        policy: &CapturePolicy,
        tool: Tool,
        path: &Path,
        project: Option<&str>,
        now_wall: Timestamp,
    ) -> Result<CaptureOutcome, TraceCaptureError> {
        use tokonomi_integrations::registry::{TraceFormat, trace_format};
        if !matches!(
            trace_format(tool),
            Some(TraceFormat::ClaudeJsonl | TraceFormat::CodexJsonl)
        ) || !policy.allows_trace_capture(tool, project)
        {
            return Ok(CaptureOutcome::default());
        }
        let source_path = path.to_string_lossy().into_owned();
        let meta = path.metadata()?;
        let packed = history::snapshot_id(path, &meta)?;
        let saved = store.get_trace_cursor(&source_path)?;
        if packed.is_some()
            && saved
                .as_ref()
                .is_some_and(|s| s.file_id == packed && s.byte_offset > 0)
        {
            return Ok(CaptureOutcome::default());
        }
        let id = packed.clone().or_else(|| file_identity(&meta));
        let cursor = effective_trace_cursor(
            tool,
            &source_path,
            saved.as_ref(),
            id.as_deref(),
            if packed.is_some() {
                u64::MAX
            } else {
                meta.len()
            },
            now_wall.as_microsecond(),
        );
        if packed.is_none() && cursor.byte_offset == meta.len() && cursor.byte_offset > 0 {
            return Ok(CaptureOutcome::default());
        }
        let mut file = BufReader::new(history::open(path)?);
        let mut first = Vec::new();
        file.read_until(b'\n', &mut first)?;
        let source = CaptureSource::load(store, tool, path, project, saved, &first, blobs)?;
        let start = cursor
            .byte_offset
            .max(source.previous.as_ref().map_or(0, |s| s.byte_offset));
        let mut pending = Vec::new();
        if packed.is_some() {
            let mut decoded = first;
            file.read_to_end(&mut decoded)?;
            if history::snapshot_id(path, &path.metadata()?)? != packed {
                return Err(std::io::Error::other("archive changed while reading").into());
            }
            pending = decoded;
        } else {
            let mut plain = fs::File::open(path)?;
            plain.seek(SeekFrom::Start(start.min(meta.len())))?;
            plain.read_to_end(&mut pending)?;
        }
        let length = if packed.is_some() {
            pending.len() as u64
        } else {
            meta.len()
        };
        let start = start.min(length);
        let remaining = if packed.is_some() {
            &pending[usize::try_from(start).unwrap_or(pending.len())..]
        } else {
            &pending[..]
        };
        let modified_us = meta
            .modified()
            .ok()
            .and_then(|t| Timestamp::try_from(t).ok())
            .map_or(i64::MIN, Timestamp::as_microsecond);
        let split = split_jsonl_chunks(
            remaining,
            should_flush_tail(modified_us, now_wall.as_microsecond()),
        );
        let mut next = cursor.clone();
        next.byte_offset = start + split.consumed;
        if next.byte_offset == cursor.byte_offset {
            return Ok(CaptureOutcome::default());
        }
        // A young archive may still have a tail waiting for the idle flush.
        if packed.is_some() && next.byte_offset < length {
            next.file_id = None;
        }
        let captured = self.commit(store, blobs, &source, cursor, next, &split.chunks, now_wall)?;
        Ok(CaptureOutcome {
            chunks_captured: captured,
            warnings: Vec::new(),
        })
    }

    pub fn capture_antigravity_db(
        &mut self,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        policy: &CapturePolicy,
        db_path: &Path,
        project: Option<&str>,
        now_wall: Timestamp,
    ) -> Result<CaptureOutcome, TraceCaptureError> {
        let tool = Tool::Antigravity;
        if !policy.allows_trace_capture(tool, project) {
            return Ok(CaptureOutcome::default());
        }
        let source_path = db_path.to_string_lossy().into_owned();
        let meta = fs::metadata(db_path)?;
        let saved = store.get_trace_cursor(&source_path)?;
        let packed = history::snapshot_id(db_path, &meta)?;
        if packed.is_some()
            && saved
                .as_ref()
                .is_some_and(|s| s.file_id == packed && s.next_seq > 0)
        {
            return Ok(CaptureOutcome::default());
        }
        let id = packed.or_else(|| file_identity(&meta));
        let cursor = effective_trace_cursor(
            tool,
            &source_path,
            saved.as_ref(),
            id.as_deref(),
            meta.len(),
            now_wall.as_microsecond(),
        );
        let source = CaptureSource::load(store, tool, db_path, project, saved, &[], blobs)?;
        let rows = cursor
            .last_row_idx
            .max(source.previous.as_ref().and_then(|c| c.last_row_idx));
        let metadata = cursor
            .last_meta_idx
            .max(source.previous.as_ref().and_then(|c| c.last_meta_idx));
        let export = read_antigravity_trace_db(db_path, rows, metadata)?;
        let split = split_jsonl_chunks(&export.bytes, true);
        let mut next = cursor.clone();
        next.last_row_idx = export.last_row_idx;
        next.last_meta_idx = export.last_meta_idx;
        let captured = self.commit(store, blobs, &source, cursor, next, &split.chunks, now_wall)?;
        Ok(CaptureOutcome {
            chunks_captured: captured,
            warnings: export.warnings,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "commit one source and its captured chunks"
    )]
    fn commit(
        &self,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        source: &CaptureSource<'_>,
        cursor: TraceCursor,
        mut next: TraceCursor,
        chunks: &[Vec<u8>],
        now_wall: Timestamp,
    ) -> Result<u64, TraceCaptureError> {
        if chunks.is_empty() && next == cursor {
            return Ok(0);
        }
        let machine_id = store.local_machine_id()?;
        let mut rows = Vec::with_capacity(chunks.len());
        for (offset, raw) in (0u64..).zip(chunks) {
            let seq = cursor.next_seq + offset;
            let encoded = encode_chunk(raw)?;
            let key = blob_key(&machine_id, source.tool, &cursor.source_hash, seq);
            rows.push((
                NewLocalTraceChunk {
                    tool: source.tool,
                    session_id: source.session_id.clone(),
                    source_hash: cursor.source_hash.clone(),
                    seq,
                    sha256: encoded.sha256,
                    blob_key: key,
                    compressed_bytes: u64::try_from(encoded.compressed.len()).unwrap_or(u64::MAX),
                    parser_version: TRACE_PARSER_VERSION,
                    captured_at_us: now_wall.as_microsecond(),
                    project: source.project.map(str::to_owned),
                },
                encoded.compressed,
            ));
        }
        let captured = u64::try_from(rows.len()).unwrap_or(u64::MAX);
        next.next_seq = cursor.next_seq + captured;
        let committed = store
            .commit_trace_capture_if(
                source.saved.as_ref(),
                &cursor,
                &next,
                blobs,
                &rows,
                Some((&source.stream_key, source.stream.as_ref())),
                || self.allowed.is_none_or(|f| f()),
            )
            .map_err(|err| match err {
                StoreError::Blob(err) => TraceCaptureError::Blob(err),
                other => TraceCaptureError::Store(other),
            })?;
        Ok(if committed { captured } else { 0 })
    }

    pub fn sweep_retention(
        &self,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        policy: &CapturePolicy,
        now_wall: Timestamp,
    ) -> Result<PurgeReport, TraceCaptureError> {
        let Some(days) = policy.trace_retention_days.filter(|d| *d > 0) else {
            return Ok(PurgeReport::default());
        };
        let days = i64::try_from(days).unwrap_or(i64::MAX);
        let retention = SignedDuration::from_secs(days.saturating_mul(SECONDS_PER_DAY));
        let cutoff = now_wall
            .checked_sub(retention)
            .unwrap_or(Timestamp::MIN)
            .as_microsecond();
        Ok(store.purge_expired_local_traces(blobs, cutoff)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tokonomi_core::blob::LocalFsBlobStore;
    use tokonomi_core::trace::decode_chunk;

    // Covers: R-LFT-11, R-LFT-12
    #[test]
    fn grown_tail_retries_after_insert_failure() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("tokonomi.sqlite");
        let path = dir.path().join("session.jsonl");
        let blobs = LocalFsBlobStore::new(dir.path());
        let mut store = TokonomiStore::open(&db)?;
        let machine = store.local_machine_id()?;
        let policy = tokonomi_integrations::config::default_capture();
        let capture = |store: &mut TokonomiStore, policy: &CapturePolicy| {
            TraceCapturer::new().capture_jsonl_file(
                store,
                &blobs,
                policy,
                Tool::ClaudeCode,
                &path,
                None,
                Timestamp::now() + SignedDuration::from_hours(1),
            )
        };
        fs::write(&path, "1\n")?;
        capture(&mut store, &policy)?;
        let saved = store
            .get_trace_cursor(&path.to_string_lossy())?
            .ok_or("cursor")?;
        let key = |seq| blob_key(&machine, Tool::ClaudeCode, &saved.source_hash, seq);
        let first = blobs.get(&key(0))?.ok_or("first")?;
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON trace_chunks
            BEGIN SELECT RAISE(ABORT, 'crash'); END;",
        )?;
        fs::write(&path, "1\n2\n")?;
        assert!(capture(&mut store, &policy).is_err());
        assert_eq!(decode_chunk(&blobs.get(&key(1))?.ok_or("tail")?)?, b"2\n");
        assert_eq!(
            store.get_trace_cursor(&saved.source_path)?.as_ref(),
            Some(&saved)
        );
        conn.execute_batch("DROP TRIGGER fail_insert")?;
        drop(store);
        let mut store = TokonomiStore::open(&db)?;
        fs::write(&path, "1\n2\n3\n")?;
        assert_eq!(capture(&mut store, &policy)?.chunks_captured, 1);
        assert_eq!(capture(&mut store, &policy)?.chunks_captured, 0);
        assert!(
            store
                .commit_trace_capture(Some(&saved), &saved, &saved, &blobs, &[])
                .is_err()
        );
        let end = store.get_trace_cursor(&saved.source_path)?.ok_or("end")?;
        assert_eq!((end.byte_offset, end.next_seq), (6, 2));
        assert_eq!(end.source_hash, saved.source_hash);
        let rows = store.list_trace_chunks(None)?;
        assert_eq!(rows.len(), 2);
        assert!(matches!(
            blobs.put(&key(0), b"conflict"),
            Err(BlobError::AlreadyExists(_))
        ));
        assert_eq!(blobs.get(&key(0))?, Some(first));
        assert_eq!(
            decode_chunk(&blobs.get(&key(1))?.ok_or("retry")?)?,
            b"2\n3\n"
        );
        Ok(())
    }
}
