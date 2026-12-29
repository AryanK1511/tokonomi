use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

use crate::StoreError;
use crate::machines::{ensure_local_machine, read_local_machine_id};

const MIGRATIONS: EmbeddedMigrations = embed_migrations!();
const BUSY_TIMEOUT: &str = "PRAGMA busy_timeout = 5000;";

#[derive(Clone)]
pub struct TokonomiStore {
    conn: Arc<Mutex<SqliteConnection>>,
    pub(crate) local_machine_id: String,
    pub(crate) capture_lock: Option<std::path::PathBuf>,
    pub(crate) capture_writer: Arc<Mutex<()>>,
}

impl fmt::Debug for TokonomiStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokonomiStore").finish_non_exhaustive()
    }
}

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

fn text_column(conn: &mut SqliteConnection, sql: &str) -> Result<Vec<String>, StoreError> {
    Ok(diesel::sql_query(sql)
        .load::<TextRow>(conn)?
        .into_iter()
        .map(|r| r.value)
        .collect())
}

fn database_name(path: &Path) -> Result<&str, StoreError> {
    path.to_str()
        .ok_or_else(|| StoreError::Database("path is not valid UTF-8".into()))
}

pub(crate) fn read_only(path: &Path) -> Result<Option<SqliteConnection>, StoreError> {
    if !path.is_file() {
        return Ok(None);
    }
    let encoded = database_name(path)?
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let mut conn = SqliteConnection::establish(&format!("file:{encoded}?mode=ro"))?;
    conn.batch_execute(BUSY_TIMEOUT)?;
    match validate_history(&mut conn, &MIGRATIONS) {
        Ok(true) => Ok(Some(conn)),
        Ok(false) | Err(StoreError::UnsupportedSchema(_) | StoreError::NewerSchema(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

fn validate_history(
    conn: &mut SqliteConnection,
    source: &impl MigrationSource<Sqlite>,
) -> Result<bool, StoreError> {
    let objects = text_column(conn, "SELECT name AS value FROM sqlite_master")?;
    if objects.is_empty() {
        return Ok(false);
    }
    if !objects
        .iter()
        .any(|name| name == "__diesel_schema_migrations")
    {
        return Err(StoreError::UnsupportedSchema("no migration history".into()));
    }
    let mut known: Vec<String> = source
        .migrations()
        .map_err(|e| StoreError::Migration(e.to_string()))?
        .iter()
        .map(|m| m.name().version().to_string())
        .collect();
    known.sort();
    let applied = text_column(
        conn,
        "SELECT version AS value FROM __diesel_schema_migrations ORDER BY version",
    )?;
    let Some(last) = applied.last() else {
        return Err(StoreError::UnsupportedSchema(
            "empty migration history".into(),
        ));
    };
    if known.last().is_some_and(|version| last > version) {
        return Err(StoreError::NewerSchema(last.clone()));
    }
    if !known.starts_with(&applied) {
        return Err(StoreError::UnsupportedSchema(last.clone()));
    }
    for required in [
        "machines",
        "join_tokens",
        "usage_events",
        "sessions",
        "trace_chunks",
        "trace_fts",
        "source_cursors",
        "trace_cursors",
        "integration_inventory",
    ] {
        if !objects.iter().any(|name| name == required) {
            return Err(StoreError::UnsupportedSchema(format!(
                "missing {required} table"
            )));
        }
    }
    Ok(true)
}

fn migrate(
    conn: &mut SqliteConnection,
    source: impl MigrationSource<Sqlite>,
) -> Result<String, StoreError> {
    conn.immediate_transaction(|conn| {
        // Diesel creates its tracking table on first use. Inspect foreign schemas before that.
        validate_history(conn, &source)?;
        conn.run_pending_migrations(source)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
        conn.batch_execute(include_str!("titles.sql"))?;
        if !text_column(conn, "SELECT name AS value FROM pragma_table_info('plan_usage') WHERE name='used_bps'")?.is_empty()
            && text_column(conn, "SELECT name AS value FROM pragma_table_info('plan_usage') WHERE name='profile'")?.is_empty() {
            conn.batch_execute("ALTER TABLE plan_usage RENAME TO unscoped_plan_usage;")?;
            conn.batch_execute(include_str!("calculations.sql"))?;
            conn.batch_execute("INSERT INTO plan_usage(tool,minutes,resets,observed,used_bps)
                SELECT tool,minutes,resets,observed,used_bps FROM unscoped_plan_usage;
                DROP TABLE unscoped_plan_usage;")?;
        } else {
            conn.batch_execute(include_str!("calculations.sql"))?;
        }
        conn.batch_execute(include_str!("identity.sql"))?;
        if text_column(
            conn,
            "SELECT name AS value FROM sqlite_master WHERE type='table' AND name='credit_keys'",
        )?
        .is_empty()
        {
            conn.batch_execute(include_str!("credit_cache.sql"))?;
        }
        let machine = ensure_local_machine(conn)?;
        if text_column(conn, "SELECT name AS value FROM pragma_table_info('trace_titles') WHERE name='revision'")?.is_empty() {
            conn.batch_execute("ALTER TABLE trace_titles ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE trace_titles ADD COLUMN pending INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE trace_titles ADD COLUMN generated TEXT;")?;
            // Byte acknowledgements from older Hubs say nothing about title support.
            diesel::sql_query("UPDATE trace_titles SET revision=1,pending=1 WHERE machine_id=? AND title IS NOT NULL")
                .bind::<Text,_>(&machine).execute(conn)?;
        }
        conn.batch_execute("CREATE INDEX IF NOT EXISTS pending_titles ON trace_titles(machine_id) WHERE pending=1;")?;
        Ok(machine)
    })
}

pub fn peek_local_machine_id(path: &Path) -> Result<Option<String>, StoreError> {
    let Some(mut conn) = read_only(path)? else {
        return Ok(None);
    };
    read_local_machine_id(&mut conn)
}

// A competing first opener can take the writer lock after migration. SQLite can
// reject the journal-mode change immediately even with a busy timeout.
fn retry_wal_setup(mut enable: impl FnMut() -> QueryResult<()>) -> QueryResult<()> {
    for delay_ms in [5, 10, 20, 40, 80, 160] {
        match enable() {
            Err(diesel::result::Error::DatabaseError(_, info))
                if info.message() == "database is locked" =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            result => return result,
        }
    }
    enable()
}

impl TokonomiStore {
    fn init(mut conn: SqliteConnection) -> Result<Self, StoreError> {
        conn.batch_execute(BUSY_TIMEOUT)?;
        // SQLite only fires delete triggers for REPLACE with recursive triggers enabled.
        conn.batch_execute("PRAGMA foreign_keys = ON; PRAGMA recursive_triggers = ON;")?;
        let local_machine_id = migrate(&mut conn, MIGRATIONS)?;
        // WAL persists across connection lifetimes. Never set it on a refused database.
        retry_wal_setup(|| conn.batch_execute("PRAGMA journal_mode = WAL;"))?;
        conn.batch_execute("PRAGMA synchronous = NORMAL;")?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            local_machine_id,
            capture_lock: None,
            capture_writer: Default::default(),
        })
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut store = Self::init(SqliteConnection::establish(database_name(path)?)?)?;
        let mut lock = path.as_os_str().to_owned();
        lock.push(".capture.lock");
        store.capture_lock = Some(lock.into());
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(SqliteConnection::establish(":memory:")?)
    }

    pub fn connection(&self) -> Result<MutexGuard<'_, SqliteConnection>, StoreError> {
        self.conn
            .lock()
            .map_err(|_| StoreError::Database("store connection lock poisoned".into()))
    }

    pub(crate) fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, StoreError> {
        self.connection()
    }

    fn pragma_int(&self, sql: &str) -> Result<i64, StoreError> {
        let row: IntRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    pub fn data_version(&self) -> Result<i64, StoreError> {
        self.pragma_int("SELECT data_version AS value FROM pragma_data_version()")
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        let row: TextRow =
            diesel::sql_query("SELECT journal_mode AS value FROM pragma_journal_mode()")
                .get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, StoreError> {
        self.pragma_int("SELECT timeout AS value FROM pragma_busy_timeout()")
    }

    pub fn synchronous_mode(&self) -> Result<i64, StoreError> {
        self.pragma_int("SELECT synchronous AS value FROM pragma_synchronous()")
    }

    pub fn foreign_keys_enabled(&self) -> Result<bool, StoreError> {
        Ok(self.pragma_int("SELECT foreign_keys AS value FROM pragma_foreign_keys()")? != 0)
    }

    pub fn table_names(&self) -> Result<Vec<String>, StoreError> {
        text_column(
            &mut *self.conn()?,
            "SELECT name AS value FROM sqlite_master WHERE type = 'table' ORDER BY name",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-LFT-1
    #[test]
    fn wal_setup_retries_a_busy_writer_without_rerunning_migrations()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("new.db");
        let writer = rusqlite::Connection::open(&path)?;
        writer.execute_batch("CREATE TABLE data(id INTEGER); BEGIN IMMEDIATE;")?;
        let mut conn = SqliteConnection::establish(database_name(&path)?)?;
        conn.batch_execute("PRAGMA busy_timeout = 0;")?;
        let mut attempts = 0;
        retry_wal_setup(|| {
            attempts += 1;
            let result = conn.batch_execute("PRAGMA journal_mode = WAL;");
            if attempts == 1 {
                writer.execute_batch("COMMIT;").unwrap();
            }
            result
        })?;
        assert_eq!(attempts, 2);
        assert_eq!(
            text_column(
                &mut conn,
                "SELECT journal_mode AS value FROM pragma_journal_mode()"
            )?,
            ["wal"]
        );
        Ok(())
    }

    // Covers: R-LFT-1
    #[test]
    fn wal_setup_propagates_other_database_errors() {
        let mut attempts = 0;
        let error = retry_wal_setup(|| {
            attempts += 1;
            Err(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::Unknown,
                Box::new("disk I/O error".to_owned()),
            ))
        });
        assert!(error.is_err());
        assert_eq!(attempts, 1);
    }

    fn now_us() -> i64 {
        jiff::Timestamp::now().as_microsecond()
    }

    // Covers: R-LFT-1, R-LFT-17, R-DB-2
    #[test]
    fn reopening_preserves_archived_chunks() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("v1.db");
        let id = TokonomiStore::open(&path)?.local_machine_id()?;
        let conn = rusqlite::Connection::open(&path)?;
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
            assert_eq!(chunks[0].sha256, "hash");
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
        rusqlite::Connection::open(&empty).unwrap();
        assert_eq!(peek_local_machine_id(&empty).unwrap(), None);

        let old = dir.path().join("old.db");
        let conn = rusqlite::Connection::open(&old).unwrap();
        conn.execute_batch("CREATE TABLE __diesel_schema_migrations (version TEXT PRIMARY KEY)")
            .unwrap();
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
            .conn()
            .unwrap()
            .batch_execute("PRAGMA synchronous=FULL; PRAGMA foreign_keys=OFF;")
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

        let other = rusqlite::Connection::open(&path).unwrap();
        other
            .execute("UPDATE machines SET hostname = 'changed'", [])
            .unwrap();
        let after = store.data_version().unwrap();
        assert!(after > before, "{before} -> {after}");
    }

    // Covers: R-DB-2
    #[test]
    fn failed_pending_migration_rolls_back_ddl_and_prior_updates()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let store = TokonomiStore::open_in_memory()?;
        let original = store.local_machine_record()?;
        let mut conn = store.conn()?;
        let before = conn.applied_migrations()?;
        let dir = tempfile::tempdir()?;
        let install = |version: &str, sql: &str| -> std::io::Result<()> {
            let path = dir.path().join(format!("{version}_test"));
            std::fs::create_dir(&path)?;
            std::fs::write(path.join("up.sql"), sql)
        };
        for version in &before {
            install(&version.to_string(), "SELECT 1;")?;
        }
        install(
            "20990101000000",
            "CREATE TABLE partial (x INTEGER); UPDATE machines SET hostname = 'changed'; SELECT * FROM absent;",
        )?;
        let pending = diesel_migrations::FileBasedMigrations::from_path(dir.path())?;
        let err = migrate(&mut conn, pending).unwrap_err();
        assert!(matches!(err, StoreError::Migration(_)), "{err}");
        assert_eq!(conn.applied_migrations()?, before);
        drop(conn);
        assert!(!store.table_names()?.iter().any(|name| name == "partial"));
        assert_eq!(store.local_machine_record()?, original);
        Ok(())
    }
}
