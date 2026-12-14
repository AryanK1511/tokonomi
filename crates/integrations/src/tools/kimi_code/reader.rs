use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn event(tool: Tool, path: &Path, v: &Value, offset: u64) -> Option<UsageEvent> {
    if v["type"] != "usage.record" || v["usageScope"] != "turn" {
        return None;
    }
    let agent = path.parent()?.file_name()?.to_str()?;
    if text(&v["agentId"])? != agent {
        return None;
    }
    let session = path.parent()?.parent()?.parent()?.file_name()?.to_str()?;
    let u = &v["usage"];
    let counts = tokens(
        optional(&u["inputOther"])?,
        optional(&u["output"])?,
        optional(&u["inputCacheRead"])?,
        optional(&u["inputCacheCreation"])?,
        0,
    );
    let at = time_ms(&v["time"])?;
    let key = text(&v["turnStep"]).map_or_else(
        || format!("{agent}:{at}:{offset}"),
        |s| format!("{agent}:{s}:{at}"),
    );
    let mut e = measured(tool, session, &key, text(&v["model"])?, at, counts)?;
    if agent != "main" {
        e.is_subagent = true;
        e.subagent_id = Some(agent.into());
    }
    Some(e)
}
pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::json_lines(path, saved, |_: &mut (), v, offset, events| {
        events.extend(event(tool, path, v, offset))
    })
}
