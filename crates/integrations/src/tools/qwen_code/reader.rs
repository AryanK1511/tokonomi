use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn event(tool: Tool, v: &Value) -> Option<UsageEvent> {
    if v["schemaVersion"] != 1 {
        return None;
    }
    let read = optional(&v["cachedTokens"])?;
    let input = count(&v["inputTokens"])?.checked_sub(read)?;
    let thoughts = optional(&v["thoughtsTokens"])?;
    let output = count(&v["outputTokens"])?;
    let output = match v["authType"].as_str() {
        Some("openai" | "openai-responses" | "qwen-oauth" | "qwen-subscription") => {
            output.checked_sub(thoughts)?
        }
        _ => output,
    };
    let buckets = tokens(input, output, read, 0, thoughts);
    if let Some(total) = count(&v["totalTokens"])
        && total != buckets.total()
    {
        return None;
    }
    measured(
        tool,
        text(&v["sessionId"])?,
        text(&v["id"])?,
        text(&v["model"])?,
        time_iso(&v["timestamp"])?,
        buckets,
    )
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::json_lines(path, saved, |_: &mut (), v, _, events| {
        events.extend(event(tool, v))
    })
}
