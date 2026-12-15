#[cfg(all(test, unix))]
mod tests {
    use super::super::*;
    use tokonomi_core::fs::file_identity;

    fn scan_antigravity_db(
        sc: &mut Scanner<'_>,
        path: &std::path::Path,
    ) -> Result<ScanStats, StoreError> {
        sc.scan_file(
            &tokonomi_integrations::registry::Registry::builtin(),
            Tool::Antigravity,
            path,
        )?
        .ok_or_else(|| StoreError::Other("reader failed".into()))
    }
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
            allowed: &|_, _| true,
            collector: &mut Collector::default(),
            store: &mut TokonomiStore::open(&store_path)?,
            hook: &mut |_| {},
            deferred: Vec::new(),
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
