use rusqlite::{Connection, OptionalExtension, Row, params};

use super::connection::TokonomiStore;
use super::schema::{to_i64, to_u64};
use crate::error::StoreError;
use crate::store::{SourceCursor, TraceCursor};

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
