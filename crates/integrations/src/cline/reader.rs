use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn message(tool: Tool, session: &str, v: &Value) -> Option<UsageEvent> {
    if v["role"] != "assistant" {
        return None;
    }
    let u = &v["metrics"];
    let read = optional(&u["cacheReadTokens"])?;
    let write = optional(&u["cacheWriteTokens"])?;
    let input = net_input(count(&u["inputTokens"])?, read, write)?;
    let buckets = tokens(input, count(&u["outputTokens"])?, read, write, 0);
    let mut event = measured(
        tool,
        session,
        text(&v["id"])?,
        text(&v["modelInfo"]["id"])?,
        time_ms(&v["ts"])?,
        buckets,
    )?;
    event.provider = text(&v["modelInfo"]["provider"]).map(str::to_owned);
    Some(event)
}
pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    if crate::history::original(path).ends_with("ui_messages.json") {
        return crate::sources::vscode::tasks(tool, path, saved, false);
    }
    crate::reader::snapshot(path, saved, |v| {
        let session = text(&v["sessionId"])?;
        Some(
            v["messages"]
                .as_array()?
                .iter()
                .filter_map(|entry| message(tool, session, entry))
                .collect(),
        )
    })
}
