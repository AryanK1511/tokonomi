use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

#[derive(Default, Serialize, Deserialize)]
struct Session {
    id: String,
    cwd: Option<String>,
}

pub(crate) fn message(tool: Tool, session: &str, v: &Value) -> Option<UsageEvent> {
    if v["type"] != "message" {
        return None;
    }
    let m = &v["message"];
    if m["role"] != "assistant"
        || m["api"] == "openclaw-transcript"
        || m["model"] == "delivery-mirror"
        || m["model"] == "gateway-injected"
    {
        return None;
    }
    let usage = &m["usage"];
    let reason = optional(&usage["reasoningTokens"])?;
    let output = count(&usage["output"])?.checked_sub(reason)?;
    let buckets = tokens(
        count(&usage["input"])?,
        output,
        optional(&usage["cacheRead"])?,
        optional(&usage["cacheWrite"])?,
        reason,
    );
    let at = time_ms(&m["timestamp"]).or_else(|| time_iso(&v["timestamp"]))?;
    let mut event = measured(
        tool,
        session,
        text(&v["id"])?,
        text(&m["model"])?,
        at,
        buckets,
    )?;
    event.provider = text(&m["provider"]).map(str::to_owned);
    event.response_hash =
        text(&m["responseId"]).map(|s| tokonomi_core::model::sha256_hex(s.as_bytes()));
    Some(event)
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::json_lines(path, saved, |session: &mut Session, v, _, events| {
        if v["type"] == "session" {
            session.id = text(&v["id"]).unwrap_or_default().into();
            session.cwd = text(&v["cwd"]).map(str::to_owned);
        } else if let Some(mut event) = message(tool, &session.id, v) {
            event.project = session.cwd.clone();
            events.push(event);
        }
    })
}
