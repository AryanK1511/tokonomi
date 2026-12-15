use tokonomi_store::TokonomiStore;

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
