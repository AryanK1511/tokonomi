use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use tokonomi_core::model::sha256_hex;
use tokonomi_core::trace::{
    TOOL_OUTPUT_INDEX_BYTES, TraceDoc, TraceDocKind, decode_chunk, extract_trace_docs,
};

use super::{HubStore, parse_tool};
use crate::hub::{ChunkBlobStore, HubStoreError, IndexReport};
use crate::schema::trace_chunks;
use crate::traces::{ChunkRow, load_chunks};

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

impl HubStore {
    fn index_chunk(
        &self,
        c: &ChunkRow,
        docs: &[TraceDoc],
        now_us: i64,
    ) -> Result<bool, HubStoreError> {
        self.conn()?.immediate_transaction(|conn| {
            // Reading the archive is slow and happens outside the lock. Retention or another
            // indexer may have removed, replaced or indexed this chunk in the meantime.
            let pending = trace_chunks::table
                .find((&c.machine_id, &c.tool, &c.source_hash, c.seq))
                .filter(trace_chunks::indexed_at_us.is_null())
                .filter(trace_chunks::sha256.eq(&c.sha256));
            let claimed = diesel::update(pending)
                .set(trace_chunks::indexed_at_us.eq(now_us))
                .execute(conn)?;
            if claimed == 0 {
                return Ok(false);
            }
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

            Ok(true)
        })
    }

    pub fn index_pending(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        self.index_pending_with(blobs, now_us, |_, _, _| {})
    }

    pub fn index_pending_with(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
        mut report_status: impl FnMut(
            &str,
            tokonomi_core::model::Tool,
            tokonomi_core::progress::StageStatus,
        ),
    ) -> Result<IndexReport, HubStoreError> {
        use tokonomi_core::progress::StageStatus;
        let pending = load_chunks(&mut *self.conn()?, None, true)?;
        let mut report = IndexReport::default();
        for chunk in pending {
            let tool = parse_tool(&chunk.tool)?;
            report_status(&chunk.machine_id, tool, StageStatus::Running);
            let raw = match load_chunk_text(blobs, &chunk) {
                Ok(raw) => raw,
                Err(reason) => {
                    report_status(&chunk.machine_id, tool, StageStatus::Error);
                    report.skipped += 1;
                    report
                        .warnings
                        .push(format!("skipping trace chunk {}: {reason}", chunk.blob_key));
                    continue;
                }
            };
            let docs = extract_trace_docs(tool, &raw);
            let result = self.index_chunk(&chunk, &docs, now_us);
            report_status(
                &chunk.machine_id,
                tool,
                if result.is_err() {
                    StageStatus::Error
                } else {
                    StageStatus::Idle
                },
            );
            if result? {
                report.indexed += 1;
            } else {
                report.skipped += 1;
            }
        }
        Ok(report)
    }

    pub fn reindex(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        self.conn()?.immediate_transaction(|conn| {
            diesel::sql_query("DELETE FROM trace_fts").execute(conn)?;
            diesel::update(trace_chunks::table)
                .set(trace_chunks::indexed_at_us.eq(None::<i64>))
                .execute(conn)?;
            Ok::<_, HubStoreError>(())
        })?;
        self.index_pending(blobs, now_us)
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
