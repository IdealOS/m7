//! Large fields kept out of the JSON copy.
//!
//! An email's text and page tree are most of its JSON: on the Pi, 98% of 620 MB
//! that anything scanning mail had to step over. The `bodies` table can hold them
//! instead, compressed to about a quarter, for the fields a schema lists in
//! `x-bodies`.
//!
//! Where a field is can differ from row to row: it's in `doc_json` if it's there,
//! and otherwise in the document's `bodies` row, if it has one. So a database being
//! moved from one layout to the other is read right at every step, and one that
//! hasn't been moved just has an empty table. Everything that answers with
//! documents, or filters on their fields, goes through here.
//!
//! Writes keep the bodies apart only in a database that has [`SPLIT`] set. Such a
//! database is also schema version [`VERSION`], which a build from before this
//! module refuses to open: it would show emails without bodies.
//!
//! [`Store::keep_bodies_apart`] starts moving a database either way, and
//! [`Store::move_bodies`] does it a few documents at a time, going on after a
//! restart. Moved back, a database is exactly as it was, version included.
//! Moving changes only where the data is kept: not the documents' history, their
//! times or what live queries answer.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value};

use crate::{Error, MAX_DOC_BYTES, Result, SCHEMA_VERSION, Store, invalid, schemas, write_tx};

/// The schema version of a database that may keep bodies apart.
pub(crate) const VERSION: i64 = 12;

/// The `meta` key that says documents are written with their bodies apart.
pub(crate) const SPLIT: &str = "bodies_split";

/// The `meta` key holding the row a move has got to, while there is one.
const FROM: &str = "bodies_from";

/// Most documents, and about the most bytes of their JSON, one
/// [`Store::move_bodies`] moves. Twenty emails at a time once held the Pi's
/// database for 1.9 s.
pub const BATCH: usize = 8;
pub const BATCH_BYTES: usize = 256 * 1024;

/// How a database keeps bodies: apart or in the JSON copy, and how many documents
/// a move there has still to look at (none, if there is no move).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub apart: bool,
    pub left: Option<u64>,
}

/// `fields` is a JSON object of a document's [`fields`], LZ4 after its length.
pub(crate) const TABLE: &str = "bodies (
    doc    INTEGER PRIMARY KEY REFERENCES documents (doc),
    fields BLOB NOT NULL
) STRICT";

/// The bodies of the document in row `doc`, as SQL.
fn stored(doc: &str) -> String {
    format!("(SELECT bodies.fields FROM bodies WHERE bodies.doc = {doc})")
}

/// The fields some schema lists in `x-bodies`.
pub(crate) fn fields() -> &'static BTreeSet<String> {
    static FIELDS: OnceLock<BTreeSet<String>> = OnceLock::new();
    FIELDS.get_or_init(|| schemas::all().values().flat_map(|s| s.bodies.iter().cloned()).collect())
}

/// SQL for the JSON holding top-level `field` of the row of `doc_json` that `table`
/// names: its JSON copy, unless the field is one that's kept apart and isn't there.
pub(crate) fn json_with(table: &str, field: &str) -> String {
    if !fields().contains(field) {
        return format!("{table}.json");
    }
    let stored = stored(&format!("{table}.doc"));
    format!("IIF(json_type({table}.json, '$.{field}') IS NULL, unpack_bodies({stored}), {table}.json)")
}

/// SQL for a whole document of the row of `doc_json` that `table` names, two
/// columns: its JSON copy and its bodies, for [`whole`].
pub(crate) fn whole_columns(table: &str) -> String {
    format!("{table}.json, {}", stored(&format!("{table}.doc")))
}

/// The document whose [`whole_columns`] are `json` and `bodies`.
pub(crate) fn whole(json: &str, bodies: Option<&[u8]>) -> Result<Map<String, Value>> {
    let Ok(Value::Object(mut data)) = serde_json::from_str(json) else {
        return invalid("a stored JSON copy is not an object");
    };
    if let Some(packed) = bodies {
        let Ok(Value::Object(apart)) = serde_json::from_str(&unpack(packed)?) else {
            return invalid("a document's stored bodies are not an object");
        };
        for (field, value) in apart {
            data.entry(field).or_insert(value);
        }
    }
    Ok(data)
}

fn pack(json: &str) -> Vec<u8> {
    lz4_flex::compress_prepend_size(json.as_bytes())
}

/// The JSON [`pack`] made `packed` of. The length it starts with is checked before
/// memory is set aside for it, since [`crate::sql`] lets a query call this.
pub(crate) fn unpack(packed: &[u8]) -> Result<String> {
    let bad = |why: &str| Error::Invalid(format!("a document's stored bodies can't be read: {why}"));
    let size = packed.first_chunk().map_or(usize::MAX, |n| u32::from_le_bytes(*n) as usize);
    if size > MAX_DOC_BYTES {
        return Err(bad("wrong length"));
    }
    let json = lz4_flex::decompress_size_prepended(packed).map_err(|e| bad(&e.to_string()))?;
    String::from_utf8(json).map_err(|e| bad(&e.to_string()))
}

/// Give `conn` the SQL function `unpack_bodies(fields)`: a `bodies` row's JSON, or
/// NULL for NULL. Every connection that runs this module's SQL needs it.
pub fn add_function(conn: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("unpack_bodies", 1, flags, |ctx| match ctx.get_raw(0) {
        ValueRef::Null => Ok(None),
        ValueRef::Blob(b) => unpack(b).map(Some).map_err(|e| rusqlite::Error::UserFunctionError(e.into())),
        _ => Err(rusqlite::Error::UserFunctionError("unpack_bodies takes a blob".into())),
    })?;
    Ok(())
}

/// Whether documents are written with their bodies apart.
fn splits(conn: &Connection) -> Result<bool> {
    let on: Option<bool> = conn
        .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
        .query_row([SPLIT], |r| r.get(0))
        .optional()?;
    Ok(on == Some(true))
}

/// `data`, a document of type `doc_type`, as its JSON copy and the bodies kept apart
/// from it, if any.
fn split(doc_type: &str, data: &Value) -> (String, Option<Vec<u8>>) {
    let (Some(schema), Value::Object(all)) = (schemas::get(doc_type), data) else {
        return (data.to_string(), None);
    };
    if !schema.bodies.iter().any(|f| all.contains_key(f)) {
        return (data.to_string(), None);
    }
    let (apart, kept): (Map<_, _>, Map<_, _>) =
        all.iter().map(|(k, v)| (k.clone(), v.clone())).partition(|(k, _)| schema.bodies.contains(k));
    (Value::Object(kept).to_string(), Some(pack(&Value::Object(apart).to_string())))
}

/// Write row `row`'s JSON copy, and its bodies where they belong.
pub(crate) fn write(tx: &Transaction, row: i64, doc_type: &str, data: &Value) -> Result<()> {
    let (json, apart) = if splits(tx)? { split(doc_type, data) } else { (data.to_string(), None) };
    store(tx, row, doc_type, &json, apart.as_deref())
}

/// Write row `row` as [`split`] made it.
fn store(tx: &Transaction, row: i64, doc_type: &str, json: &str, apart: Option<&[u8]>) -> Result<()> {
    tx.execute(
        "INSERT INTO doc_json (doc, type, json) VALUES (?1, ?2, ?3)
         ON CONFLICT (doc) DO UPDATE SET json = excluded.json",
        params![row, doc_type, json],
    )?;
    match apart {
        Some(packed) => {
            tx.prepare_cached("INSERT OR REPLACE INTO bodies (doc, fields) VALUES (?1, ?2)")?
                .execute(params![row, packed])?;
        }
        None => delete(tx, row)?,
    }
    Ok(())
}

pub(crate) fn delete(tx: &Transaction, row: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM bodies WHERE doc = ?1")?.execute([row])?;
    Ok(())
}

fn moving_from(conn: &Connection) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT value FROM meta WHERE key = ?1", [FROM], |r| r.get(0)).optional()?)
}

fn set_meta(tx: &Transaction, key: &str, value: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// The types with `x-bodies`, as a JSON array.
fn types() -> String {
    let types: Vec<&str> =
        schemas::all().values().filter(|s| !s.bodies.is_empty()).map(|s| s.name.as_str()).collect();
    serde_json::to_string(&types).expect("strings serialize")
}

impl Store {
    pub fn bodies_layout(&self) -> Result<Layout> {
        let left = match moving_from(&self.conn)? {
            None => None,
            Some(from) => Some(self.conn.query_row(
                "SELECT count(*) FROM doc_json WHERE type IN (SELECT value FROM json_each(?1)) AND doc >= ?2",
                params![types(), from],
                |r| r.get::<_, i64>(0),
            )? as u64),
        };
        Ok(Layout { apart: splits(&self.conn)?, left })
    }

    /// Keep documents' bodies apart from now on, or in the JSON copy again.
    /// [`Store::move_bodies`] then moves the ones there are. Asked for what it does
    /// already, it does nothing; asked for the other while moving, it turns round.
    pub fn keep_bodies_apart(&mut self, apart: bool) -> Result<Layout> {
        let tx = write_tx(&mut self.conn)?;
        if splits(&tx)? != apart {
            set_meta(&tx, SPLIT, apart.into())?;
            set_meta(&tx, FROM, 0)?;
            // At once: from here on some documents may be split. Going back, it's
            // lowered once none is.
            tx.pragma_update(None, "user_version", VERSION)?;
        }
        tx.commit()?;
        self.bodies_layout()
    }

    /// Move the next few documents' bodies to where they're to be kept. Whether
    /// there may be more to move.
    pub fn move_bodies(&mut self) -> Result<bool> {
        let tx = write_tx(&mut self.conn)?;
        let Some(from) = moving_from(&tx)? else { return Ok(false) };
        let apart = splits(&tx)?;
        // By row, however many documents of other types that passes: from the index
        // on types it would sort all that are left, for each batch.
        let rows: Vec<(i64, String)> = tx
            .prepare_cached(
                "SELECT doc, type FROM doc_json
                 WHERE doc >= ?1 AND +type IN (SELECT value FROM json_each(?2)) ORDER BY doc LIMIT ?3",
            )?
            .query_map(params![from, types(), BATCH as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut next = None;
        let mut bytes = 0;
        for (row, doc_type) in rows {
            let (json, stored): (String, Option<Vec<u8>>) = tx
                .prepare_cached(&format!(
                    "SELECT {} FROM doc_json WHERE doc_json.doc = ?1",
                    whole_columns("doc_json")
                ))?
                .query_row([row], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let data = Value::Object(whole(&json, stored.as_deref())?);
            let (want_json, want_stored) =
                if apart { split(&doc_type, &data) } else { (data.to_string(), None) };
            if want_json != json || want_stored != stored {
                // Read back before it replaces what's there.
                if Value::Object(whole(&want_json, want_stored.as_deref())?) != data {
                    return invalid(format!("the document in row {row} wouldn't read back the same"));
                }
                store(&tx, row, &doc_type, &want_json, want_stored.as_deref())?;
            }
            next = Some(row + 1);
            bytes += json.len() + stored.map_or(0, |s| s.len());
            if bytes >= BATCH_BYTES {
                break;
            }
        }
        match next {
            Some(next) => set_meta(&tx, FROM, next)?,
            None => {
                if !apart {
                    if tx.prepare("SELECT 1 FROM bodies")?.exists([])? {
                        return invalid("some bodies belong to no document that can be put back");
                    }
                    tx.execute("DELETE FROM meta WHERE key = ?1", [SPLIT])?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                }
                tx.execute("DELETE FROM meta WHERE key = ?1", [FROM])?;
            }
        }
        tx.commit()?;
        Ok(next.is_some())
    }
}
