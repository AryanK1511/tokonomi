use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::model::Tool;
use tokonomi_core::num::{to_i64, to_u64};

use crate::cursors::{read_trace_cursor, write_trace_cursor};
use crate::hub::parse_tool;
use crate::schema::{trace_chunks, usage_events};
use crate::{StoreError, TokonomiStore, TraceCursor};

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

#[derive(Clone, QueryableByName, Queryable, Selectable, Insertable)]
#[diesel(table_name = trace_chunks)]
#[diesel(check_for_backend(Sqlite))]
#[diesel(treat_none_as_default_value = false)]
pub(crate) struct ChunkRow {
    pub(crate) machine_id: String,
    pub(crate) tool: String,
    pub(crate) session_id: String,
    pub(crate) source_hash: String,
    pub(crate) seq: i64,
    pub(crate) sha256: String,
    pub(crate) blob_key: String,
    pub(crate) compressed_bytes: i64,
    pub(crate) parser_version: i64,
    pub(crate) captured_at_us: i64,
    pub(crate) project: Option<String>,
    pub(crate) synced_at_us: Option<i64>,
    pub(crate) indexed_at_us: Option<i64>,
}

pub(crate) fn row_to_chunk(row: ChunkRow) -> Result<LocalTraceChunkRecord, StoreError> {
    Ok(LocalTraceChunkRecord {
        machine_id: row.machine_id,
        tool: parse_tool(&row.tool)?,
        session_id: row.session_id,
        source_hash: row.source_hash,
        seq: to_u64(row.seq),
        sha256: row.sha256,
        blob_key: row.blob_key,
        compressed_bytes: to_u64(row.compressed_bytes),
        parser_version: row.parser_version,
        captured_at_us: row.captured_at_us,
        project: row.project,
        synced_at_us: row.synced_at_us,
        indexed_at_us: row.indexed_at_us,
    })
}

fn insert_chunk(
    conn: &mut SqliteConnection,
    machine_id: &str,
    chunk: &NewLocalTraceChunk,
) -> QueryResult<usize> {
    diesel::insert_into(trace_chunks::table)
        .values(&ChunkRow {
            machine_id: machine_id.to_owned(),
            tool: chunk.tool.as_str().to_owned(),
            session_id: chunk.session_id.clone(),
            source_hash: chunk.source_hash.clone(),
            seq: to_i64(chunk.seq),
            sha256: chunk.sha256.clone(),
            blob_key: chunk.blob_key.clone(),
            compressed_bytes: to_i64(chunk.compressed_bytes),
            parser_version: chunk.parser_version,
            captured_at_us: chunk.captured_at_us,
            project: chunk.project.clone(),
            synced_at_us: None,
            indexed_at_us: None,
        })
        .on_conflict_do_nothing()
        .execute(conn)
}

fn check_trace_cursor(
    conn: &mut SqliteConnection,
    path: &str,
    expected: Option<&TraceCursor>,
) -> Result<(), StoreError> {
    if read_trace_cursor(conn, path)?.as_ref() != expected {
        return Err(StoreError::Other(
            "trace cursor changed during capture".into(),
        ));
    }
    Ok(())
}

pub(crate) fn load_chunks(
    conn: &mut SqliteConnection,
    machine_id: Option<&str>,
    only_unindexed: bool,
) -> Result<Vec<ChunkRow>, StoreError> {
    use trace_chunks::dsl as tc;

    let mut query = tc::trace_chunks
        .order((
            tc::machine_id.asc(),
            tc::tool.asc(),
            tc::source_hash.asc(),
            tc::seq.asc(),
        ))
        .select(ChunkRow::as_select())
        .into_boxed();
    if let Some(m) = machine_id {
        query = query.filter(tc::machine_id.eq(m.to_owned()));
    }
    if only_unindexed {
        query = query.filter(tc::indexed_at_us.is_null());
    }
    Ok(query.load(conn)?)
}

fn delete_chunk_docs(conn: &mut SqliteConnection, c: &ChunkRow) -> Result<(), StoreError> {
    diesel::sql_query(
        "DELETE FROM trace_fts WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
    )
    .bind::<Text, _>(&c.machine_id)
    .bind::<Text, _>(&c.tool)
    .bind::<Text, _>(&c.source_hash)
    .bind::<BigInt, _>(c.seq)
    .execute(conn)?;
    Ok(())
}

pub(crate) fn delete_chunk(
    conn: &mut SqliteConnection,
    blobs: &dyn ChunkBlobStore,
    row: &ChunkRow,
) -> Result<(), StoreError> {
    blobs.delete(&row.blob_key)?;
    conn.immediate_transaction(|conn| {
        delete_chunk_docs(conn, row)?;
        diesel::delete(trace_chunks::table.find((
            &row.machine_id,
            &row.tool,
            &row.source_hash,
            row.seq,
        )))
        .execute(conn)?;
        Ok(())
    })
}

impl TokonomiStore {
    pub fn commit_trace_capture(
        &mut self,
        saved: Option<&TraceCursor>,
        cursor: &TraceCursor,
        next: &TraceCursor,
        blobs: &dyn ChunkBlobStore,
        chunks: &[(NewLocalTraceChunk, Vec<u8>)],
    ) -> Result<(), StoreError> {
        self.commit_trace_capture_if(saved, cursor, next, blobs, chunks, None, || true)
            .map(|_| ())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "compare and advance the physical and logical trace cursors atomically"
    )]
    pub fn commit_trace_capture_if(
        &self,
        saved: Option<&TraceCursor>,
        cursor: &TraceCursor,
        next: &TraceCursor,
        blobs: &dyn ChunkBlobStore,
        chunks: &[(NewLocalTraceChunk, Vec<u8>)],
        history: Option<(&str, Option<&TraceCursor>)>,
        allowed: impl Fn() -> bool,
    ) -> Result<bool, StoreError> {
        // Serialize competing archive writers without holding SQLite during compression or disk I/O.
        let _writer = self
            .capture_writer
            .lock()
            .map_err(|_| StoreError::Other("capture writer poisoned".into()))?;
        let _file = if let Some(path) = &self.capture_lock {
            let file = std::fs::File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path)?;
            file.lock()?;
            Some(file)
        } else {
            None
        };
        if !allowed() {
            return Ok(false);
        }
        let mut conn = self.conn()?;
        if let Some((path, previous)) = history {
            check_trace_cursor(&mut conn, path, previous)?;
        }
        if saved != Some(cursor) {
            // Keep the source hash even if the first blob write fails.
            conn.immediate_transaction::<_, StoreError, _>(|conn| {
                check_trace_cursor(conn, &cursor.source_path, saved)?;
                write_trace_cursor(conn, cursor)?;
                Ok(())
            })?;
        }
        check_trace_cursor(&mut conn, &cursor.source_path, Some(cursor))?;
        drop(conn);
        for (index, (seq, (chunk, bytes))) in (cursor.next_seq..).zip(chunks).enumerate() {
            if !allowed() {
                for (written, _) in &chunks[..index] {
                    blobs.delete(&written.blob_key)?;
                }
                return Ok(false);
            }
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
            let existing = trace_chunks::table.find((
                &self.local_machine_id,
                chunk.tool.as_str(),
                &chunk.source_hash,
                to_i64(seq),
            ));
            if diesel::select(diesel::dsl::exists(existing)).get_result(&mut *self.conn()?)? {
                return Err(BlobError::AlreadyExists(chunk.blob_key.clone()).into());
            }

            match blobs.put(&key, bytes) {
                Err(BlobError::AlreadyExists(_)) => {
                    blobs.delete(&key)?;
                    blobs.put(&key, bytes)?;
                }
                result => result?,
            }
        }
        let committed = self
            .conn()?
            .immediate_transaction::<_, StoreError, _>(|conn| {
                check_trace_cursor(conn, &cursor.source_path, Some(cursor))?;
                if !allowed() {
                    return Ok(false);
                }
                for (chunk, _) in chunks {
                    insert_chunk(conn, &self.local_machine_id, chunk)?;
                }
                write_trace_cursor(conn, next)?;
                // Keep the furthest position across file moves and compression. Retention
                // and deletion intentionally leave both kinds of cursor intact.
                if let Some((path, previous)) = history {
                    let mut stream = next.clone();
                    stream.source_path = path.to_owned();
                    if let Some(old) = previous {
                        stream.byte_offset = old.byte_offset.max(next.byte_offset);
                        stream.last_row_idx = old.last_row_idx.max(next.last_row_idx);
                        stream.last_meta_idx = old.last_meta_idx.max(next.last_meta_idx);
                    }
                    write_trace_cursor(conn, &stream)?;
                }
                Ok(true)
            })?;
        if !committed {
            for (chunk, _) in chunks {
                blobs.delete(&chunk.blob_key)?;
            }
        }
        Ok(committed)
    }

    pub fn commit_local_trace_batch(
        &mut self,
        cursor: &TraceCursor,
        chunks: &[NewLocalTraceChunk],
    ) -> Result<(), StoreError> {
        self.conn()?.immediate_transaction(|conn| {
            for chunk in chunks {
                insert_chunk(conn, &self.local_machine_id, chunk)?;
            }
            write_trace_cursor(conn, cursor)?;
            Ok(())
        })
    }

    pub fn put_remote_trace_chunk(
        &mut self,
        machine_id: &str,
        chunk: &NewLocalTraceChunk,
    ) -> Result<(), StoreError> {
        insert_chunk(&mut *self.conn()?, machine_id, chunk)?;
        Ok(())
    }

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        load_chunks(&mut *self.conn()?, machine_id, false)?
            .into_iter()
            .map(row_to_chunk)
            .collect()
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

        diesel::sql_query(
            "SELECT * FROM trace_chunks
             WHERE machine_id = ?1 AND synced_at_us IS NULL
               AND (captured_at_us, source_hash, seq, tool) > (?2, ?3, ?4, ?5)
             ORDER BY captured_at_us, source_hash, seq, tool LIMIT ?6",
        )
        .bind::<Text, _>(&self.local_machine_id)
        .bind::<BigInt, _>(time)
        .bind::<Text, _>(hash)
        .bind::<BigInt, _>(seq)
        .bind::<Text, _>(tool)
        .bind::<BigInt, _>(i64::try_from(limit).unwrap_or(i64::MAX))
        .load::<ChunkRow>(&mut *self.conn()?)?
        .into_iter()
        .map(row_to_chunk)
        .collect()
    }

    pub fn mark_local_chunk_synced(
        &mut self,
        tool: Tool,
        source_hash: &str,
        seq: u64,
        synced_at_us: i64,
    ) -> Result<(), StoreError> {
        diesel::update(trace_chunks::table.find((
            &self.local_machine_id,
            tool.as_str(),
            source_hash,
            to_i64(seq),
        )))
        .set(trace_chunks::synced_at_us.eq(synced_at_us))
        .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn purge_expired_local_traces(
        &mut self,
        blobs: &dyn ChunkBlobStore,
        before_us: i64,
    ) -> Result<PurgeReport, StoreError> {
        use trace_chunks::dsl as tc;
        let mut conn = self.conn()?;
        let expired = tc::trace_chunks
            .filter(tc::machine_id.eq(&self.local_machine_id))
            .filter(tc::captured_at_us.lt(before_us))
            .order((tc::captured_at_us, tc::source_hash, tc::seq))
            .select(ChunkRow::as_select())
            .load(&mut *conn)?;
        let mut report = PurgeReport::default();
        for chunk in expired {
            delete_chunk(&mut conn, blobs, &chunk)?;
            report.chunks_deleted += 1;
        }
        Ok(report)
    }

    pub fn reset_local_sync_state(&mut self) -> Result<ResyncReport, StoreError> {
        self.conn()?.immediate_transaction(|conn| {
            let events = diesel::update(
                usage_events::table.filter(usage_events::machine_id.eq(&self.local_machine_id)),
            )
            .set(usage_events::synced_at.eq(None::<i64>))
            .execute(conn)?;
            let chunks = diesel::update(
                trace_chunks::table.filter(trace_chunks::machine_id.eq(&self.local_machine_id)),
            )
            .set(trace_chunks::synced_at_us.eq(None::<i64>))
            .execute(conn)?;
            diesel::sql_query(
                "UPDATE trace_titles SET pending=1 WHERE machine_id=? AND revision>0",
            )
            .bind::<diesel::sql_types::Text, _>(&self.local_machine_id)
            .execute(conn)?;
            diesel::sql_query("UPDATE plan_usage SET pending=1 WHERE pending=2").execute(conn)?;
            Ok(ResyncReport {
                events_reset: u64::try_from(events).unwrap_or(u64::MAX),
                chunks_reset: u64::try_from(chunks).unwrap_or(u64::MAX),
            })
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
            &[(chunk.clone(), b"data".to_vec())],
        )?;
        let rows = store.list_trace_chunks(None)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].blob_key, key);
        assert_eq!(rows[0].sha256, chunk.sha256);
        assert_eq!(store.get_trace_cursor("log")?, Some(next.clone()));

        let conflict = [(chunk, b"oops".to_vec())];
        assert!(matches!(
            store.commit_trace_capture(Some(&cursor), &cursor, &next, &blobs, &conflict),
            Err(StoreError::Other(_))
        ));
        assert_eq!(store.get_trace_cursor("log")?, Some(next.clone()));
        // A lagging cursor cannot authorize replacing an existing row.
        store.put_trace_cursor(&cursor)?;
        assert!(matches!(
            store.commit_trace_capture(Some(&cursor), &cursor, &next, &blobs, &conflict),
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
