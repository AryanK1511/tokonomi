use diesel::prelude::*;
use diesel::sqlite::{Sqlite, SqliteConnection};
use tokonomi_core::model::sha256_hex;
use tokonomi_core::trace::blob_key;

use super::{HubStore, parse_tool, to_i64, to_u64};
use crate::schema::trace_chunks;
use crate::hub::{ChunkBlobStore, ChunkUpload, HubStoreError, PutChunkOutcome, TraceChunkRecord};

#[derive(Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = trace_chunks)]
#[diesel(check_for_backend(Sqlite))]
pub(super) struct ChunkRow {
    pub(super) machine_id: String,
    pub(super) tool: String,
    pub(super) session_id: String,
    pub(super) source_hash: String,
    pub(super) seq: i64,
    pub(super) sha256: String,
    pub(super) blob_key: String,
    pub(super) compressed_bytes: i64,
    pub(super) parser_version: i64,
    pub(super) indexed_at_us: Option<i64>,
}

fn chunk_to_record(r: ChunkRow) -> Result<TraceChunkRecord, HubStoreError> {
    Ok(TraceChunkRecord {
        tool: parse_tool(&r.tool)?,
        machine_id: r.machine_id,
        session_id: r.session_id,
        source_hash: r.source_hash,
        seq: to_u64(r.seq),
        sha256: r.sha256,
        blob_key: r.blob_key,
        compressed_bytes: to_u64(r.compressed_bytes),
        parser_version: r.parser_version,
        indexed_at_us: r.indexed_at_us,
    })
}

impl HubStore {
    pub fn put_trace_chunk(
        &self,
        blobs: &dyn ChunkBlobStore,
        upload: &ChunkUpload,
    ) -> Result<PutChunkOutcome, HubStoreError> {
        if sha256_hex(&upload.compressed) != upload.sha256 {
            return Ok(PutChunkOutcome::ChecksumMismatch);
        }
        let tool = upload.tool.as_str();
        let seq = to_i64(upload.seq);
        let mut conn = self.conn()?;
        let existing: Option<String> = trace_chunks::table
            .find((&upload.machine_id, tool, &upload.source_hash, seq))
            .select(trace_chunks::sha256)
            .first(&mut *conn)
            .optional()?;
        if let Some(sha) = existing {
            return Ok(if sha == upload.sha256 {
                PutChunkOutcome::AlreadyStored
            } else {
                PutChunkOutcome::Conflict
            });
        }
        let key = blob_key(
            &upload.machine_id,
            upload.tool,
            &upload.source_hash,
            upload.seq,
        );
        match blobs.put(&key, &upload.compressed) {
            Err(crate::hub::BlobError::AlreadyExists(_)) => return Ok(PutChunkOutcome::Conflict),
            other => other?,
        }
        diesel::insert_into(trace_chunks::table)
            .values(&ChunkRow {
                machine_id: upload.machine_id.clone(),
                tool: tool.to_owned(),
                session_id: upload.session_id.clone(),
                source_hash: upload.source_hash.clone(),
                seq,
                sha256: upload.sha256.clone(),
                blob_key: key,
                compressed_bytes: i64::try_from(upload.compressed.len()).unwrap_or(i64::MAX),
                parser_version: upload.parser_version,
                indexed_at_us: None,
            })
            .execute(&mut *conn)?;
        Ok(PutChunkOutcome::Stored)
    }

    pub(super) fn load_chunks(
        conn: &mut SqliteConnection,
        machine_id: Option<&str>,
        only_unindexed: bool,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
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

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<TraceChunkRecord>, HubStoreError> {
        Self::load_chunks(&mut *self.conn()?, machine_id, false)?
            .into_iter()
            .map(chunk_to_record)
            .collect()
    }
}
