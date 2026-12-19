
use super::*;
use rusqlite::Connection;

#[test]
fn catalog_initializes_wal_synchronous_and_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    {
        let conn = catalog.conn().unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        let synchronous: i64 = conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 2); // FULL
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, CATALOG_SCHEMA_VERSION);
    }
    assert!(catalog.integrity_issues().unwrap().is_empty());

    // Reopen does not re-run migrations and keeps working.
    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert_eq!(reopened.checkpoint_rows().unwrap().len(), 0);
}

#[test]
fn rejects_future_catalog_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }
    assert!(matches!(
        Catalog::open(&path),
        Err(PersistenceError::UnsupportedCatalogVersion(99))
    ));
}
