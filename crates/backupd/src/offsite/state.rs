//! What backupd remembers about its offsite backups, in a SQLite file of its own
//! (`offsite.db` in its state directory): where every uploaded piece is, so it doesn't
//! ask the server about each one; its settings; and how recent backups went.
//!
//! A piece is recorded only once the object holding it is stored on the server, so a
//! backup cut short (the network drops, the device restarts) loses at most the pack
//! it was sending, and the next backup carries on from there. Now and then
//! ([`super::VERIFY_EVERY`]) the record is checked against the server's listing, and
//! pieces whose object has gone are forgotten, to go up again.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::files::{Part, Shared, Told};
use super::removing::{Gone, GonePart};
use super::{Error, Result};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pieces (
    sha256 TEXT PRIMARY KEY,        -- of the piece's plaintext
    object TEXT NOT NULL,           -- the object holding it, a pack or a big blob's part
    offset INTEGER NOT NULL,        -- in the pack; 0 for a part
    len    INTEGER NOT NULL,
    packed INTEGER NOT NULL         -- 1 for a pack, 0 for an object that's just the piece
) STRICT;
CREATE INDEX IF NOT EXISTS pieces_object ON pieces (object);
-- Big blobs uploaded in parts: their parts' SHA-256s, in order (JSON).
CREATE TABLE IF NOT EXISTS big_blobs (hash TEXT PRIMARY KEY, parts TEXT NOT NULL) STRICT;
-- Objects that came back from the server damaged: their names aren't used again.
CREATE TABLE IF NOT EXISTS damaged (object TEXT PRIMARY KEY) STRICT;
-- Where the files of synced documents are, as the vault's devices told (JSON:
-- [`super::files::Shared`]).
CREATE TABLE IF NOT EXISTS files (hash TEXT PRIMARY KEY, shared TEXT NOT NULL) STRICT;
-- Parts of files the server is to let go of, and the object each was in: forgotten once no
-- backup is running ([`State::forget_gone`]).
CREATE TABLE IF NOT EXISTS gone (
    sha256 TEXT NOT NULL,
    object TEXT NOT NULL,
    PRIMARY KEY (sha256, object)
) STRICT;
-- Files erased here that the server has been asked to let go of, and when they were.
CREATE TABLE IF NOT EXISTS erased (hash TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
-- Blobs that came back whole in the test under way, and when (ms since the epoch).
CREATE TABLE IF NOT EXISTS tested (hash TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value ANY) STRICT;
-- Each finished backup's report (JSON), newest kept.
CREATE TABLE IF NOT EXISTS runs (taken INTEGER PRIMARY KEY, report TEXT NOT NULL) STRICT;
";

/// Where a piece is on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Located {
    pub object: String,
    pub offset: u64,
    pub len: u64,
    pub packed: bool,
}

/// Runs kept in `runs`.
const RUNS_KEPT: i64 = 60;

pub struct State {
    conn: Connection,
}

fn db(e: rusqlite::Error) -> Error {
    Error::Local(format!("backupd's offsite record: {e}"))
}

impl State {
    /// The record at `path`, made if it isn't there.
    pub fn open(path: &Path) -> Result<State> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Local(format!("{}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path).map_err(db)?;
        conn.pragma_update(None, "journal_mode", "WAL").map_err(db)?;
        // Sync and offsite backup each open it, and may write at once.
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(db)?;
        conn.execute_batch(SCHEMA).map_err(db)?;
        Ok(State { conn })
    }

    pub fn piece(&self, sha256: &str) -> Result<Option<Located>> {
        self.conn
            .prepare_cached("SELECT object, offset, len, packed FROM pieces WHERE sha256 = ?1")
            .map_err(db)?
            .query_row([sha256], |r| {
                Ok(Located {
                    object: r.get(0)?,
                    offset: r.get::<_, i64>(1)? as u64,
                    len: r.get::<_, i64>(2)? as u64,
                    packed: r.get::<_, i64>(3)? != 0,
                })
            })
            .optional()
            .map_err(db)
    }

    /// Record pieces now stored on the server, all at once.
    pub fn add_pieces(&mut self, pieces: &[(String, Located)]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db)?;
        {
            let mut insert = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO pieces (sha256, object, offset, len, packed) VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(db)?;
            for (sha, at) in pieces {
                insert
                    .execute(params![sha, at.object, at.offset as i64, at.len as i64, at.packed as i64])
                    .map_err(db)?;
            }
        }
        tx.commit().map_err(db)
    }

    /// A big blob's parts' SHA-256s, if it's all uploaded.
    pub fn big_blob(&self, hash: &str) -> Result<Option<Vec<String>>> {
        let parts: Option<String> = self
            .conn
            .prepare_cached("SELECT parts FROM big_blobs WHERE hash = ?1")
            .map_err(db)?
            .query_row([hash], |r| r.get(0))
            .optional()
            .map_err(db)?;
        parts
            .map(|p| serde_json::from_str(&p).map_err(|e| Error::Local(format!("big blob {hash}: {e}"))))
            .transpose()
    }

    pub fn set_big_blob(&mut self, hash: &str, parts: &[String]) -> Result<()> {
        let parts = serde_json::to_string(parts).expect("strings serialize");
        self.conn
            .execute("INSERT OR REPLACE INTO big_blobs (hash, parts) VALUES (?1, ?2)", params![hash, parts])
            .map_err(db)?;
        Ok(())
    }

    /// Where blob `hash` of a synced document is, if a device has told.
    pub fn file(&self, hash: &str) -> Result<Option<Shared>> {
        let shared: Option<String> = self
            .conn
            .prepare_cached("SELECT shared FROM files WHERE hash = ?1")
            .map_err(db)?
            .query_row([hash], |r| r.get(0))
            .optional()
            .map_err(db)?;
        shared
            .map(|s| serde_json::from_str(&s).map_err(|e| Error::Local(format!("file {hash}: {e}"))))
            .transpose()
    }

    /// Keep where `files` are; what was told later is what counts.
    pub fn add_files(&mut self, files: &[Shared]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db)?;
        for f in files {
            let shared = serde_json::to_string(f).expect("files serialize");
            tx.prepare_cached("INSERT OR REPLACE INTO files (hash, shared) VALUES (?1, ?2)")
                .and_then(|mut s| s.execute(params![f.hash, shared]))
                .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    /// Keep what the vault's devices told of files, in the order they did.
    pub fn take_in(&mut self, told: &[Told]) -> Result<()> {
        for t in told {
            match t {
                Told::Files(files) => self.add_files(files)?,
                Told::Erased(gone) => self.add_gone(gone)?,
            }
        }
        Ok(())
    }

    /// Forget where files the server is to let go of are, so they're told of again if
    /// they're still needed.
    fn add_gone(&mut self, gone: &[Gone]) -> Result<()> {
        let parts: HashSet<&GonePart> = gone.iter().flat_map(|g| &g.parts).collect();
        let tx = self.conn.transaction().map_err(db)?;
        for p in &parts {
            tx.execute("INSERT OR IGNORE INTO gone (sha256, object) VALUES (?1, ?2)", [&p.sha256, &p.object])
                .map_err(db)?;
        }
        let files: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT hash, shared FROM files").map_err(db)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?
        };
        for (hash, shared) in files {
            let went = serde_json::from_str::<Shared>(&shared).is_ok_and(|s| {
                s.parts
                    .into_iter()
                    .any(|p| parts.contains(&GonePart { sha256: p.sha256, object: p.at.object }))
            });
            if went {
                tx.execute("DELETE FROM files WHERE hash = ?1", [&hash]).map_err(db)?;
            }
        }
        tx.commit().map_err(db)
    }

    /// Forget the uploaded pieces that files the server is to let go of were in, so
    /// they go up again if they're still needed. Not while a backup runs, which
    /// counts on what it has found here.
    pub fn forget_gone(&mut self) -> Result<()> {
        let tx = self.conn.transaction().map_err(db)?;
        tx.execute_batch(
            "DELETE FROM big_blobs WHERE EXISTS (
                 SELECT 1 FROM json_each(big_blobs.parts) j JOIN gone g ON g.sha256 = j.value
                 JOIN pieces p ON p.sha256 = g.sha256 AND p.object = g.object);
             DELETE FROM tested WHERE hash IN (SELECT sha256 FROM gone);
             DELETE FROM pieces WHERE EXISTS (
                 SELECT 1 FROM gone g WHERE g.sha256 = pieces.sha256 AND g.object = pieces.object);
             DELETE FROM gone;",
        )
        .map_err(db)?;
        tx.commit().map_err(db)
    }

    /// Everywhere on the server blob `hash` is known to be: as this device uploaded it,
    /// and as the vault's devices told. Parts that other files known here have too
    /// are left out.
    pub fn parts(&self, hash: &str) -> Result<Vec<Part>> {
        let mut parts: Vec<Part> = Vec::new();
        for sha256 in self.big_blob(hash)?.unwrap_or_else(|| vec![hash.to_owned()]) {
            if let Some(at) = self.piece(&sha256)? {
                parts.push(Part { sha256, at });
            }
        }
        for part in self.file(hash)?.map(|f| f.parts).unwrap_or_default() {
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        let mut others = self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM big_blobs WHERE hash <> ?1 AND instr(parts, ?2))
                     OR EXISTS (SELECT 1 FROM files WHERE hash <> ?1 AND instr(shared, ?2))",
            )
            .map_err(db)?;
        let mut out = Vec::new();
        for part in parts {
            if !others.query_row([hash, &part.sha256], |r| r.get::<_, bool>(0)).map_err(db)? {
                out.push(part);
            }
        }
        Ok(out)
    }

    /// Whether blob `hash`, erased at `at`, has been seen to.
    pub fn saw_erased(&self, hash: &str, at: i64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM erased WHERE hash = ?1 AND at = ?2)",
                params![hash, at],
                |r| r.get(0),
            )
            .map_err(db)
    }

    pub fn set_saw_erased(&mut self, seen: &[(String, i64)]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db)?;
        for (hash, at) in seen {
            tx.execute("INSERT OR REPLACE INTO erased (hash, at) VALUES (?1, ?2)", params![hash, at])
                .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    /// Forget every piece whose object isn't among `objects` (the server's), and the
    /// big blobs with such a part. Returns how many pieces went.
    pub fn keep_only(&mut self, objects: &HashSet<String>) -> Result<u64> {
        self.forget(|object| !objects.contains(object))
    }

    /// Forget every piece whose object `is_gone`, and the big blobs with such a part, to
    /// go up again. Returns how many pieces went.
    pub fn forget(&mut self, is_gone: impl Fn(&str) -> bool) -> Result<u64> {
        let tx = self.conn.transaction().map_err(db)?;
        let gone: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT sha256, object FROM pieces").map_err(db)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()
                .map_err(db)?
                .into_iter()
                .filter(|(_, object)| is_gone(object))
                .collect()
        };
        let gone_shas: HashSet<&str> = gone.iter().map(|(s, _)| s.as_str()).collect();
        for (sha, _) in &gone {
            tx.execute("DELETE FROM pieces WHERE sha256 = ?1", [sha]).map_err(db)?;
            // A small blob is one piece, so it has the same hash.
            tx.execute("DELETE FROM tested WHERE hash = ?1", [sha]).map_err(db)?;
        }
        let blobs: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT hash, parts FROM big_blobs").map_err(db)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?
        };
        for (hash, parts) in blobs {
            let parts: Vec<String> = serde_json::from_str(&parts).unwrap_or_default();
            if parts.is_empty() || parts.iter().any(|p| gone_shas.contains(p.as_str())) {
                tx.execute("DELETE FROM big_blobs WHERE hash = ?1", [&hash]).map_err(db)?;
                tx.execute("DELETE FROM tested WHERE hash = ?1", [&hash]).map_err(db)?;
            }
        }
        // A device that has one of these files tells the vault where it is again.
        let files: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT hash, shared FROM files").map_err(db)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?
        };
        for (hash, shared) in files {
            let there = serde_json::from_str::<Shared>(&shared)
                .is_ok_and(|s| !s.parts.iter().any(|p| is_gone(&p.at.object)));
            if !there {
                tx.execute("DELETE FROM files WHERE hash = ?1", [&hash]).map_err(db)?;
            }
        }
        tx.commit().map_err(db)?;
        Ok(gone.len() as u64)
    }

    /// The blobs that came back whole in a test cut short, if that was after `since`:
    /// the next test needn't download them again.
    pub fn tested(&self, since: i64) -> Result<HashSet<String>> {
        self.conn.execute("DELETE FROM tested WHERE at <= ?1", [since]).map_err(db)?;
        let mut stmt = self.conn.prepare("SELECT hash FROM tested").map_err(db)?;
        let hashes = stmt.query_map([], |r| r.get(0)).map_err(db)?;
        hashes.collect::<rusqlite::Result<_>>().map_err(db)
    }

    /// Blob `hash` came back whole at `at`.
    pub fn add_tested(&mut self, hash: &str, at: i64) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO tested (hash, at) VALUES (?1, ?2)")
            .and_then(|mut s| s.execute(params![hash, at]))
            .map_err(db)?;
        Ok(())
    }

    /// A test got to the end: the next one checks everything again.
    pub fn forget_tested(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM tested", []).map_err(db)?;
        Ok(())
    }

    /// `object` came back from the server damaged, or not at all: what it held goes up
    /// again, in another.
    pub fn add_damaged(&mut self, object: &str) -> Result<()> {
        self.conn.execute("INSERT OR IGNORE INTO damaged (object) VALUES (?1)", [object]).map_err(db)?;
        self.forget(|o| o == object)?;
        Ok(())
    }

    pub fn is_damaged(&self, object: &str) -> Result<bool> {
        self.conn
            .query_row("SELECT EXISTS (SELECT 1 FROM damaged WHERE object = ?1)", [object], |r| r.get(0))
            .map_err(db)
    }

    /// Forget everything uploaded (settings stay): for a new vault.
    pub fn forget_uploads(&mut self) -> Result<()> {
        self.conn
            .execute_batch(
                "DELETE FROM pieces; DELETE FROM big_blobs; DELETE FROM damaged; DELETE FROM files; DELETE FROM gone;
                 DELETE FROM runs;",
            )
            .map_err(db)
    }

    pub fn setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(db)?;
        Ok(value.and_then(|v| serde_json::from_str(&v).ok()))
    }

    pub fn set_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let value = serde_json::to_string(value).expect("settings serialize");
        self.conn
            .execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![key, value])
            .map_err(db)?;
        Ok(())
    }

    /// Record a finished backup's report.
    pub fn add_run<T: serde::Serialize>(&self, taken: i64, report: &T) -> Result<()> {
        let report = serde_json::to_string(report).expect("reports serialize");
        self.conn
            .execute("INSERT OR REPLACE INTO runs (taken, report) VALUES (?1, ?2)", params![taken, report])
            .map_err(db)?;
        self.conn
            .execute(
                "DELETE FROM runs WHERE taken NOT IN (SELECT taken FROM runs ORDER BY taken DESC LIMIT ?1)",
                [RUNS_KEPT],
            )
            .map_err(db)?;
        Ok(())
    }

    /// The newest finished backup's report.
    pub fn last_run<T: serde::de::DeserializeOwned>(&self) -> Result<Option<T>> {
        let report: Option<String> = self
            .conn
            .query_row("SELECT report FROM runs ORDER BY taken DESC LIMIT 1", [], |r| r.get(0))
            .optional()
            .map_err(db)?;
        Ok(report.and_then(|r| serde_json::from_str(&r).ok()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn located(object: &str) -> Located {
        Located { object: object.into(), offset: 3, len: 4, packed: true }
    }

    #[test]
    fn pieces_whose_object_is_gone_are_forgotten() {
        let path = std::env::temp_dir().join(format!("backupd-state-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut state = State::open(&path).unwrap();
        state
            .add_pieces(&[
                ("a".into(), located("p1")),
                ("b".into(), located("p2")),
                ("c".into(), located("o3")),
            ])
            .unwrap();
        state.set_big_blob("big", &["c".into()]).unwrap();
        state.set_big_blob("other", &["b".into()]).unwrap();
        assert_eq!(state.piece("a").unwrap(), Some(located("p1")));

        let kept: HashSet<String> = ["p2".to_string()].into();
        assert_eq!(state.keep_only(&kept).unwrap(), 2);
        assert_eq!(state.piece("a").unwrap(), None);
        assert!(state.piece("b").unwrap().is_some());
        assert_eq!(state.big_blob("big").unwrap(), None, "its part went");
        assert_eq!(state.big_blob("other").unwrap(), Some(vec!["b".to_string()]));

        state.set_setting("limit", &5u64).unwrap();
        state.add_run(1, &serde_json::json!({"n": 1})).unwrap();
        state.add_run(2, &serde_json::json!({"n": 2})).unwrap();
        drop(state);
        let mut state = State::open(&path).unwrap();
        assert_eq!(state.setting::<u64>("limit").unwrap(), Some(5));
        assert_eq!(state.last_run::<serde_json::Value>().unwrap().unwrap()["n"], 2);
        state.forget_uploads().unwrap();
        assert_eq!(state.piece("b").unwrap(), None);
        assert_eq!(state.setting::<u64>("limit").unwrap(), Some(5), "settings stay");
        drop(state);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
