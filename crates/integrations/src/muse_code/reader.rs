use crate::reader::ReadResult;
use crate::sources::usage::*;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

#[derive(Default, Deserialize, Serialize)]
struct Session {
    id: Option<String>,
    project: Option<String>,
    model: Option<String>,
    provider: Option<String>,
}

fn record(
    tool: Tool,
    state: &mut Session,
    entry: &Value,
    parent: Option<&str>,
) -> Option<UsageEvent> {
    let id = text(&entry["stream"]["id"])?;
    if state.id.as_deref() != Some(id) {
        *state = Session {
            id: Some(id.into()),
            ..Default::default()
        };
    }
    let payload = &entry["payload"];
    let inner = &payload["record"];
    match text(&entry["payload_type"])? {
        "runtime.session.metadata"
        | "run.model.configured"
        | "runtime.model_reconfigure.completed" => {
            let config = inner.get("effective").unwrap_or(inner);
            if let Some(cwd) = text(&config["workspace_root"]) {
                state.project = Some(cwd.into());
            }
            state.model = text(&config["model_id"]).map(str::to_owned);
            state.provider = text(&config["provider_id"]).map(str::to_owned);
            return None;
        }
        "runtime.session.route_facts" => {
            if state.project.is_none() {
                state.project = text(&inner["cwd"]).map(str::to_owned);
            }
            return None;
        }
        "runtime.session" => {}
        _ => return None,
    }
    let event = &payload["event"];
    if event["kind"] != "model_completed" {
        return None;
    }
    let model = text(&event["model"]).or(state.model.as_deref())?;
    let u = &event["usage"];
    let read = optional(&u["cached_tokens"])?.max(optional(&u["cache_read_tokens"])?);
    let write = optional(&u["cache_write_tokens"])?;
    let thinking = optional(&u["reasoning_tokens"])?;
    let input = net_input(count(&u["input_tokens"])?, read, write)?;
    let output = count(&u["output_tokens"])?.checked_sub(thinking)?;
    let at = Timestamp::from_microsecond(entry["recorded_at"].as_i64()?).ok()?;
    let key = count(&entry["sequence"])?.to_string();
    let mut usage = measured(
        tool,
        id,
        &key,
        model,
        at,
        tokens(input, output, read, write, thinking),
    )?;
    if state.model.as_deref() == Some(model) {
        usage.provider = state.provider.clone();
    }
    usage.project = state.project.clone();
    usage.parent_session_id = parent.map(str::to_owned);
    usage.is_subagent = parent.is_some();
    if usage.is_subagent {
        usage.subagent_id = Some(id.into());
    }
    Some(usage)
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    let parent = path
        .parent()
        .and_then(Path::parent)
        .filter(|p| p.ends_with("subagent"))
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|s| s.to_str());
    crate::reader::json_lines(path, saved, |state: &mut Session, v, _, events| {
        if let Some(children) = v["children"].as_array() {
            for child in children {
                let raw = &child["record_json"];
                if let Some(s) = raw.as_str() {
                    if let Ok(entry) = serde_json::from_str(s) {
                        events.extend(record(tool, state, &entry, parent));
                    }
                } else {
                    events.extend(record(tool, state, raw, parent));
                }
            }
        } else {
            events.extend(record(tool, state, v, parent));
        }
    })
}
