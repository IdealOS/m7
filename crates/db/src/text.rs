//! Documents as JSON text, read one at a time.
//!
//! A parsed email takes some 20 times the memory its text does (a page tree is
//! thousands of small objects), and an answer only turns it back into text. So
//! results that may hold many documents are made here from the stored text, and
//! only their top-level fields are told apart: 500 whole emails parsed took
//! 568 MB, on a Pi with 300 free.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use protocol::db::Query;
use rusqlite::Row;
use serde::Serialize;
use serde_json::Value;
use serde_json::value::RawValue;

use crate::{Error, Result, Store, bodies, invalid, query};

/// A [`protocol::db::Doc`] whose fields are still text. It serializes as one does.
#[derive(Serialize)]
pub(crate) struct TextDoc<'a> {
    pub id: &'a str,
    #[serde(rename = "type")]
    doc_type: &'a str,
    created: i64,
    updated: i64,
    data: Fields<'a>,
}

/// A document's top-level fields, each its JSON.
pub(crate) type Fields<'a> = BTreeMap<String, &'a RawValue>;

/// The top-level fields of `json`, which is checked to be JSON throughout: text that
/// isn't would make the bus drop dbd's connection.
pub(crate) fn fields(json: &str) -> Option<Fields<'_>> {
    serde_json::from_str(json).ok()
}

impl TextDoc<'_> {
    pub(crate) fn json(&self) -> String {
        serde_json::to_string(self).expect("documents serialize")
    }

    /// What has to stay the same for the document to keep its place in `q`'s order
    /// (ties go by row number, which stays): `None` if that can't be told, as for
    /// lists and objects, which are ordered as text.
    pub(crate) fn place(&self, q: &Query) -> Option<u64> {
        let mut h = DefaultHasher::new();
        for key in q.order_by.iter().filter(|key| !key.0.starts_with('$')) {
            let mut parts = key.0.split('.');
            let top: Option<Value> = match parts.next().and_then(|f| self.data.get(f)) {
                Some(json) => serde_json::from_str(json.get()).ok()?,
                None => None,
            };
            let value = parts.try_fold(top.as_ref(), |v, part| {
                Some(match v? {
                    Value::Array(items) => part.parse::<usize>().ok().and_then(|i| items.get(i)),
                    v => v.get(part),
                })
            });
            match value.flatten() {
                Some(Value::Array(_) | Value::Object(_)) => return None,
                v => v.map(Value::to_string).hash(&mut h),
            }
        }
        Some(h.finish())
    }
}

/// `f` of the document in a row with the columns [`query::by_row`] selects for `fields`.
fn read<T>(r: &Row, only: &[String], f: impl FnOnce(TextDoc) -> Result<T>) -> Result<T> {
    let text = |i: usize| -> Result<&str> { Ok(r.get_ref(i)?.as_str().map_err(rusqlite::Error::from)?) };
    let unpacked;
    let mut data = Fields::new();
    if query::picks(only) {
        for (i, field) in only.iter().enumerate() {
            let json = r.get_ref(4 + i)?.as_str_or_null().map_err(rusqlite::Error::from)?;
            let Some(json) = json else { continue };
            match serde_json::from_str(json) {
                Ok(v) => data.insert(field.clone(), v),
                Err(_) => return invalid("a stored JSON copy has a field that isn't JSON"),
            };
        }
    } else {
        let Some(copy) = fields(text(4)?) else { return invalid("a stored JSON copy is not an object") };
        data = copy;
        if let Some(packed) = r.get_ref(5)?.as_blob_or_null().map_err(rusqlite::Error::from)? {
            unpacked = bodies::unpack(packed)?;
            let Some(apart) = fields(&unpacked) else {
                return invalid("a document's stored bodies are not an object");
            };
            for (field, value) in apart {
                data.entry(field).or_insert(value);
            }
        }
        if !only.is_empty() {
            data.retain(|k, _| only.contains(k));
        }
    }
    f(TextDoc { id: text(0)?, doc_type: text(1)?, created: r.get(2)?, updated: r.get(3)?, data })
}

impl Store {
    /// The rows of the documents matching `q`, in its order. Nothing else is read,
    /// since where SQLite has to sort it holds all it selects until it has sorted.
    pub(crate) fn rows(&self, q: &Query) -> Result<Vec<i64>> {
        let c = query::compile_rows(q)?;
        let mut stmt = self.conn.prepare_cached(&c.sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(&c.params), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Call `f` with each document matching `q`, in its order, holding one at a time.
    pub(crate) fn each_text(&self, q: &Query, f: impl FnMut(TextDoc) -> Result<()>) -> Result<()> {
        self.each_text_of(&self.rows(q)?, &q.fields, f)
    }

    /// Call `f` with the documents in `rows`, in turn, with only `fields` (all, if none).
    pub(crate) fn each_text_of(
        &self,
        rows: &[i64],
        fields: &[String],
        mut f: impl FnMut(TextDoc) -> Result<()>,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut stmt = self.conn.prepare_cached(&query::by_row(fields))?;
        for row in rows {
            let mut found = stmt.query([row])?;
            if let Some(r) = found.next()? {
                read(r, fields, &mut f)?;
            }
        }
        Ok(())
    }

    /// [`Store::query`] as the JSON of a [`protocol::db::DocsResult`], or
    /// [`Error::TooBig`] once that comes to more than `most` bytes, without reading
    /// further. It never holds more than that and one document.
    pub fn query_json(&self, q: &Query, most: usize) -> Result<String> {
        let mut out = String::from(r#"{"docs":["#);
        let mut n = 0;
        self.each_text(q, |doc| {
            if n > 0 {
                out.push(',');
            }
            n += 1;
            out.push_str(&doc.json());
            if out.len() + 2 > most { Err(Error::TooBig { most }) } else { Ok(()) }
        })?;
        out.push_str("]}");
        Ok(out)
    }
}
