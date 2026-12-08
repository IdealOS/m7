//! Cached blobs: copies of things fetched from elsewhere (pictures from the
//! web in feed items and emails), kept a while and then let go.
//!
//! A cached blob is an ordinary blob in the blob store, but documents don't
//! refer to it with `{"$blob": hash}`, which would keep it for as long as the
//! document or any version of it in history does. They hold its hash as a
//! plain string, and the service that stored it records which document it's
//! for and until when ([`Store::cache_blob`]). So undo history never keeps a
//! cached blob, and nothing about one is checked when a document is written:
//! once it's gone, a document naming it shows what it would before it was
//! fetched (a box, for a picture) until the service fetches it again.
//!
//! Each entry expires: [`Store::expire_cache`] (run with history compaction)
//! forgets those past it, and [`Store::clear_cache`] forgets all of them, as
//! when the user wants the space back. A blob is deleted once no entry and no
//! document or kept version needs it; one a document also refers to with
//! `$blob` stays. An app may read a cached blob if it may read a document the
//! blob is for.

use rusqlite::{OptionalExtension, params};

use crate::refs::valid_hash;
use crate::{Error, Result, Store};

/// How many cached blobs there are, and their bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub blobs: u64,
    pub bytes: u64,
}

impl Store {
    /// Keep blob `hash` (already stored) as a cached copy for document `doc`
    /// until `expires` (ms since the epoch). Caching it again, for this
    /// document or another, keeps it until the later of the two.
    pub fn cache_blob(&mut self, hash: &str, doc: &str, expires: i64) -> Result<()> {
        if !valid_hash(hash) {
            return Err(Error::Invalid(format!("not a blob hash: {hash:?}")));
        }
        if doc.is_empty() || doc.len() > 128 {
            return Err(Error::Invalid("a cached blob is for a document, by its id".into()));
        }
        let tx = self.conn.transaction()?;
        let known = tx.query_row("SELECT 1 FROM blobs WHERE hash = ?1", [hash], |_| Ok(())).optional()?;
        if known.is_none() {
            return Err(Error::NotFound(format!("blob {hash}")));
        }
        tx.execute(
            "INSERT INTO cache (hash, expires) VALUES (?1, ?2)
             ON CONFLICT (hash) DO UPDATE SET expires = max(expires, excluded.expires)",
            params![hash, expires],
        )?;
        tx.execute("INSERT OR IGNORE INTO cache_refs (hash, doc) VALUES (?1, ?2)", params![hash, doc])?;
        tx.commit()?;
        Ok(())
    }

    /// The live documents cached blob `hash` is for.
    pub fn cache_docs(&self, hash: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT r.doc FROM cache_refs r JOIN documents d ON d.id = r.doc
             WHERE r.hash = ?1 AND d.deleted IS NULL ORDER BY d.doc",
        )?;
        Ok(stmt.query_map([hash], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The cached blobs, and their bytes.
    pub fn cache_usage(&self) -> Result<CacheUsage> {
        Ok(self.conn.query_row(
            "SELECT count(*), IFNULL(sum(b.size), 0) FROM cache c JOIN blobs b ON b.hash = c.hash",
            [],
            |r| Ok(CacheUsage { blobs: r.get::<_, i64>(0)? as u64, bytes: r.get::<_, i64>(1)? as u64 }),
        )?)
    }

    /// Which of `hashes` aren't stored (any more).
    pub fn missing_blobs(&self, hashes: &[String]) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT 1 FROM blobs WHERE hash = ?1")?;
        let mut out = Vec::new();
        for h in hashes {
            if stmt.query_row([h], |_| Ok(())).optional()?.is_none() {
                out.push(h.clone());
            }
        }
        Ok(out)
    }

    /// Forget the cache entries that expired by `now`. Returns the blobs that
    /// nothing needs any more, which are forgotten too: the caller deletes
    /// their files.
    pub fn expire_cache(&mut self, now: i64) -> Result<Vec<(String, u64)>> {
        let tx = self.conn.transaction()?;
        let expired: Vec<String> = tx
            .prepare("SELECT hash FROM cache WHERE expires <= ?1")?
            .query_map([now], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut gone = Vec::new();
        for hash in expired {
            tx.execute("DELETE FROM cache_refs WHERE hash = ?1", [&hash])?;
            tx.execute("DELETE FROM cache WHERE hash = ?1", [&hash])?;
            let size: Option<i64> = tx
                .query_row(
                    "DELETE FROM blobs WHERE hash = ?1
                        AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE hash = ?1)
                        AND NOT EXISTS (SELECT 1 FROM version_blobs WHERE hash = ?1)
                     RETURNING size",
                    [&hash],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(size) = size {
                gone.push((hash, size as u64));
            }
        }
        tx.commit()?;
        Ok(gone)
    }

    /// Forget every cache entry (see [`Store::expire_cache`]).
    pub fn clear_cache(&mut self) -> Result<Vec<(String, u64)>> {
        self.expire_cache(i64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};

    use crate::Store;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn hash(c: char) -> String {
        c.to_string().repeat(64)
    }

    #[test]
    fn cached_blobs_expire_and_history_never_keeps_them() {
        let mut s = Store::open_in_memory().unwrap();
        let (pic, logo) = (hash('a'), hash('b'));
        s.add_blob(&pic, 1000).unwrap();
        s.add_blob(&logo, 50).unwrap();
        let item = s.create("Note", &obj(json!({"images": {"https://x.example/a.png": pic}})), "t").unwrap();
        s.cache_blob(&pic, &item.id, 100).unwrap();
        s.cache_blob(&logo, &item.id, 100).unwrap();
        // Cached again for later: kept till the later time.
        s.cache_blob(&logo, "other-doc", 300).unwrap();
        assert!(s.cache_blob(&hash('c'), &item.id, 100).is_err(), "only a stored blob");
        assert_eq!(s.cache_usage().unwrap(), super::CacheUsage { blobs: 2, bytes: 1050 });
        assert_eq!(s.cache_docs(&pic).unwrap(), std::slice::from_ref(&item.id));

        // Changing the document (its history now holds the hash) keeps nothing.
        s.update(&item.id, &obj(json!({"read": true})), "t").unwrap();
        let gone = s.expire_cache(200).unwrap();
        assert_eq!(gone, [(pic.clone(), 1000)]);
        assert_eq!(s.missing_blobs(&[pic.clone(), logo.clone()]).unwrap(), std::slice::from_ref(&pic));
        assert!(s.cache_docs(&pic).unwrap().is_empty());
        // And the document can still be written, naming a blob that's gone.
        s.update(&item.id, &obj(json!({"read": false})), "t").unwrap();

        // A blob a document refers to as `$blob` stays when its entry goes.
        s.update(&item.id, &obj(json!({"attachment": {"$blob": logo}})), "t").unwrap();
        assert!(s.clear_cache().unwrap().is_empty());
        assert_eq!(s.cache_usage().unwrap(), super::CacheUsage::default());
        assert!(s.missing_blobs(std::slice::from_ref(&logo)).unwrap().is_empty());
    }
}
