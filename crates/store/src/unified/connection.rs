use std::fmt;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use super::machines::ensure_local_machine;
use super::schema::{MIGRATIONS_TABLE_SQL, UNIFIED_SCHEMA_SQL, UNIFIED_SCHEMA_VERSION};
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

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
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
        if let Some(newer) = applied.iter().find(|v| v.as_str() > UNIFIED_SCHEMA_VERSION) {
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
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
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
