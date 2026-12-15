use tokonomi_store::{TokonomiStore, hub::HubStore};

// Covers: R-DB-3
#[test]
fn refuses_incompatible_databases_without_modifying_them() -> Result<(), Box<dyn std::error::Error>>
{
    for schema in [
        include_str!("fixtures/legacy.sql"),
        "CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES ('keep');",
        "CREATE TABLE __diesel_schema_migrations(version TEXT PRIMARY KEY, run_on TIMESTAMP);
         INSERT INTO __diesel_schema_migrations VALUES ('99991231235959',CURRENT_TIMESTAMP);",
    ] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("tokonomi.sqlite");
        rusqlite::Connection::open(&path)?.execute_batch(schema)?;
        let before = std::fs::read(&path)?;
        assert!(
            TokonomiStore::open(&path).is_err(),
            "opened incompatible database"
        );
        assert_eq!(std::fs::read(&path)?, before);
    }
    Ok(())
}

// Covers: R-DB-1
#[test]
fn one_diesel_store_owns_the_embedded_migrations() {
    let manifest = include_str!("../Cargo.toml");
    let dependencies = manifest.split("[dev-dependencies]").next().unwrap_or("");
    assert!(dependencies.contains("diesel.workspace"));
    assert!(dependencies.contains("diesel_migrations.workspace"));
    assert!(!dependencies.contains("rusqlite"));
    assert!(!include_str!("../../../Cargo.toml").contains("crates/hub-store"));
}

// Covers: R-DB-1 R-DB-2
#[test]
fn fresh_schema_and_identity_are_installed_once() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("nested/tokonomi.sqlite");
    let original = TokonomiStore::open(&db)?.local_machine_id()?;
    let inspect = || -> rusqlite::Result<Vec<(String, String)>> {
        let conn = rusqlite::Connection::open(&db)?;
        conn.prepare("SELECT version, run_on FROM __diesel_schema_migrations ORDER BY version")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    };
    let migrations = inspect()?;
    assert_eq!(migrations.len(), 1);
    assert_eq!(HubStore::open(&db)?.local_machine_id()?, original);
    assert_eq!(TokonomiStore::open(&db)?.local_machine_id()?, original);
    assert_eq!(migrations, inspect()?);
    let conn = rusqlite::Connection::open(db)?;
    let legacy: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE name IN ('account_connections','account_observations')",
        [], |r| r.get(0))?;
    assert_eq!(legacy, 0);
    Ok(())
}

// Covers: R-DB-2 R-LFT-1
#[test]
fn concurrent_first_opens_share_identity_and_can_inspect_without_migrating()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("tokonomi ? # %25.sqlite");
    let start = std::sync::Barrier::new(6);
    let ids = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    TokonomiStore::open(&db)?.local_machine_id()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Result<Vec<_>, _>>()
    })?;
    assert!(ids.iter().all(|id| id == &ids[0]));
    assert_eq!(
        tokonomi_store::peek_local_machine_id(&db)?.as_ref(),
        ids.first()
    );
    assert_eq!(
        tokonomi_store::query_local_queue_stats(&db)?,
        tokonomi_store::LocalQueueStats::default()
    );
    Ok(())
}

// Covers: R-DB-3
#[test]
fn a_matching_version_does_not_justify_repairing_an_incomplete_database()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("partial.sqlite");
    drop(TokonomiStore::open(&path)?);
    rusqlite::Connection::open(&path)?.execute_batch("DROP TABLE trace_cursors;")?;
    let before = std::fs::read(&path)?;
    assert!(TokonomiStore::open(&path).is_err());
    assert_eq!(std::fs::read(&path)?, before);
    Ok(())
}
