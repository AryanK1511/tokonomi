use crate::schema::{source_cursors, trace_cursors};
use diesel::prelude::*;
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

pub(crate) fn write_source_cursor(
    conn: &mut SqliteConnection,
    cursor: &SourceCursor,
) -> QueryResult<usize> {
    use source_cursors::dsl as sc;
    diesel::replace_into(sc::source_cursors)
        .values((
            sc::source_path.eq(&cursor.source_path),
            sc::file_id.eq(&cursor.file_id),
            sc::byte_offset.eq(to_i64(cursor.byte_offset)),
            sc::last_row_idx.eq(cursor.last_row_idx),
            sc::checkpoint_json.eq(&cursor.checkpoint_json),
        ))
        .execute(conn)
}

pub(crate) fn write_trace_cursor(
    conn: &mut SqliteConnection,
    cursor: &TraceCursor,
) -> QueryResult<usize> {
    use trace_cursors::dsl as tc;
    diesel::replace_into(tc::trace_cursors)
        .values((
            tc::source_path.eq(&cursor.source_path),
            tc::file_id.eq(&cursor.file_id),
            tc::byte_offset.eq(to_i64(cursor.byte_offset)),
            tc::last_row_idx.eq(cursor.last_row_idx),
            tc::last_meta_idx.eq(cursor.last_meta_idx),
            tc::next_seq.eq(to_i64(cursor.next_seq)),
            tc::source_hash.eq(&cursor.source_hash),
        ))
        .execute(conn)
}

pub(crate) fn read_trace_cursor(
    conn: &mut SqliteConnection,
    path: &str,
) -> QueryResult<Option<TraceCursor>> {
    trace_cursors::table
        .find(path)
        .select((
            trace_cursors::source_path,
            trace_cursors::file_id,
            trace_cursors::byte_offset,
            trace_cursors::last_row_idx,
            trace_cursors::last_meta_idx,
            trace_cursors::next_seq,
            trace_cursors::source_hash,
        ))
        .first(conn)
        .optional()
        .map(|r| {
            r.map(
                |(
                    source_path,
                    file_id,
                    offset,
                    last_row_idx,
                    last_meta_idx,
                    next_seq,
                    source_hash,
                )| TraceCursor {
                    source_path,
                    file_id,
                    byte_offset: to_u64(offset),
                    last_row_idx,
                    last_meta_idx,
                    next_seq: to_u64(next_seq),
                    source_hash,
                },
            )
        })
}

impl TokonomiStore {
    pub fn source_paths(&self) -> Result<Vec<String>, StoreError> {
        Ok(source_cursors::table
            .select(source_cursors::source_path)
            .load(&mut *self.conn()?)?)
    }

    pub fn get_source_cursor(&self, source_path: &str) -> Result<Option<SourceCursor>, StoreError> {
        let row = source_cursors::table
            .find(source_path)
            .first(&mut *self.conn()?)
            .optional()?;
        Ok(row.map(
            |(source_path, file_id, offset, last_row_idx, checkpoint_json)| SourceCursor {
                source_path,
                file_id,
                byte_offset: to_u64(offset),
                last_row_idx,
                checkpoint_json,
            },
        ))
    }

    /// Find captures made before path-independent checkpoints existed. The caller
    /// checks the first archived record before adopting a cursor from another path.
    pub fn prior_trace_sources(
        &self,
        tool: Tool,
        session: &str,
    ) -> Result<Vec<(TraceCursor, String)>, StoreError> {
        use crate::schema::trace_chunks as chunks;
        let mut conn = self.conn()?;
        let headers = chunks::table
            .filter(chunks::machine_id.eq(&self.local_machine_id))
            .filter(chunks::tool.eq(tool.as_str()))
            .filter(chunks::session_id.eq(session))
            .filter(chunks::seq.eq(0))
            .select((chunks::source_hash, chunks::blob_key))
            .load::<(String, String)>(&mut *conn)?;
        let mut results = Vec::new();
        for (hash, key) in headers {
            let path = trace_cursors::table
                .filter(trace_cursors::source_hash.eq(hash))
                .filter(trace_cursors::source_path.not_like("trace-history:%"))
                .select(trace_cursors::source_path)
                .first::<String>(&mut *conn)
                .optional()?;
            if let Some(path) = path
                && let Some(cursor) = read_trace_cursor(&mut conn, &path)?
            {
                results.push((cursor, key));
            }
        }
        Ok(results)
    }

    pub fn get_trace_cursor(&self, source_path: &str) -> Result<Option<TraceCursor>, StoreError> {
        Ok(read_trace_cursor(&mut *self.conn()?, source_path)?)
    }

    pub fn put_trace_cursor(&mut self, cursor: &TraceCursor) -> Result<(), StoreError> {
        write_trace_cursor(&mut *self.conn()?, cursor)?;
        Ok(())
    }
}
