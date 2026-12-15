use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use crate::reader::Batch;
use std::collections::BTreeMap;
use tokonomi_core::model::sha256_hex;
use tokonomi_store::effective_jsonl_cursor;

fn inference(
    tool: Tool,
    v: &Value,
    models: &mut BTreeMap<(String, u64), String>,
) -> Option<UsageEvent> {
    let sid = text(&v["sid"])?;
    let pid = count(&v["pid"])?;
    let id = (sid.to_owned(), pid);
    let ctx = &v["ctx"];
    if let Some(model) = text(&ctx["model"]) {
        models.insert(id.clone(), model.to_string());
    }
    if v["msg"] != "shell.turn.inference_done" {
        return None;
    }
    let model = models.get(&id)?;
    let at = time_iso(&v["ts"])?;
    let step = count(&ctx["loop_index"])?;
    let read = optional(&ctx["cached_prompt_tokens"])?;
    let reason = optional(&ctx["reasoning_tokens"])?;
    let input = count(&ctx["prompt_tokens"])?.checked_sub(read)?;
    let output = count(&ctx["completion_tokens"])?.checked_sub(reason)?;
    measured(
        tool,
        sid,
        &format!("{at}:{pid}:{step}"),
        model,
        at,
        tokens(input, output, read, 0, reason),
    )
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    // The bounded unified log trims its beginning in place, even when its size is unchanged.
    let bytes = crate::history::read(path)?;
    let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
    let id = tokonomi_core::fs::file_identity(&path.metadata()?);
    let mut cursor = effective_jsonl_cursor(&path.to_string_lossy(), None, id.as_deref(), 0);
    cursor.byte_offset = u64::try_from(end).unwrap_or(u64::MAX);
    cursor.checkpoint_json = Some(sha256_hex(&bytes[..end]));
    if Some(&cursor) == saved {
        return Ok(None);
    }
    let mut models = BTreeMap::new();
    let events = bytes[..end]
        .split(|b| *b == b'\n')
        .filter_map(|line| inference(tool, &serde_json::from_slice(line).ok()?, &mut models))
        .collect();
    Ok(Some(Batch {
        cursor,
        events,
        ..Default::default()
    }))
}
