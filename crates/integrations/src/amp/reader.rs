use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn event(tool: Tool, session: &str, v: &Value) -> Option<UsageEvent> {
    if v["role"] != "assistant" {
        return None;
    }
    let usage = &v["usage"];
    let counts = tokens(
        count(&usage["inputTokens"])?,
        count(&usage["outputTokens"])?,
        optional(&usage["cacheReadInputTokens"])?,
        optional(&usage["cacheCreationInputTokens"])?,
        0,
    );
    let key = text(&v["messageId"])
        .map(str::to_owned)
        .or_else(|| count(&v["messageId"]).map(|i| i.to_string()))?;
    measured(
        tool,
        session,
        &key,
        text(&usage["model"])?,
        time_iso(&usage["timestamp"])?,
        counts,
    )
}
pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::snapshot(path, saved, |v| {
        let id = text(&v["id"])?;
        Some(
            v["messages"]
                .as_array()?
                .iter()
                .filter_map(|m| event(tool, id, m))
                .collect(),
        )
    })
}
