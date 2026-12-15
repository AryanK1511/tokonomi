use crate::reader::{ReadResult, table_exists};
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use rusqlite::Connection;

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
) -> rusqlite::Result<()> {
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
            let session_field = |index: usize| -> rusqlite::Result<Option<String>> {
                Ok(row
                    .get_ref(index)?
                    .as_str()
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned))
            };
            if event.project.is_none() {
                event.project = session_field(3)?;
            }
            event.parent_session_id = session_field(4)?;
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
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(events)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-INT-7 R-DISC-2
    #[test]
    fn malformed_session_fields_do_not_abort_the_message_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE session(id TEXT, directory TEXT, parent_id TEXT);
             INSERT INTO session VALUES ('bad', x'ff', CAST(x'ff' AS TEXT)), ('good', '/work', 'parent');
             CREATE TABLE message(id TEXT, session_id TEXT, data TEXT);",
        )?;
        db.execute(
            "INSERT INTO message SELECT id, id, ?1 FROM session",
            [r#"{"role":"assistant","modelID":"m","time":{"created":1767225601000},"tokens":{"input":1,"output":2}}"#],
        )?;
        let tool = "opencode".parse()?;
        let mut events = Vec::new();
        collect(tool, &db, "message", false, &mut events)?;
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].project, None);
        assert_eq!(events[0].parent_session_id, None);
        assert_eq!(events[1].project.as_deref(), Some("/work"));
        assert_eq!(events[1].parent_session_id.as_deref(), Some("parent"));
        assert!(collect(tool, &db, "missing", false, &mut events).is_err());
        Ok(())
    }
}
