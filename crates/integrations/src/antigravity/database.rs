use std::path::Path;
use std::time::Duration;

use super::parser::{
    AntigravityRowContext, decode_step_timestamp, extract_step_indices, parse_gen_metadata_blob,
};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use tokonomi_core::model::{ParseWarning, UsageEvent};

use crate::reader::{columns, source_error, table_exists};
use tokonomi_core::trace::{AntigravityExport, export_antigravity_rows};
use tokonomi_store::StoreError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AntigravityScanResult {
    pub events: Vec<UsageEvent>,
    pub warnings: Vec<ParseWarning>,
    pub next_row_idx: i64,
}

pub(super) fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    conn.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(conn)
}

fn trace_rows(
    conn: &Connection,
    table: &str,
    after: Option<i64>,
) -> rusqlite::Result<Vec<(i64, Vec<u8>)>> {
    let fields = columns(conn, table)?;
    let column = if fields.contains("data") {
        "data"
    } else if table == "steps" && fields.contains("metadata") {
        "metadata"
    } else {
        return Ok(Vec::new());
    };
    // Keep one trace line per index even when a SQLite value is text or NULL.
    conn.prepare(&format!(
        "SELECT idx, coalesce(CAST({column} AS BLOB), x'') FROM {table} WHERE idx > ?1 ORDER BY idx"
    ))?
    .query_map([after.unwrap_or(i64::MIN)], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

pub fn read_antigravity_trace_db(
    path: &Path,
    last_row_idx: Option<i64>,
    last_meta_idx: Option<i64>,
) -> Result<AntigravityExport, StoreError> {
    let mut conn = open_readonly(path).map_err(source_error)?;
    let tx = conn.transaction().map_err(source_error)?;
    let steps = trace_rows(&tx, "steps", last_row_idx).map_err(source_error)?;
    let meta = trace_rows(&tx, "gen_metadata", last_meta_idx).map_err(source_error)?;
    drop(tx);
    Ok(export_antigravity_rows(
        &steps,
        &meta,
        last_row_idx,
        last_meta_idx,
    ))
}

fn parse_summary_timestamp(raw: &str) -> Option<Timestamp> {
    if let Ok(ts) = raw.parse::<Timestamp>() {
        return Some(ts);
    }
    let naive = DateTime::strptime("%Y-%m-%d %H:%M:%S%.f", raw).ok()?;
    TimeZone::UTC.to_timestamp(naive).ok()
}

struct SummaryMeta {
    is_subagent: bool,
    parent_id: Option<String>,
    timestamp: Option<Timestamp>,
}

fn read_summary_meta(summaries_db_path: &Path, conversation_id: &str) -> Option<SummaryMeta> {
    if !summaries_db_path.is_file() {
        return None;
    }
    let conn = open_readonly(summaries_db_path).ok()?;
    if !table_exists(&conn, "conversation_summaries").ok()? {
        return None;
    }
    let row: Option<(Option<String>, Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT last_modified_time, parent_conversation_id, nesting_depth
             FROM conversation_summaries
             WHERE conversation_id = ?1",
            params![conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()?;
    let (last_modified, parent_id, nesting_depth) = row?;
    let is_subagent =
        parent_id.as_deref().is_some_and(|p| !p.is_empty()) || nesting_depth.unwrap_or(0) > 0;
    let timestamp = last_modified.as_deref().and_then(parse_summary_timestamp);
    Some(SummaryMeta {
        is_subagent,
        parent_id,
        timestamp,
    })
}

pub fn read_antigravity_conversation_db(
    db_path: &Path,
    summaries_db_path: Option<&Path>,
    last_processed_idx: Option<i64>,
) -> Result<AntigravityScanResult, StoreError> {
    read_conversation(db_path, summaries_db_path, last_processed_idx).map_err(source_error)
}

fn read_conversation(
    db_path: &Path,
    summaries_db_path: Option<&Path>,
    last_processed_idx: Option<i64>,
) -> rusqlite::Result<AntigravityScanResult> {
    let fallback_session_id = db_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned();

    let file_mtime = std::fs::metadata(db_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| Timestamp::try_from(t).ok())
        .unwrap_or(Timestamp::UNIX_EPOCH);

    let summary_meta = summaries_db_path.and_then(|p| read_summary_meta(p, &fallback_session_id));
    let summary_is_subagent = summary_meta.as_ref().is_some_and(|m| m.is_subagent);
    let summary_parent_id = summary_meta.as_ref().and_then(|m| m.parent_id.clone());
    let fallback_timestamp = summary_meta.and_then(|m| m.timestamp).unwrap_or(file_mtime);

    let conn = open_readonly(db_path)?;
    let mut highest_idx = last_processed_idx.unwrap_or(-1);

    if !table_exists(&conn, "gen_metadata")? {
        return Ok(AntigravityScanResult {
            events: Vec::new(),
            warnings: Vec::new(),
            next_row_idx: highest_idx,
        });
    }

    let mut step_stmt =
        if columns(&conn, "steps")?.contains("metadata") {
            Some(conn.prepare(
                "SELECT metadata FROM steps WHERE idx = ?1 AND typeof(metadata) = 'blob'",
            )?)
        } else {
            None
        };

    let mut stmt = conn.prepare(if last_processed_idx.is_some() {
        "SELECT idx, data FROM gen_metadata WHERE idx > ?1 ORDER BY idx ASC"
    } else {
        "SELECT idx, data FROM gen_metadata ORDER BY idx ASC"
    })?;
    let mut rows = stmt.query(rusqlite::params_from_iter(last_processed_idx))?;
    let mut events = Vec::new();
    let mut warnings = Vec::new();

    while let Some(row) = rows.next()? {
        let row_idx = row.get(0)?;
        highest_idx = highest_idx.max(row_idx);
        let Ok(blob) = row.get_ref(1)?.as_blob() else {
            warnings.push(ParseWarning {
                line: None,
                message: format!("antigravity gen_metadata row {row_idx}: missing protobuf blob"),
            });
            continue;
        };
        let step_indices = match extract_step_indices(blob) {
            Ok(indices) => indices,
            Err(warning) => {
                warnings.push(warning);
                continue;
            }
        };

        let mut resolved_timestamp: Option<Timestamp> = None;
        if let Some(ref mut stmt) = step_stmt {
            for step_idx in step_indices {
                let step_blob: Option<Vec<u8>> =
                    stmt.query_row(params![step_idx], |r| r.get(0)).optional()?;
                if let Some(step_blob) = step_blob
                    && let Some(ts) = decode_step_timestamp(&step_blob)
                {
                    resolved_timestamp = Some(match resolved_timestamp {
                        Some(cur) => cur.max(ts),
                        None => ts,
                    });
                }
            }
        }

        let ctx = AntigravityRowContext {
            row_idx,
            fallback_session_id: fallback_session_id.clone(),
            summary_is_subagent,
            summary_parent_id: summary_parent_id.clone(),
            fallback_timestamp,
        };

        match parse_gen_metadata_blob(blob, resolved_timestamp, &ctx) {
            Ok(Some(event)) => events.push(event),
            Ok(None) => {}
            Err(warning) => warnings.push(warning),
        }
    }

    Ok(AntigravityScanResult {
        events,
        warnings,
        next_row_idx: highest_idx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-AG-3 R-STOR-14
    #[test]
    fn missing_or_null_step_metadata_falls_back_to_file_time()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        for column in ["data", "metadata"] {
            let path = dir.path().join(format!("{column}.db"));
            Connection::open(&path)?.execute_batch(&format!(
                "CREATE TABLE steps(idx INTEGER PRIMARY KEY, {column} BLOB);
                 INSERT INTO steps VALUES (1, NULL);
                 CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY, data BLOB);
                 INSERT INTO gen_metadata VALUES (2, x'1201010A0422021001');"
            ))?;
            let time = Timestamp::try_from(path.metadata()?.modified()?)?;
            let scan = read_antigravity_conversation_db(&path, None, None)?;
            assert_eq!(scan.events.len(), 1);
            assert_eq!(scan.events[0].timestamp, time);
            let trace = read_antigravity_trace_db(&path, None, None)?;
            assert_eq!(trace.last_row_idx, Some(1));
            assert_eq!(trace.last_meta_idx, Some(2));
        }
        Ok(())
    }

    // Covers: R-AG-4 R-AG-5 R-STOR-14 R-STOR-15
    #[test]
    fn malformed_metadata_rows_do_not_block_usage_or_trace_cursors()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("conversation.db");
        Connection::open(&path)?.execute_batch(
            "CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY, data BLOB);
             INSERT INTO gen_metadata VALUES (1, NULL), (2, x'0A0422021001'), (3, 'invalid');",
        )?;
        let scan = read_antigravity_conversation_db(&path, None, None)?;
        assert_eq!(scan.events.len(), 1);
        assert_eq!(scan.warnings.len(), 2);
        assert_eq!(scan.next_row_idx, 3);
        let tail = read_antigravity_conversation_db(&path, None, Some(scan.next_row_idx))?;
        assert!(tail.events.is_empty() && tail.warnings.is_empty());
        let trace = read_antigravity_trace_db(&path, None, None)?;
        assert_eq!(trace.last_meta_idx, Some(3));
        assert_eq!(std::str::from_utf8(&trace.bytes)?.lines().count(), 3);
        Ok(())
    }

    #[test]
    fn parse_summary_timestamp_accepts_rfc3339_and_naive_utc() {
        let expected = Timestamp::from_second(1_767_323_045).ok();
        assert_eq!(parse_summary_timestamp("2026-01-02T03:04:05Z"), expected);
        assert_eq!(parse_summary_timestamp("2026-01-02 03:04:05"), expected);
        assert_eq!(
            parse_summary_timestamp("2026-01-02 03:04:05.5"),
            Timestamp::new(1_767_323_045, 500_000_000).ok()
        );
        assert_eq!(parse_summary_timestamp("not a time"), None);
    }
}
