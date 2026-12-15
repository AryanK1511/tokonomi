use std::collections::BTreeMap;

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
    ) -> Result<Option<&'static str>, HubStoreError> {
        self.conn()?.immediate_transaction(|conn| {
            // Reading the archive is slow and happens outside the lock. Retention or another
            // indexer may have removed, replaced or indexed this chunk in the meantime.
            let row = trace_chunks::table.find((&c.machine_id, &c.tool, &c.source_hash, c.seq));
            let pending = row
                .filter(trace_chunks::indexed_at_us.is_null())
                .filter(trace_chunks::sha256.eq(&c.sha256));
            let claimed = diesel::update(pending)
                .set(trace_chunks::indexed_at_us.eq(now_us))
                .execute(conn)?;
            if claimed == 0 {
                let current = row
                    .select(trace_chunks::sha256)
                    .first::<String>(conn)
                    .optional()?;
                return Ok(Some(match current {
                    None => "removed during indexing",
                    Some(sha) if sha != c.sha256 => "replaced during indexing",
                    Some(_) => "already indexed by another indexer",
                }));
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

            Ok(None)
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
        let mut skips = BTreeMap::new();
        let mut skip = |reason: String, key: String| {
            report.skipped += 1;
            skips.entry(reason).or_insert((0_u64, key)).0 += 1;
        };
        for chunk in pending {
            let tool = parse_tool(&chunk.tool)?;
            report_status(&chunk.machine_id, tool, StageStatus::Running);
            let raw = match load_chunk_text(blobs, &chunk) {
                Ok(raw) => raw,
                Err(reason) => {
                    report_status(&chunk.machine_id, tool, StageStatus::Error);
                    skip(reason, chunk.blob_key);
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
            if let Some(reason) = result? {
                skip(reason.into(), chunk.blob_key);
            } else {
                report.indexed += 1;
            }
        }
        for (reason, (count, key)) in skips {
            report
                .warnings
                .push(format!("{count} skipped: {reason} (first chunk: {key})"));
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

    // Covers: R-HUB-6, R-STOR-35
    #[test]
    fn skips_are_counted_by_reason() -> Result<(), Box<dyn std::error::Error>> {
        use crate::hub::{ChunkUpload, LocalFsBlobStore};
        use tokonomi_core::{model::Tool, trace::encode_chunk};

        let dir = tempfile::tempdir()?;
        let store = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        let blobs = LocalFsBlobStore::new(dir.path());
        for seq in 0..3 {
            let encoded = encode_chunk(b"{}")?;
            store.put_trace_chunk(
                &blobs,
                &ChunkUpload {
                    machine_id: store.local_machine_id()?,
                    tool: Tool::Codex,
                    session_id: "test".into(),
                    source_hash: "a".repeat(64),
                    seq,
                    sha256: encoded.sha256,
                    compressed: encoded.compressed,
                    parser_version: 1,
                },
            )?;
        }
        let mut chunks = load_chunks(&mut *store.conn()?, None, true)?;
        blobs.delete(&chunks[2].blob_key)?;
        let mut other = None;
        let report = store.index_pending_with(&blobs, 2, |_, _, _| {
            other.get_or_insert_with(|| store.index_pending(&blobs, 1));
        })?;
        assert_eq!(other.ok_or("missing competing pass")??.indexed, 2);
        assert_eq!((report.indexed, report.skipped), (0, 3));
        assert_eq!(report.warnings.len(), 2);
        assert!(report.warnings[0].starts_with("2 skipped: already indexed"));
        assert!(report.warnings[1].starts_with("1 skipped: blob missing"));

        chunks[0].sha256 = "b".repeat(64);
        assert_eq!(
            store.index_chunk(&chunks[0], &[], 3)?,
            Some("replaced during indexing")
        );
        chunks[0].seq = 4;
        assert_eq!(
            store.index_chunk(&chunks[0], &[], 3)?,
            Some("removed during indexing")
        );
        Ok(())
    }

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
