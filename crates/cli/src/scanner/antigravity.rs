use std::path::{Path, PathBuf};

use tokonomi_store::antigravity_reader::read_antigravity_conversation_db;
use tokonomi_store::error::StoreError;
use tokonomi_store::store::SourceCursor;

use super::{ScanStats, Scanner, file_identity};

fn find_summaries_db(db_path: &Path) -> Option<PathBuf> {
    if let Some(candidate) = db_path
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join("conversation_summaries.db"))
    {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(candidate) = db_path
        .parent()
        .map(|p| p.join("conversation_summaries.db"))
    {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn scan_antigravity_db(
    sc: &mut Scanner<'_>,
    db_path: &Path,
) -> Result<ScanStats, StoreError> {
    if db_path.file_name().and_then(|n| n.to_str()) == Some("conversation_summaries.db") {
        return Ok(ScanStats::default());
    }

    let meta = std::fs::metadata(db_path)?;
    let file_id = file_identity(&meta);
    let source_path = db_path.to_string_lossy().into_owned();
    let saved = sc.store.get_source_cursor(&source_path)?;
    let last_row_idx = saved.as_ref().and_then(|c| c.last_row_idx);
    let summaries = find_summaries_db(db_path);

    let result = read_antigravity_conversation_db(db_path, summaries.as_deref(), last_row_idx)?;
    let next_idx = if result.next_row_idx >= 0 {
        Some(result.next_row_idx)
    } else {
        last_row_idx
    };

    if result.events.is_empty() && next_idx == last_row_idx && saved.is_some() {
        return Ok(ScanStats {
            files_scanned: 1,
            events_upserted: 0,
            warnings: result.warnings,
        });
    }

    let updated_cursor = SourceCursor {
        source_path,
        file_id,
        byte_offset: 0,
        last_row_idx: next_idx,
        checkpoint_json: None,
    };
    let result_count = u64::try_from(result.events.len()).unwrap_or(u64::MAX);
    sc.commit(result.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: result_count,
        warnings: result.warnings,
    })
}
