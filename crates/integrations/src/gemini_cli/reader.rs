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
    parent: Option<String>,
    subagent: bool,
}

impl Session {
    fn header(v: &Value) -> Option<Self> {
        let parent = text(&v["parentSessionId"]).map(str::to_owned);
        Some(Self {
            id: text(&v["sessionId"])?.into(),
            subagent: parent.is_some() || v["kind"] == "subagent",
            parent,
        })
    }
    fn message(&self, tool: Tool, v: &Value) -> Option<UsageEvent> {
        if v["type"] != "gemini" {
            return None;
        }
        let u = &v["tokens"];
        let read = optional(&u["cached"])?;
        let input = count(&u["input"])?
            .checked_sub(read)?
            .checked_add(optional(&u["tool"])?)?;
        let counts = tokens(
            input,
            count(&u["output"])?,
            read,
            0,
            optional(&u["thoughts"])?,
        );
        let mut event = measured(
            tool,
            &self.id,
            text(&v["id"])?,
            text(&v["model"])?,
            time_iso(&v["timestamp"])?,
            counts,
        )?;
        event.is_subagent = self.subagent;
        event.parent_session_id = self.parent.clone();
        if self.subagent {
            event.subagent_id = Some(self.id.clone());
        }
        Some(event)
    }
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    if crate::history::original(path)
        .extension()
        .is_some_and(|e| e == "json")
    {
        return crate::reader::snapshot(path, saved, |v| {
            let session = Session::header(v)?;
            Some(
                v["messages"]
                    .as_array()?
                    .iter()
                    .filter_map(|m| session.message(tool, m))
                    .collect(),
            )
        });
    }
    crate::reader::json_lines(path, saved, |session: &mut Session, v, _, events| {
        if let Some(header) = Session::header(v) {
            *session = header;
        }
        events.extend(session.message(tool, v));
    })
}
