//! Putting the database away at a clean stop.

/// Copy what's only in the database's write-ahead log into the database file at
/// `path`, and empty the log: what a clean stop does last (see `main`). A stop
/// drops the service where it is, but threads may still hold the database open,
/// so the log isn't removed as it would be when the last of them closed it.
/// Nothing is lost without this (the log is read back at the next start); with
/// it, the one file is the whole database, as a copy of it expects.
pub fn put_away(path: &std::path::Path) -> Result<(), String> {
    let conn = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    // A write in flight on another thread ends within this, or the log stays.
    conn.busy_timeout(std::time::Duration::from_millis(1000)).map_err(|e| e.to_string())?;
    let busy: i64 =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if busy != 0 {
        return Err("the database was busy".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::put_away;

    /// With the database still open elsewhere, as a stopped service's threads
    /// leave it, the log is emptied into the file.
    #[test]
    fn a_stop_leaves_the_database_whole_in_its_file() {
        let dir = std::env::temp_dir().join(format!("dbd-put-away-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.db");
        let open = rusqlite::Connection::open(&path).unwrap();
        open.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t (v); INSERT INTO t VALUES (1), (2);")
            .unwrap();
        let wal = dir.join("x.db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0, "the rows are in the log");
        put_away(&path).unwrap();
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0, "and now in the file");
        // The file alone holds them.
        let copy = dir.join("copy.db");
        std::fs::copy(&path, &copy).unwrap();
        let n: i64 = rusqlite::Connection::open(&copy)
            .unwrap()
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2);
        drop(open);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
