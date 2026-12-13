use std::path::Path;

use tokonomi_core::parsers::codex::{CodexCheckpoint, is_codex_archived_path, parse_codex_bytes};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::SourceCursor;

use super::{ScanStats, Scanner, read_jsonl_tail};

pub(super) fn scan_codex_file(sc: &mut Scanner<'_>, path: &Path) -> Result<ScanStats, StoreError> {
    if is_codex_archived_path(path) {
        return Ok(ScanStats::default());
    }

    let Some((cursor, bytes)) = read_jsonl_tail(sc.store, path)? else {
        return Ok(ScanStats::default());
    };
    let checkpoint: CodexCheckpoint = match cursor.checkpoint_json.as_deref() {
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
        None => CodexCheckpoint::default(),
    };

    let parsed = parse_codex_bytes(&bytes, 0, checkpoint);
    let checkpoint_json = Some(serde_json::to_string(&parsed.checkpoint)?);
    let updated_cursor = SourceCursor {
        byte_offset: cursor.byte_offset + parsed.next_offset,
        checkpoint_json,
        ..cursor
    };
    let parsed_count = u64::try_from(parsed.events.len()).unwrap_or(u64::MAX);
    sc.commit(parsed.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: parsed_count,
        warnings: parsed.warnings,
    })
}
