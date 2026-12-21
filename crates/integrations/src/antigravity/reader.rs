use super::database::{open_readonly, read_conversation};
use crate::reader::{Batch, ReadResult, source_error, table_exists};
use std::path::{Path, PathBuf};
use tokonomi_core::{fs::file_identity, model::Tool};
use tokonomi_store::{SourceCursor, StoreError, effective_jsonl_cursor};

fn find_summaries_db(db_path: &Path) -> Option<PathBuf> {
    if let Some(candidate) = db_path
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join("conversation_summaries.db"))
        && candidate.is_file()
    {
        return Some(candidate);
    }
    if let Some(candidate) = db_path
        .parent()
        .map(|p| p.join("conversation_summaries.db"))
        && candidate.is_file()
    {
        return Some(candidate);
    }
    None
}

pub(crate) fn read(_: Tool, db_path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    let meta = std::fs::metadata(db_path)?;
    let mut cursor = effective_jsonl_cursor(
        &db_path.to_string_lossy(),
        saved,
        file_identity(&meta).as_deref(),
        meta.len(),
    );
    let db = open_readonly(db_path).map_err(source_error)?;
    if !table_exists(&db, "gen_metadata").map_err(source_error)? {
        // Trace-only databases can still supply steps. Never reset an existing usage cursor.
        if cursor.last_row_idx.is_none() && db.prepare("SELECT idx,data FROM steps LIMIT 0").is_ok()
        {
            return Ok(None);
        }
        return Err(StoreError::Other(
            "unrecognized conversation database".into(),
        ));
    }
    let summaries = find_summaries_db(db_path);
    let result = read_conversation(&db, db_path, summaries.as_deref(), cursor.last_row_idx)
        .map_err(source_error)?;
    if result.next_row_idx >= 0 {
        cursor.last_row_idx = Some(result.next_row_idx);
    }
    cursor.checkpoint_json=Some(r#"{"identity_version":2}"#.into());
    if result.events.is_empty() && result.warnings.is_empty() && saved == Some(&cursor) {
        return Ok(None);
    }
    Ok(Some(Batch {
        limits: Vec::new(),
        events: result.events,
        warnings: result.warnings,
        cursor,
    }))
}
