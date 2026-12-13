use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::SqliteConnection;
use tokonomi_store::error::StoreError;
use tokonomi_store::unified::TokonomiStore;

use super::HubStore;
use crate::HubStoreError;

const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    value: String,
}

#[derive(QueryableByName)]
struct IntRow {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

impl HubStore {
    pub fn open(path: &Path) -> Result<Self, HubStoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        TokonomiStore::open(path).map_err(|e| match e {
            StoreError::NewerSchema(v) => HubStoreError::NewerSchema(v),
            other => HubStoreError::Migration(other.to_string()),
        })?;
        let url = path.to_str().ok_or_else(|| {
            HubStoreError::Database(format!("path is not valid UTF-8: {}", path.display()))
        })?;
        let mut conn = SqliteConnection::establish(url)?;
        conn.batch_execute(&format!(
            "PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}; PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;"
        ))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn data_version(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT data_version AS value FROM pragma_data_version()")
    }

    pub fn connection(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn()
    }

    pub(super) fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn
            .lock()
            .map_err(|_| HubStoreError::Database("hub store connection lock poisoned".to_owned()))
    }

    fn pragma_text(&self, sql: &str) -> Result<String, HubStoreError> {
        let row: TextRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    fn pragma_int(&self, sql: &str) -> Result<i64, HubStoreError> {
        let row: IntRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    pub fn journal_mode(&self) -> Result<String, HubStoreError> {
        self.pragma_text("SELECT journal_mode AS value FROM pragma_journal_mode()")
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT timeout AS value FROM pragma_busy_timeout()")
    }

    pub fn synchronous_mode(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT synchronous AS value FROM pragma_synchronous()")
    }

    pub fn table_names(&self) -> Result<Vec<String>, HubStoreError> {
        let rows: Vec<TextRow> = diesel::sql_query(
            "SELECT name AS value FROM sqlite_master WHERE type = 'table' ORDER BY name",
        )
        .load(&mut *self.conn()?)?;
        Ok(rows.into_iter().map(|r| r.value).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn debug_hides_connection() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        assert_eq!(format!("{hub:?}"), "HubStore { .. }");
        Ok(())
    }

    #[test]
    fn reopening_creates_parent_dirs_and_keeps_known_migrations() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let db = dir.path().join("nested/hub/tokonomi.sqlite");
        drop(HubStore::open(&db)?);
        let hub = HubStore::open(&db)?;
        hub.conn()?.batch_execute("PRAGMA synchronous = FULL;")?;
        assert_eq!(hub.synchronous_mode()?, 2);
        Ok(())
    }
}
