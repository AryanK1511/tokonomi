use crate::reader::ReadResult;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::Tool;
use tokonomi_store::SourceCursor;

use crate::sources::pi;

fn payload(row: &rusqlite::Row<'_>) -> Option<Value> {
    if let Ok(s) = row.get_ref(1).ok()?.as_bytes() {
        return serde_json::from_slice(s).ok();
    }
    let len = usize::try_from(row.get::<_, i64>(3).ok()?).ok()?;
    if len > 16 * 1024 * 1024 {
        return None;
    }
    let data = zstd::bulk::decompress(row.get_ref(2).ok()?.as_blob().ok()?, len).ok()?;
    if data.len() != len {
        return None;
    }
    serde_json::from_slice(&data).ok()
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    if crate::reader::jsonl(&crate::history::original(path)) {
        return pi::read(tool, path, saved);
    }
    crate::reader::database(path, saved, |db| {
        let blob = if db
            .prepare("SELECT event_zstd,event_utf8_bytes FROM transcript_events LIMIT 0")
            .is_ok()
        {
            "event_zstd,event_utf8_bytes"
        } else {
            "NULL,NULL"
        };
        let mut query = db.prepare(&format!(
            "SELECT session_id,event_json,{blob} FROM transcript_events ORDER BY session_id,seq"
        ))?;
        let mut rows = query.query([])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            if let (Ok(id), Some(v)) = (row.get::<_, String>(0), payload(row)) {
                events.extend(pi::message(tool, &id, &v));
            }
        }
        Ok(events)
    })
}
