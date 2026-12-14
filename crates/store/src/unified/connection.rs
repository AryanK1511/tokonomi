use std::fmt;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use super::machines::ensure_local_machine;
use super::schema::{
    CAPTURE_REDACTION_VERSION, INTEGRATIONS_SQL, INTEGRATIONS_VERSION, MIGRATIONS_TABLE_SQL,
    UNIFIED_SCHEMA_SQL, UNIFIED_SCHEMA_VERSION,
};
use crate::error::StoreError;

const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);

pub struct TokonomiStore {
    pub(super) conn: Connection,
    pub(super) local_machine_id: String,
}

impl fmt::Debug for TokonomiStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokonomiStore").finish_non_exhaustive()
    }
}

pub fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

fn migrate(conn: &mut Connection) -> Result<String, StoreError> {
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let result = (|| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(MIGRATIONS_TABLE_SQL)?;
        let applied: Vec<String> = {
            let mut stmt = tx.prepare("SELECT version FROM __diesel_schema_migrations")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if let Some(newer) = applied.iter().find(|v| {
            v.as_str() != INTEGRATIONS_VERSION
                && v.as_str() != CAPTURE_REDACTION_VERSION
                && v.as_str() > UNIFIED_SCHEMA_VERSION
        }) {
            return Err(StoreError::NewerSchema(newer.clone()));
        }
        if let Some(older) = applied.iter().find(|v| v.as_str() < UNIFIED_SCHEMA_VERSION) {
            return Err(StoreError::UnsupportedSchema(older.clone()));
        }
        if applied.is_empty() {
            tx.execute_batch(UNIFIED_SCHEMA_SQL)?;
            tx.execute(
                "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
                [UNIFIED_SCHEMA_VERSION],
            )?;
        }
        if !applied.iter().any(|v| v == CAPTURE_REDACTION_VERSION) {
            tx.execute_batch("ALTER TABLE trace_chunks ADD COLUMN capture_pattern_hashes TEXT")?;
            tx.execute(
                "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
                [CAPTURE_REDACTION_VERSION],
            )?;
        }
        if !applied.iter().any(|v| v == INTEGRATIONS_VERSION) {
            tx.execute_batch(INTEGRATIONS_SQL)?;
            tx.execute(
                "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
                [INTEGRATIONS_VERSION],
            )?;
        }
        let local_id = ensure_local_machine(&tx)?;
        tx.commit()?;
        Ok(local_id)
    })();
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    result
}

/// Reads the Local Machine ID of an already-unified store without migrating or creating it.
pub fn peek_local_machine_id(path: &Path) -> Result<Option<String>, StoreError> {
    if !path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    if !table_exists(&conn, "__diesel_schema_migrations")? {
        return Ok(None);
    }
    let unified: i64 = conn.query_row(
        "SELECT COUNT(*) FROM __diesel_schema_migrations WHERE version = ?1",
        [UNIFIED_SCHEMA_VERSION],
        |r| r.get(0),
    )?;
    if unified == 0 {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT machine_id FROM machines WHERE is_local = 1",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

impl TokonomiStore {
    fn init(mut conn: Connection, enable_wal: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        if enable_wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let local_machine_id = migrate(&mut conn)?;
        Ok(Self {
            conn,
            local_machine_id,
        })
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        Self::init(Connection::open(path)?, true)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?, false)
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))?)
    }

    pub fn synchronous_mode(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))?)
    }

    pub fn foreign_keys_enabled(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))?)
    }

    pub fn data_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    pub fn table_names(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now_us() -> i64 {
        jiff::Timestamp::now().as_microsecond()
    }

    // Covers: R-LFT-1, R-LFT-17
    #[test]
    fn migrates_existing_chunks_once_without_assuming_redaction() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.db");
        let conn = Connection::open(&path)?;
        conn.execute_batch(MIGRATIONS_TABLE_SQL)?;
        conn.execute_batch(UNIFIED_SCHEMA_SQL)?;
        conn.execute(
            "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
            [UNIFIED_SCHEMA_VERSION],
        )?;
        let id = ensure_local_machine(&conn)?;
        conn.execute("INSERT INTO trace_chunks
            (machine_id, tool, session_id, source_hash, seq, sha256, blob_key, compressed_bytes, parser_version)
            VALUES (?1, ?2, 'session', 'source', 0, 'hash', 'key', 42, 1)",
            [&id, tokonomi_core::model::Tool::ClaudeCode.as_str()])?;
        drop(conn);
        for _ in 0..2 {
            let store = TokonomiStore::open(&path)?;
            let chunks = store.list_local_unsynced_chunks(1)?;
            assert_eq!(chunks.len(), 1);
            assert_eq!(chunks[0].machine_id, id);
            assert_eq!(chunks[0].capture_pattern_hashes, None);
            assert!(tokonomi_core::config::RedactionPolicy::default().requires_redaction(None));
        }
        Ok(())
    }

    #[test]
    fn open_creates_nested_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/store.db");
        let store = TokonomiStore::open(&path).unwrap();
        assert!(path.is_file());
        assert!(!store.local_machine_id().unwrap().is_empty());
    }

    #[test]
    fn peek_handles_missing_foreign_and_real_databases() {
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("missing.db");
        assert_eq!(peek_local_machine_id(&missing).unwrap(), None);
        assert!(!missing.exists());

        let empty = dir.path().join("empty.db");
        Connection::open(&empty).unwrap();
        assert_eq!(peek_local_machine_id(&empty).unwrap(), None);

        let old = dir.path().join("old.db");
        let conn = Connection::open(&old).unwrap();
        conn.execute_batch(MIGRATIONS_TABLE_SQL).unwrap();
        conn.execute(
            "INSERT INTO __diesel_schema_migrations (version) VALUES ('0')",
            [],
        )
        .unwrap();
        drop(conn);
        assert_eq!(peek_local_machine_id(&old).unwrap(), None);

        let real = dir.path().join("real.db");
        let store = TokonomiStore::open(&real).unwrap();
        assert_eq!(
            peek_local_machine_id(&real).unwrap(),
            Some(store.local_machine_id().unwrap())
        );
    }

    #[test]
    fn debug_hides_path_and_connection() {
        let store = TokonomiStore::open_in_memory().unwrap();
        assert_eq!(format!("{store:?}"), "TokonomiStore { .. }");
    }

    #[test]
    fn local_machine_created_with_current_time() {
        let before = now_us();
        let store = TokonomiStore::open_in_memory().unwrap();
        let after = now_us();
        let created = store.local_machine_record().unwrap().created_at_us;
        assert!(created >= before && created <= after, "{created}");
    }

    #[test]
    fn update_local_machine_seen_persists_metadata() {
        let mut store = TokonomiStore::open_in_memory().unwrap();
        store
            .update_local_machine_seen("host-1", "linux", "arm64", "9.9.9", 1_234)
            .unwrap();
        let rec = store.local_machine_record().unwrap();
        assert_eq!(rec.hostname, "host-1");
        assert_eq!(rec.os.as_deref(), Some("linux"));
        assert_eq!(rec.arch.as_deref(), Some("arm64"));
        assert_eq!(rec.agent_version.as_deref(), Some("9.9.9"));
        assert_eq!(rec.last_seen_at_us, Some(1_234));
    }

    #[test]
    fn pragma_readbacks_reflect_connection_state() {
        let store = TokonomiStore::open_in_memory().unwrap();
        assert_eq!(store.synchronous_mode().unwrap(), 1);
        assert!(store.foreign_keys_enabled().unwrap());

        store
            .conn
            .pragma_update(None, "synchronous", "FULL")
            .unwrap();
        store
            .conn
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        assert_eq!(store.synchronous_mode().unwrap(), 2);
        assert!(!store.foreign_keys_enabled().unwrap());
    }

    #[test]
    fn data_version_changes_after_other_connection_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let store = TokonomiStore::open(&path).unwrap();
        let before = store.data_version().unwrap();
        assert_eq!(store.data_version().unwrap(), before);

        let other = Connection::open(&path).unwrap();
        other
            .execute("UPDATE machines SET hostname = 'changed'", [])
            .unwrap();
        let after = store.data_version().unwrap();
        assert!(after > before, "{before} -> {after}");
    }
}
