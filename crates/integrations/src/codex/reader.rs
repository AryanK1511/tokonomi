use super::parser::parse_codex_bytes;
use crate::reader::{Batch, ReadResult, tail};
use std::path::Path;
use tokonomi_core::model::Tool;
use tokonomi_store::SourceCursor;

pub(crate) fn read(_: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    let Some((mut cursor, bytes)) = tail(path, saved)? else {
        return Ok(None);
    };
    let checkpoint = cursor
        .checkpoint_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let parsed = parse_codex_bytes(&bytes, 0, checkpoint);
    cursor.byte_offset = cursor.byte_offset.saturating_add(parsed.next_offset);
    cursor.checkpoint_json = Some(serde_json::to_string(&parsed.checkpoint)?);
    Ok(Some(Batch {
        events: parsed.events,
        warnings: parsed.warnings,
        cursor,
    }))
}
