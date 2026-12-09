use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use tokonomi_core::model::{ParseWarning, UsageEvent};
use tokonomi_core::parsers::antigravity::{
    AntigravityRowContext, decode_step_timestamp, extract_step_indices, parse_gen_metadata_blob,
};

use crate::error::StoreError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AntigravityScanResult {
    pub events: Vec<UsageEvent>,
    pub warnings: Vec<ParseWarning>,
    pub next_row_idx: i64,
}

fn open_readonly(path: &Path) -> Result<Connection, StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    Ok(conn)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, StoreError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
            params![table],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn parse_summary_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(naive.and_utc());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        return Some(naive.and_utc());
    }
    None
}

struct SummaryMeta {
    is_subagent: bool,
    timestamp: Option<DateTime<Utc>>,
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
        timestamp,
    })
}

pub fn read_antigravity_conversation_db(
    db_path: &Path,
    summaries_db_path: Option<&Path>,
    last_processed_idx: Option<i64>,
) -> Result<AntigravityScanResult, StoreError> {
    let fallback_session_id = db_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned();

    let file_mtime = std::fs::metadata(db_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map_or(DateTime::UNIX_EPOCH, DateTime::<Utc>::from);

    let summary_meta = summaries_db_path.and_then(|p| read_summary_meta(p, &fallback_session_id));
    let summary_is_subagent = summary_meta.as_ref().is_some_and(|m| m.is_subagent);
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

    let has_steps = table_exists(&conn, "steps")?;
    let mut step_stmt = if has_steps {
        Some(conn.prepare("SELECT metadata FROM steps WHERE idx = ?1")?)
    } else {
        None
    };

    let rows: Vec<(i64, Vec<u8>)> = match last_processed_idx {
        Some(last_idx) => {
            let mut stmt =
                conn.prepare("SELECT idx, data FROM gen_metadata WHERE idx > ?1 ORDER BY idx ASC")?;
            let mut collected = Vec::new();
            let iter = stmt.query_map(params![last_idx], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in iter {
                collected.push(row?);
            }
            collected
        }
        None => {
            let mut stmt = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx ASC")?;
            let mut collected = Vec::new();
            let iter = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in iter {
                collected.push(row?);
            }
            collected
        }
    };

    let mut events = Vec::new();
    let mut warnings = Vec::new();

    for (row_idx, blob) in rows {
        if row_idx > highest_idx {
            highest_idx = row_idx;
        }

        let step_indices = match extract_step_indices(&blob) {
            Ok(indices) => indices,
            Err(warning) => {
                warnings.push(warning);
                continue;
            }
        };

        let mut resolved_timestamp: Option<DateTime<Utc>> = None;
        if let Some(ref mut stmt) = step_stmt {
            for step_idx in step_indices {
                let step_blob: Option<Vec<u8>> =
                    stmt.query_row(params![step_idx], |r| r.get(0)).optional()?;
                if let Some(step_blob) = step_blob {
                    if let Some(ts) = decode_step_timestamp(&step_blob) {
                        resolved_timestamp = Some(match resolved_timestamp {
                            Some(cur) => cur.max(ts),
                            None => ts,
                        });
                    }
                }
            }
        }

        let ctx = AntigravityRowContext {
            row_idx,
            fallback_session_id: fallback_session_id.clone(),
            summary_is_subagent,
            fallback_timestamp,
        };

        match parse_gen_metadata_blob(&blob, resolved_timestamp, &ctx) {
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
