use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::Tool;
use tokonomi_core::trace::compute_source_hash;

use super::connection::TokonomiStore;
use crate::error::StoreError;
use tokonomi_core::num::{to_i64, to_u64};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub checkpoint_json: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
    pub next_seq: u64,
    pub source_hash: String,
}

pub fn effective_trace_cursor(
    tool: Tool,
    source_path: &str,
    saved: Option<&TraceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
    now_us: i64,
) -> TraceCursor {
    if let Some(prev) = saved {
        let replaced = prev.file_id.as_deref() != current_file_id;
        if !replaced && current_size >= prev.byte_offset {
            return prev.clone();
        }
    }
    TraceCursor {
        source_path: source_path.to_owned(),
        file_id: current_file_id.map(str::to_owned),
        byte_offset: 0,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 0,
        source_hash: compute_source_hash(tool, source_path, current_file_id, now_us),
    }
}

pub fn effective_jsonl_cursor(
    source_path: &str,
    saved: Option<&SourceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
) -> SourceCursor {
    let Some(prev) = saved else {
        return SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        };
    };

    let file_id_changed = match (prev.file_id.as_deref(), current_file_id) {
        (Some(old), Some(cur)) => old != cur,
        _ => false,
    };
    let shrunk = current_size < prev.byte_offset;

    if file_id_changed || shrunk {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        }
    } else {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id
                .map(str::to_owned)
                .or_else(|| prev.file_id.clone()),
            byte_offset: prev.byte_offset,
            last_row_idx: prev.last_row_idx,
            checkpoint_json: prev.checkpoint_json.clone(),
        }
    }
}

fn row_to_trace_cursor(row: &Row<'_>) -> rusqlite::Result<TraceCursor> {
    Ok(TraceCursor {
        source_path: row.get(0)?,
        file_id: row.get(1)?,
        byte_offset: to_u64(row.get(2)?),
        last_row_idx: row.get(3)?,
        last_meta_idx: row.get(4)?,
        next_seq: to_u64(row.get(5)?),
        source_hash: row.get(6)?,
    })
}

impl TokonomiStore {
    pub(super) fn upsert_trace_cursor(
        conn: &Connection,
        cursor: &TraceCursor,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO trace_cursors (source_path, file_id, byte_offset, last_row_idx,
                last_meta_idx, next_seq, source_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (source_path) DO UPDATE SET file_id = excluded.file_id,
                byte_offset = excluded.byte_offset, last_row_idx = excluded.last_row_idx,
                last_meta_idx = excluded.last_meta_idx, next_seq = excluded.next_seq,
                source_hash = excluded.source_hash",
            params![
                cursor.source_path,
                cursor.file_id,
                to_i64(cursor.byte_offset),
                cursor.last_row_idx,
                cursor.last_meta_idx,
                to_i64(cursor.next_seq),
                cursor.source_hash,
            ],
        )?;
        Ok(())
    }

    pub fn get_source_cursor(&self, source_path: &str) -> Result<Option<SourceCursor>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT source_path, file_id, byte_offset, last_row_idx, checkpoint_json
                 FROM source_cursors WHERE source_path = ?1",
                [source_path],
                |r| {
                    Ok(SourceCursor {
                        source_path: r.get(0)?,
                        file_id: r.get(1)?,
                        byte_offset: to_u64(r.get(2)?),
                        last_row_idx: r.get(3)?,
                        checkpoint_json: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn get_trace_cursor(&self, source_path: &str) -> Result<Option<TraceCursor>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT source_path, file_id, byte_offset, last_row_idx, last_meta_idx, next_seq,
                    source_hash
                 FROM trace_cursors WHERE source_path = ?1",
                [source_path],
                row_to_trace_cursor,
            )
            .optional()?)
    }

    pub fn put_trace_cursor(&mut self, cursor: &TraceCursor) -> Result<(), StoreError> {
        Self::upsert_trace_cursor(&self.conn, cursor)?;
        Ok(())
    }
}
