use crate::reader::ReadResult;
use crate::sources::usage::*;
use jiff::Timestamp;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn from_row(tool: Tool, row: &rusqlite::Row<'_>) -> Option<UsageEvent> {
    let key = row.get::<_, i64>(0).ok()?.to_string();
    let session = row.get::<_, String>(1).ok()?;
    let stamp = row.get::<_, i64>(2).ok()?;
    if stamp <= 0 {
        return None;
    }
    let model = row.get::<_, String>(3).ok()?;
    let n = |i: usize| u64::try_from(row.get::<_, i64>(i).ok()?).ok();
    let (read, write) = (n(6)?, n(7)?);
    let input = net_input(n(4)?, read, write)?;
    let mut event = measured(
        tool,
        &session,
        &key,
        &model,
        Timestamp::from_second(stamp).ok()?,
        tokens(input, n(5)?, read, write, 0),
    )?;
    event.provider = row
        .get::<_, Option<String>>(8)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());
    Some(event)
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::database(path, saved, |db| {
        let fields = crate::reader::columns(db, "usage_ledger")?;
        let optional = |name: &str| {
            if fields.contains(name) {
                format!("coalesce({name},0)")
            } else {
                "0".to_owned()
            }
        };
        let read = optional("cache_read_tokens");
        let write = optional("cache_write_tokens");
        let provider = if fields.contains("provider_name") {
            "provider_name"
        } else {
            "NULL"
        };
        let filter = if fields.contains("cost_source") {
            "AND coalesce(cost_source,'')!='carried_forward'"
        } else {
            ""
        };
        let sql = format!(
            "SELECT id, session_id, created_timestamp, model, input_tokens, output_tokens,
                    {read}, {write}, {provider}
             FROM usage_ledger WHERE model IS NOT NULL {filter} ORDER BY id"
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.extend(from_row(tool, row));
        }
        Ok(events)
    })
}
