use std::path::Path;

use tokonomi_core::parsers::claude::{
    ClaudeParseContext, is_claude_subagent_path, parse_claude_tail,
};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::SourceCursor;

use super::{ScanStats, Scanner, read_jsonl_tail};

fn claude_context_for_path(path: &Path) -> ClaudeParseContext {
    let path_is_subagent = is_claude_subagent_path(path);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned();
    let fallback_session_id = if path_is_subagent {
        path.parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| stem.clone())
    } else {
        stem.clone()
    };
    let fallback_subagent_id = if path_is_subagent { Some(stem) } else { None };
    ClaudeParseContext {
        path_is_subagent,
        fallback_session_id,
        fallback_subagent_id,
    }
}

pub(super) fn scan_claude_file(sc: &mut Scanner<'_>, path: &Path) -> Result<ScanStats, StoreError> {
    let Some((cursor, bytes)) = read_jsonl_tail(sc.store, path)? else {
        return Ok(ScanStats::default());
    };
    let ctx = claude_context_for_path(path);
    let parsed = parse_claude_tail(&bytes, cursor.byte_offset, &ctx);
    let updated_cursor = SourceCursor {
        byte_offset: parsed.next_offset,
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
