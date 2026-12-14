use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

#[derive(Default, Serialize, Deserialize)]
struct Session {
    id: Option<String>,
    cwd: Option<String>,
}

fn record(tool: Tool, session: &mut Session, v: &Value) -> Option<UsageEvent> {
    let data = &v["data"];
    match text(&v["type"])? {
        "session.start" => {
            session.id = text(&data["sessionId"]).map(str::to_owned);
            session.cwd = text(&data["context"]["cwd"]).map(str::to_owned);
            return None;
        }
        "session.usage_record" => {}
        _ => return None,
    }
    let u = &data["usage"];
    let accounting = &u["accounting"];
    let id = text(&accounting["sourceSessionId"]).or(session.id.as_deref())?;
    let key = count(&accounting["sequence"])
        .map(|i| format!("receipt:{i}"))
        .or_else(|| {
            text(&u["apiCallId"])
                .or_else(|| text(&v["id"]))
                .map(str::to_owned)
        })?;
    let read = optional(&u["cacheReadTokens"])?;
    let write = optional(&u["cacheWriteTokens"])?;
    let reason = optional(&u["reasoningTokens"])?;
    let input = net_input(count(&u["inputTokens"])?, read, write)?;
    let output = count(&u["outputTokens"])?.checked_sub(reason)?;
    let mut event = measured(
        tool,
        id,
        &key,
        text(&u["model"])?,
        time_iso(&v["timestamp"])?,
        tokens(input, output, read, write, reason),
    )?;
    event.project = session.cwd.clone();
    Some(event)
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::json_lines(path, saved, |state: &mut Session, v, _, events| {
        events.extend(record(tool, state, v))
    })
}
