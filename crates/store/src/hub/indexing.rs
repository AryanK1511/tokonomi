use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::sqlite::SqliteConnection;
use tokonomi_core::model::sha256_hex;
use tokonomi_core::trace::{
    TOOL_OUTPUT_INDEX_BYTES, TraceDocKind, decode_chunk, extract_trace_docs,
};

use super::traces::ChunkRow;
use super::{HubStore, parse_tool};
use crate::schema::trace_chunks;
use crate::hub::{ChunkBlobStore, HubStoreError, IndexReport};

fn kind_str(kind: TraceDocKind) -> Result<String, HubStoreError> {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        other => Err(HubStoreError::Database(format!(
            "unexpected kind encoding {other:?}"
        ))),
    }
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    let end = (0..=max.min(s.len()))
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0);
    &s[..end]
}

pub(super) fn delete_chunk_docs(
    conn: &mut SqliteConnection,
    c: &ChunkRow,
) -> Result<(), HubStoreError> {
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

pub(super) fn load_chunk_text(blobs: &dyn ChunkBlobStore, c: &ChunkRow) -> Result<Vec<u8>, String> {
    let bytes = blobs
        .get(&c.blob_key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "blob missing from trace archive".to_owned())?;
    if sha256_hex(&bytes) != c.sha256 {
        return Err("blob fails its sha256 check".to_owned());
    }
    decode_chunk(&bytes).map_err(|e| format!("blob fails to decompress: {e}"))
}

fn index_chunk(
    conn: &mut SqliteConnection,
    blobs: &dyn ChunkBlobStore,
    c: &ChunkRow,
    now_us: i64,
) -> Result<Result<(), String>, HubStoreError> {
    let raw = match load_chunk_text(blobs, c) {
        Ok(raw) => raw,
        Err(reason) => {
            return Ok(Err(format!(
                "skipping trace chunk {}: {reason}",
                c.blob_key
            )));
        }
    };
    let docs = extract_trace_docs(parse_tool(&c.tool)?, &raw);
    conn.immediate_transaction(|conn| {
        delete_chunk_docs(conn, c)?;
        for (ordinal, doc) in docs.iter().enumerate() {
            let text = if doc.kind == TraceDocKind::ToolOutput {
                truncate_utf8(&doc.text, TOOL_OUTPUT_INDEX_BYTES)
            } else {
                &doc.text
            };
            diesel::sql_query(
                "INSERT INTO trace_fts (text, machine_id, tool, session_id, source_hash, seq,
                    doc_ordinal, kind, timestamp_us) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind::<Text, _>(text)
            .bind::<Text, _>(&c.machine_id)
            .bind::<Text, _>(&c.tool)
            .bind::<Text, _>(&c.session_id)
            .bind::<Text, _>(&c.source_hash)
            .bind::<BigInt, _>(c.seq)
            .bind::<BigInt, _>(i64::try_from(ordinal).unwrap_or(i64::MAX))
            .bind::<Text, _>(kind_str(doc.kind)?)
            .bind::<Nullable<BigInt>, _>(doc.timestamp_us)
            .execute(conn)?;
        }
        diesel::update(trace_chunks::table.find((&c.machine_id, &c.tool, &c.source_hash, c.seq)))
            .set(trace_chunks::indexed_at_us.eq(now_us))
            .execute(conn)?;
        Ok::<_, HubStoreError>(())
    })?;
    Ok(Ok(()))
}

impl HubStore {
    fn index_chunks(
        conn: &mut SqliteConnection,
        blobs: &dyn ChunkBlobStore,
        chunks: &[ChunkRow],
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut report = IndexReport::default();
        for chunk in chunks {
            match index_chunk(conn, blobs, chunk, now_us)? {
                Ok(()) => report.indexed += 1,
                Err(warning) => {
                    report.skipped += 1;
                    report.warnings.push(warning);
                }
            }
        }
        Ok(report)
    }

    pub fn index_pending(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        let pending = Self::load_chunks(&mut conn, None, true)?;
        Self::index_chunks(&mut conn, blobs, &pending, now_us)
    }

    pub fn reindex(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        conn.immediate_transaction(|conn| {
            diesel::sql_query("DELETE FROM trace_fts").execute(conn)?;
            diesel::update(trace_chunks::table)
                .set(trace_chunks::indexed_at_us.eq(None::<i64>))
                .execute(conn)?;
            Ok::<_, HubStoreError>(())
        })?;
        let all = Self::load_chunks(&mut conn, None, false)?;
        Self::index_chunks(&mut conn, blobs, &all, now_us)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_never_splits_a_utf8_character() {
        let text = format!("{}é tail", "a".repeat(TOOL_OUTPUT_INDEX_BYTES - 1));
        assert_eq!(
            truncate_utf8(&text, TOOL_OUTPUT_INDEX_BYTES).len(),
            TOOL_OUTPUT_INDEX_BYTES - 1
        );
        assert_eq!(truncate_utf8("short", TOOL_OUTPUT_INDEX_BYTES), "short");
    }
}
