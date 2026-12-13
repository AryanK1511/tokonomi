use rusqlite::{Connection, Row, Transaction, TransactionBehavior, params};
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::config::RedactionPolicy;
use tokonomi_core::model::Tool;

use super::connection::TokonomiStore;
use super::schema::{limit_param, parse_tool};
use crate::TraceCursor;
use crate::error::StoreError;
use tokonomi_core::num::{to_i64, to_u64};

const CHUNK_COLUMNS: &str = "machine_id, tool, session_id, source_hash, seq, sha256, blob_key, \
    compressed_bytes, parser_version, captured_at_us, project, synced_at_us, indexed_at_us, capture_pattern_hashes";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewLocalTraceChunk {
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub blob_key: String,
    pub compressed_bytes: u64,
    pub parser_version: i64,
    pub captured_at_us: i64,
    pub project: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalTraceChunkRecord {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub blob_key: String,
    pub compressed_bytes: u64,
    pub parser_version: i64,
    pub captured_at_us: i64,
    pub project: Option<String>,
    pub synced_at_us: Option<i64>,
    pub indexed_at_us: Option<i64>,
    /// NULL for disabled or unknown redaction, empty for built-ins alone.
    pub capture_pattern_hashes: Option<String>,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct PurgeReport {
    pub chunks_deleted: u64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ResyncReport {
    pub events_reset: u64,
    pub chunks_reset: u64,
}

fn row_to_chunk(row: &Row<'_>) -> rusqlite::Result<LocalTraceChunkRecord> {
    Ok(LocalTraceChunkRecord {
        machine_id: row.get(0)?,
        tool: parse_tool(&row.get::<_, String>(1)?)?,
        session_id: row.get(2)?,
        source_hash: row.get(3)?,
        seq: to_u64(row.get(4)?),
        sha256: row.get(5)?,
        blob_key: row.get(6)?,
        compressed_bytes: to_u64(row.get(7)?),
        parser_version: row.get(8)?,
        captured_at_us: row.get(9)?,
        project: row.get(10)?,
        synced_at_us: row.get(11)?,
        indexed_at_us: row.get(12)?,
        capture_pattern_hashes: row.get(13)?,
    })
}

impl TokonomiStore {
    fn insert_chunk(
        conn: &Connection,
        machine_id: &str,
        chunk: &NewLocalTraceChunk,
        hashes: Option<&str>,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO trace_chunks (machine_id, tool, session_id, source_hash, seq, sha256,
                blob_key, compressed_bytes, parser_version, captured_at_us, project,
                synced_at_us, indexed_at_us, capture_pattern_hashes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL, ?12)
             ON CONFLICT (machine_id, tool, source_hash, seq) DO NOTHING",
            params![
                machine_id,
                chunk.tool.as_str(),
                chunk.session_id,
                chunk.source_hash,
                to_i64(chunk.seq),
                chunk.sha256,
                chunk.blob_key,
                to_i64(chunk.compressed_bytes),
                chunk.parser_version,
                chunk.captured_at_us,
                chunk.project,
                hashes,
            ],
        )?;
        Ok(())
    }

    fn lock_trace_cursor(
        &self,
        path: &str,
        expected: Option<&TraceCursor>,
    ) -> Result<Transaction<'_>, StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.get_trace_cursor(path)?.as_ref() != expected {
            return Err(StoreError::Other(
                "trace cursor changed during capture".into(),
            ));
        }
        Ok(tx)
    }

    pub fn commit_trace_capture(
        &mut self,
        saved: Option<&TraceCursor>,
        cursor: &TraceCursor,
        next: &TraceCursor,
        blobs: &dyn ChunkBlobStore,
        policy: &RedactionPolicy,
        chunks: &[(NewLocalTraceChunk, Vec<u8>)],
    ) -> Result<(), StoreError> {
        let hashes = policy.capture_pattern_hashes();
        let mut tx = self.lock_trace_cursor(&cursor.source_path, saved)?;
        if saved != Some(cursor) {
            // The source hash must survive even a failure on the first blob.
            Self::upsert_trace_cursor(&tx, cursor)?;
            tx.commit()?;
            tx = self.lock_trace_cursor(&cursor.source_path, Some(cursor))?;
        }
        for (seq, (chunk, bytes)) in (cursor.next_seq..).zip(chunks) {
            let key = tokonomi_core::trace::blob_key(
                &self.local_machine_id,
                chunk.tool,
                &cursor.source_hash,
                seq,
            );
            if chunk.blob_key != key || chunk.source_hash != cursor.source_hash || chunk.seq != seq
            {
                return Err(BlobError::InvalidKey(chunk.blob_key.clone()).into());
            }
            let committed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM trace_chunks WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4)",
                params![self.local_machine_id, chunk.tool.as_str(), chunk.source_hash, to_i64(chunk.seq)],
                |row| row.get(0),
            )?;
            if committed {
                return Err(BlobError::AlreadyExists(chunk.blob_key.clone()).into());
            }
            // Only the current writer can own this uncommitted local key under BEGIN IMMEDIATE.
            match blobs.put(&chunk.blob_key, bytes) {
                Err(BlobError::AlreadyExists(_)) => {
                    blobs.delete(&chunk.blob_key)?;
                    blobs.put(&chunk.blob_key, bytes)?;
                }
                result => result?,
            }
            Self::insert_chunk(&tx, &self.local_machine_id, chunk, hashes.as_deref())?;
        }
        Self::upsert_trace_cursor(&tx, next)?;
        tx.commit()?;
        Ok(())
    }

    pub fn commit_local_trace_batch(
        &mut self,
        cursor: &TraceCursor,
        chunks: &[NewLocalTraceChunk],
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for chunk in chunks {
            Self::insert_chunk(&tx, &self.local_machine_id, chunk, None)?;
        }
        Self::upsert_trace_cursor(&tx, cursor)?;
        tx.commit()?;
        Ok(())
    }

    pub fn put_remote_trace_chunk(
        &mut self,
        machine_id: &str,
        chunk: &NewLocalTraceChunk,
    ) -> Result<(), StoreError> {
        Self::insert_chunk(&self.conn, machine_id, chunk, None)?;
        Ok(())
    }

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHUNK_COLUMNS} FROM trace_chunks WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, tool, source_hash, seq"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_chunk)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_local_unsynced_chunks(
        &self,
        limit: usize,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        self.list_local_unsynced_chunks_after(None, limit)
    }

    pub fn list_local_unsynced_chunks_after(
        &self,
        after: Option<&LocalTraceChunkRecord>,
        limit: usize,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        let (time, hash, seq, tool) = after.map_or((i64::MIN, "", i64::MIN, ""), |chunk| {
            (
                chunk.captured_at_us,
                chunk.source_hash.as_str(),
                to_i64(chunk.seq),
                chunk.tool.as_str(),
            )
        });
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHUNK_COLUMNS} FROM trace_chunks
             WHERE machine_id = ?1 AND synced_at_us IS NULL
             AND (captured_at_us, source_hash, seq, tool) > (?2, ?3, ?4, ?5)
             ORDER BY captured_at_us, source_hash, seq, tool LIMIT ?6"
        ))?;
        let rows = stmt.query_map(
            params![
                self.local_machine_id,
                time,
                hash,
                seq,
                tool,
                limit_param(limit)
            ],
            row_to_chunk,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_local_chunk_synced(
        &mut self,
        tool: Tool,
        source_hash: &str,
        seq: u64,
        synced_at_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE trace_chunks SET synced_at_us = ?5
             WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
            params![
                self.local_machine_id,
                tool.as_str(),
                source_hash,
                to_i64(seq),
                synced_at_us
            ],
        )?;
        Ok(())
    }

    pub fn purge_expired_local_traces(
        &mut self,
        blobs: &dyn ChunkBlobStore,
        before_us: i64,
    ) -> Result<PurgeReport, StoreError> {
        let expired: Vec<LocalTraceChunkRecord> = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {CHUNK_COLUMNS} FROM trace_chunks
                 WHERE machine_id = ?1 AND captured_at_us < ?2
                 ORDER BY captured_at_us, source_hash, seq"
            ))?;
            let rows = stmt.query_map(params![self.local_machine_id, before_us], row_to_chunk)?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut report = PurgeReport::default();
        for chunk in expired {
            blobs
                .delete(&chunk.blob_key)
                .map_err(|e| StoreError::Other(e.to_string()))?;
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let key = params![
                chunk.machine_id,
                chunk.tool.as_str(),
                chunk.source_hash,
                to_i64(chunk.seq)
            ];
            tx.execute(
                "DELETE FROM trace_fts
                 WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
                key,
            )?;
            tx.execute(
                "DELETE FROM trace_chunks
                 WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
                key,
            )?;
            tx.commit()?;
            report.chunks_deleted += 1;
        }
        Ok(report)
    }

    pub fn reset_local_sync_state(&mut self) -> Result<ResyncReport, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let events = tx.execute(
            "UPDATE usage_events SET synced_at = NULL WHERE machine_id = ?1",
            [&self.local_machine_id],
        )?;
        let chunks = tx.execute(
            "UPDATE trace_chunks SET synced_at_us = NULL WHERE machine_id = ?1",
            [&self.local_machine_id],
        )?;
        tx.commit()?;
        Ok(ResyncReport {
            events_reset: u64::try_from(events).unwrap_or(u64::MAX),
            chunks_reset: u64::try_from(chunks).unwrap_or(u64::MAX),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_core::blob::LocalFsBlobStore;
    use tokonomi_core::trace::blob_key;

    // Covers: R-LFT-11, R-LFT-12
    #[test]
    fn capture_validates_identity_and_preserves_committed_bytes() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let mut store = TokonomiStore::open_in_memory()?;
        let tool = Tool::Codex;
        let cursor = crate::effective_trace_cursor(tool, "log", None, None, 4, 1);
        let next = TraceCursor {
            next_seq: 1,
            byte_offset: 4,
            ..cursor.clone()
        };
        let key = blob_key(&store.local_machine_id()?, tool, &cursor.source_hash, 0);
        let chunk = NewLocalTraceChunk {
            tool,
            session_id: "session".into(),
            source_hash: cursor.source_hash.clone(),
            seq: 0,
            sha256: tokonomi_core::model::sha256_hex(b"data"),
            blob_key: key.clone(),
            compressed_bytes: 4,
            parser_version: 1,
            captured_at_us: 1,
            project: None,
        };
        let policy = RedactionPolicy::default();
        let invalid = [
            NewLocalTraceChunk {
                blob_key: blob_key(&store.local_machine_id()?, tool, &cursor.source_hash, 1),
                ..chunk.clone()
            },
            NewLocalTraceChunk {
                source_hash: "b".repeat(64),
                ..chunk.clone()
            },
            NewLocalTraceChunk {
                seq: 1,
                ..chunk.clone()
            },
        ];
        for bad in invalid {
            let saved = store.get_trace_cursor("log")?;
            assert!(matches!(
                store.commit_trace_capture(
                    saved.as_ref(),
                    &cursor,
                    &next,
                    &blobs,
                    &policy,
                    &[(bad, b"data".to_vec())]
                ),
                Err(StoreError::Blob(BlobError::InvalidKey(_)))
            ));
            assert_eq!(store.get_trace_cursor("log")?.as_ref(), Some(&cursor));
            assert!(store.list_trace_chunks(None)?.is_empty());
            assert!(!blobs.exists(&key)?);
        }
        store.commit_trace_capture(
            Some(&cursor),
            &cursor,
            &next,
            &blobs,
            &policy,
            &[(chunk.clone(), b"data".to_vec())],
        )?;
        let rows = store.list_trace_chunks(None)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].blob_key, key);
        assert_eq!(rows[0].sha256, chunk.sha256);
        assert_eq!(rows[0].capture_pattern_hashes.as_deref(), Some(""));
        assert_eq!(store.get_trace_cursor("log")?, Some(next.clone()));

        let conflict = [(chunk, b"oops".to_vec())];
        assert!(matches!(
            store.commit_trace_capture(Some(&cursor), &cursor, &next, &blobs, &policy, &conflict),
            Err(StoreError::Other(_))
        ));
        assert_eq!(store.get_trace_cursor("log")?, Some(next.clone()));
        // A lagging cursor cannot authorize replacing an existing row.
        store.put_trace_cursor(&cursor)?;
        assert!(matches!(
            store.commit_trace_capture(Some(&cursor), &cursor, &next, &blobs, &policy, &conflict),
            Err(StoreError::Blob(BlobError::AlreadyExists(_)))
        ));
        assert_eq!(store.list_trace_chunks(None)?, rows);
        assert_eq!(blobs.get(&key)?, Some(b"data".to_vec()));
        Ok(())
    }

    // Covers: R-LFT-16
    #[test]
    fn pages_unsynced_chunks_past_ties_and_acknowledged_rows() -> Result<(), StoreError> {
        let mut store = TokonomiStore::open_in_memory()?;
        let local = store.local_machine_id()?;
        let keys = [
            (1, "a", 0, Tool::ClaudeCode),
            (1, "a", 0, Tool::Codex),
            (1, "a", 1, Tool::ClaudeCode),
            (1, "b", 0, Tool::ClaudeCode),
            (2, "a", 2, Tool::ClaudeCode),
        ];
        for (captured_at_us, hash, seq, tool) in keys.into_iter().rev() {
            store.put_remote_trace_chunk(
                &local,
                &NewLocalTraceChunk {
                    tool,
                    captured_at_us,
                    seq,
                    source_hash: hash.into(),
                    session_id: "session".into(),
                    sha256: "digest".into(),
                    blob_key: "key".into(),
                    compressed_bytes: 1,
                    parser_version: 1,
                    project: None,
                },
            )?;
        }
        let mut after = None;
        for key in keys {
            let page = store.list_local_unsynced_chunks_after(after.as_ref(), 1)?;
            assert_eq!(page.len(), 1);
            let row = &page[0];
            assert_eq!(
                (
                    row.captured_at_us,
                    row.source_hash.as_str(),
                    row.seq,
                    row.tool
                ),
                key
            );
            if row.tool == Tool::Codex {
                store.mark_local_chunk_synced(row.tool, &row.source_hash, row.seq, 3)?;
            }
            after = page.into_iter().next();
        }
        assert!(
            store
                .list_local_unsynced_chunks_after(after.as_ref(), 1)?
                .is_empty()
        );
        assert_eq!(store.list_local_unsynced_chunks(10)?.len(), 4);
        Ok(())
    }
}
