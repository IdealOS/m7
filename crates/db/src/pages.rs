//! What the system writes down about a PDF, which goes when the PDF does.
//!
//! A `Document`'s words are documents of their own, a `DocumentText` for each page, and
//! a `DocumentOcr` says what was read from its pictures. Each device makes its own, and
//! the user never sees or deletes one. So while a `Document` is deleted, search leaves
//! its pages out (see `find`), and undoing the delete needs nothing more; erased, it
//! takes them with it, or its words could still be read.

use rusqlite::{Connection, Transaction, params};

use crate::{Result, Store};

/// Document `id`'s pages and what was read of them: their rows and ids.
pub(crate) fn of(conn: &Connection, id: &str) -> Result<Vec<(i64, String)>> {
    Ok(conn
        .prepare_cached(
            "SELECT d.doc, d.id FROM links l JOIN documents d ON d.doc = l.src
             WHERE l.dst = ?1 AND l.path = 'document' AND d.type IN ('DocumentText', 'DocumentOcr')",
        )?
        .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Erase document `id`'s pages, from this device only. Returns their ids.
pub(crate) fn erase(tx: &Transaction, id: &str) -> Result<Vec<String>> {
    of(tx, id)?.into_iter().map(|(row, page)| crate::erase::remove(tx, row, true).map(|()| page)).collect()
}

impl Store {
    /// `ids`, and those of the pages of each that's a PDF: what to give [`crate::erase()`].
    pub fn with_pages(&self, ids: &[String]) -> Result<Vec<String>> {
        let mut all = ids.to_vec();
        for id in ids {
            all.extend(of(&self.conn, id)?.into_iter().map(|(_, page)| page));
        }
        Ok(all)
    }
}
