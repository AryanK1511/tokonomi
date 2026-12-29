use super::parser::{CodexCheckpoint, parse_with_limits};
use crate::reader::{Batch, ReadResult, tail};
use std::path::Path;
use tokonomi_core::model::Tool;
use tokonomi_store::SourceCursor;

pub(crate) fn needs_limits(cursor: &SourceCursor) -> bool {
    cursor
        .checkpoint_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<CodexCheckpoint>(s).ok())
        .is_some_and(|c| !c.limits_scanned)
}

pub(crate) fn read(_: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    // Read pre-upgrade history once. Keep the token cursor so old events aren't re-enqueued.
    let mut limits = Vec::new();
    let backfill = saved.is_some_and(needs_limits);
    if backfill && let Some((_, bytes)) = tail(path, None)? {
        parse_with_limits(&bytes, 0, CodexCheckpoint::default(), &mut limits);
    }
    let Some((mut cursor, bytes)) = tail(path, saved)? else {
        if let Some(saved) = saved.filter(|_| backfill) {
            let mut cursor = saved.clone();
            let mut checkpoint: CodexCheckpoint =
                serde_json::from_str(cursor.checkpoint_json.as_deref().unwrap_or(""))?;
            checkpoint.limits_scanned = true;
            cursor.checkpoint_json = Some(serde_json::to_string(&checkpoint)?);
            return Ok(Some(Batch {
                cursor,
                limits,
                ..Default::default()
            }));
        }
        return Ok(None);
    };
    let checkpoint = cursor
        .checkpoint_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let parsed = parse_with_limits(&bytes, 0, checkpoint, &mut limits);
    cursor.byte_offset = cursor.byte_offset.saturating_add(parsed.next_offset);
    cursor.checkpoint_json = Some(serde_json::to_string(&parsed.checkpoint)?);
    Ok(Some(Batch {
        limits,
        events: parsed.events,
        warnings: parsed.warnings,
        cursor,
    }))
}
