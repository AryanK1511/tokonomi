use super::parser::{ClaudeParseContext, is_claude_subagent_path, parse_claude_tail};
use crate::reader::{Batch, ReadResult, tail};
use std::path::Path;
use tokonomi_core::model::Tool;
use tokonomi_store::SourceCursor;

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

pub(crate) fn read(_: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    let Some((mut cursor, bytes)) = tail(path, saved)? else {
        return Ok(None);
    };
    let context = claude_context_for_path(&crate::history::original(path));
    let mut parsed = parse_claude_tail(&bytes, cursor.byte_offset, &context);
    if context.path_is_subagent {
        for event in &mut parsed.events {
            if event.session_id != context.fallback_session_id {
                event.parent_session_id = Some(context.fallback_session_id.clone());
            }
        }
    }
    cursor.checkpoint_json = Some(r#"{"identity_version":2}"#.into());
    cursor.byte_offset = parsed.next_offset;
    Ok(Some(Batch {
        limits: Vec::new(),
        events: parsed.events,
        warnings: parsed.warnings,
        cursor,
    }))
}
