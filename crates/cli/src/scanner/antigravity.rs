use std::path::{Path, PathBuf};

use tokonomi_store::StoreError;
use tokonomi_store::effective_jsonl_cursor;
use tokonomi_store::read_antigravity_conversation_db;

use tokonomi_core::fs::file_identity;

use super::{ScanStats, Scanner};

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
    // Database cursors always have a zero byte offset, so only identity can reset them.
    let mut cursor =
        effective_jsonl_cursor(&source_path, saved.as_ref(), file_id.as_deref(), meta.len());
    let summaries = find_summaries_db(db_path);
    let result =
        read_antigravity_conversation_db(db_path, summaries.as_deref(), cursor.last_row_idx)?;
    if result.next_row_idx >= 0 {
        cursor.last_row_idx = Some(result.next_row_idx);
    }

    let result_count = u64::try_from(result.events.len()).unwrap_or(u64::MAX);
    if !result.events.is_empty() || saved.as_ref() != Some(&cursor) {
        sc.commit(result.events, &cursor)?;
    }

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: result_count,
        warnings: result.warnings,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tokonomi_store::TokonomiStore;

    // Covers: R-AG-5 R-ST-2
    #[test]
    fn replacement_resets_row_index_and_saves_identity() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("conversation.db");
        let staging = dir.path().join("replacement.db");
        let store_path = dir.path().join("store.db");
        let mut sc = Scanner {
            store: &mut TokonomiStore::open(&store_path)?,
            hook: &mut |_| {},
        };
        // Protobuf field 1.4.2 records one input token.
        let insert = "INSERT INTO gen_metadata VALUES (?1, X'0A0422021001')";
        for idx in [Some(500), Some(30), Some(30), None, None] {
            let db = Connection::open(&staging)?;
            db.execute_batch(
                "CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);
                 CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
            )?;
            if let Some(i) = idx {
                db.execute(insert, [i])?;
            }
            drop(db);
            let id = file_identity(&staging.metadata()?);
            if path.exists() {
                assert_ne!(id, file_identity(&path.metadata()?));
            }
            std::fs::rename(&staging, &path)?;
            assert_eq!(
                scan_antigravity_db(&mut sc, &path)?.events_upserted,
                u64::from(idx.is_some())
            );
            let cursor = sc
                .store
                .get_source_cursor(&path.to_string_lossy())?
                .ok_or("missing cursor")?;
            assert_eq!(cursor.file_id, id);
            assert_eq!(cursor.last_row_idx, idx);
            assert_eq!(scan_antigravity_db(&mut sc, &path)?.events_upserted, 0);
        }
        Connection::open(&store_path)?.execute_batch(
            "CREATE TRIGGER reject_cursor_write BEFORE INSERT ON source_cursors
             BEGIN SELECT RAISE(ABORT, 'unexpected cursor write'); END;",
        )?;
        assert_eq!(scan_antigravity_db(&mut sc, &path)?.events_upserted, 0);
        Connection::open(&store_path)?.execute_batch("DROP TRIGGER reject_cursor_write")?;

        // A negative index emits an event without advancing the empty cursor.
        Connection::open(&path)?.execute(insert, [-1])?;
        assert_eq!(scan_antigravity_db(&mut sc, &path)?.events_upserted, 1);
        assert_eq!(sc.store.list_local_unsynced_events(10)?.len(), 3);
        Connection::open(&path)?.execute(insert, [1])?;
        assert_eq!(scan_antigravity_db(&mut sc, &path)?.events_upserted, 2);
        assert_eq!(sc.store.list_local_unsynced_events(10)?.len(), 4);
        Ok(())
    }
}
