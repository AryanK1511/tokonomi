use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use rusqlite::Connection;
use tokonomi_store::{StoreError, table_exists};

pub(crate) fn accepts(path: &Path, prefix: &str) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.ends_with(".json") {
        return path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| p.ends_with("storage/message"));
    }
    let Some(channel) = name
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(".db"))
    else {
        return false;
    };
    channel.is_empty() || channel.starts_with('-')
}

fn assistant(tool: Tool, session: &str, key: &str, v: &Value, v2: bool) -> Option<UsageEvent> {
    if !v2 && v["role"] != "assistant" {
        return None;
    }
    let u = &v["tokens"];
    let counts = tokens(
        count(&u["input"])?,
        count(&u["output"])?,
        optional(&u["cache"]["read"])?,
        optional(&u["cache"]["write"])?,
        optional(&u["reasoning"])?,
    );
    let model = text(&v["modelID"]).or_else(|| text(&v["model"]["id"]))?;
    let mut event = measured(
        tool,
        session,
        key,
        model,
        time_ms(&v["time"]["created"])?,
        counts,
    )?;
    event.provider =
        provider_id(&v["providerID"]).or_else(|| provider_id(&v["model"]["providerID"]));
    event.billing_method = billing_method(&v["billing_method"]);
    event.plan = plan_id(&v["plan"]);
    event.actual_spend_nanodollars = count(&v["actual_spend_nanodollars"]);
    event.project = text(&v["path"]["cwd"]).map(str::to_owned);
    Some(event)
}

fn collect(
    tool: Tool,
    db: &Connection,
    table: &str,
    v2: bool,
    out: &mut Vec<UsageEvent>,
) -> Result<(), StoreError> {
    let metadata = if v2 && table_exists(db, "session_v2")? {
        "session_v2"
    } else {
        "session"
    };
    let columns = crate::reader::columns(db, metadata)?;
    let join = if columns.contains("id") {
        format!("LEFT JOIN {metadata} s ON s.id=m.session_id")
    } else {
        String::new()
    };
    let directory = if columns.contains("directory") && !join.is_empty() {
        "s.directory"
    } else {
        "NULL"
    };
    let parent = if columns.contains("parent_id") && !join.is_empty() {
        "s.parent_id"
    } else {
        "NULL"
    };
    let predicate = if v2 { "WHERE m.type='assistant'" } else { "" };
    let sql = format!(
        "SELECT m.id, m.session_id, m.data, {directory}, {parent}
         FROM {table} m {join} {predicate} ORDER BY m.id"
    );
    let mut q = db.prepare(&sql)?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let (Ok(key), Ok(session), Ok(data)) = (
            row.get::<_, String>(0),
            row.get::<_, String>(1),
            row.get_ref(2)?.as_bytes(),
        ) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice(data) else {
            continue;
        };
        if let Some(mut event) = assistant(tool, &session, &key, &v, v2) {
            if event.project.is_none() {
                event.project = row.get(3)?;
            }
            event.parent_session_id = row.get::<_, Option<String>>(4)?.filter(|s| !s.is_empty());
            if event.parent_session_id.is_some() {
                event.is_subagent = true;
                event.subagent_id = Some(session);
            }
            out.push(event);
        }
    }
    Ok(())
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    if path.extension().is_some_and(|e| e == "json") {
        return crate::reader::snapshot(path, saved, |v| {
            let e = assistant(tool, text(&v["sessionID"])?, text(&v["id"])?, v, false);
            Some(e.into_iter().collect())
        });
    }
    crate::reader::database(path, saved, |db| {
        let mut events = Vec::new();
        let mut known = false;
        for (table, v2) in [("message", false), ("session_message", true)] {
            if table_exists(db, table)? {
                known = true;
                collect(tool, db, table, v2, &mut events)?;
            }
        }
        if !known {
            return Err(StoreError::Other("missing message table".into()));
        }
        Ok(events)
    })
}
