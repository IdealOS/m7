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
//! Writes keep the bodies apart only in a database that has [`SPLIT`] set. Nothing
//! sets it yet. Such a database is also schema version [`VERSION`], which a build
//! from before this module refuses to open: it would show emails without bodies.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value};

use crate::{Error, MAX_DOC_BYTES, Result, invalid, schemas};

/// The schema version of a database that may keep bodies apart.
pub(crate) const VERSION: i64 = 12;

/// The `meta` key that says documents are written with their bodies apart.
pub(crate) const SPLIT: &str = "bodies_split";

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
fn unpack(packed: &[u8]) -> Result<String> {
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
