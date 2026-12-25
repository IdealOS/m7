//! Query filters compiled to SQL over the JSON copies of documents.
//!
//! Two rules keep this safe and fast:
//!
//! - **Values are always bound parameters.** Field paths and the type are the only
//!   text placed in the SQL, and only after [`json_path`] has checked every segment is
//!   an identifier or an index, and `valid_type` the type, so neither can carry SQL.
//! - **Paths are literals,** so `json_extract(doc_json.json, '$.date')` in a query
//!   matches an expression index on the same text (Spike C: 18.8 ms to 0.21 ms). So is
//!   the type, as each index holds only some types: SQLite must know that the query's is
//!   one of them, and for a bound one it would compile the query again on each use.
//!
//! Every column is qualified with its table: inside a `json_each` subquery a bare
//! `json` silently means `json_each`'s hidden column of that name (Spike C).
//!
//! A comparison on a missing field is SQL NULL, which `WHERE`, `AND` and `OR` treat
//! as false, as the filter language wants. Only negation needs care: `$not`, `$ne`
//! and `$nin` wrap their condition in `IFNULL(.., 0)` first, so a missing field
//! counts as "not equal". Positive comparisons stay bare `json_extract(..) = ?`
//! terms, which is the form SQLite's planner can match to an expression index.
//!
//! Links are matched through the `links` table rather than the JSON: `$link` on a
//! field, and `$linksTo` / `$linkedFrom` on the whole document, each become an
//! `EXISTS` over its indexes.

use protocol::db::{DEFAULT_QUERY_LIMIT, Direction, MAX_QUERY_LIMIT, Query, valid_type};
use rusqlite::types::Value as Sql;
use serde_json::{Map, Value};

use crate::{Error, Result, bodies};

/// Deepest nesting of `$and`/`$or`/`$not` and paths a filter may use.
const MAX_DEPTH: usize = 16;
/// Most predicates (fields, operators, `$in` items) one filter may hold.
const MAX_TERMS: usize = 256;
/// Most ids one `$id` list may hold: as many as a query returns. They count as
/// one term, since they're one indexed lookup.
pub(crate) const MAX_ID_LIST: usize = MAX_QUERY_LIMIT as usize;

/// The columns of a [`crate::Store::query`] row before the document's data.
const COLUMNS: &str = "d.id, d.type, d.created, d.updated";
/// Most fields picked out in SQL; asked for more, the whole document is read.
const MAX_PICKED: usize = 64;

pub struct Compiled {
    pub sql: String,
    pub params: Vec<Sql>,
}

/// Whether the fields a query asks for are columns of their own, each its JSON
/// text or NULL if the document hasn't got it, rather than the whole document.
/// SQLite then parses a document's JSON once and only what was asked for is
/// copied out: 50 emails average 55 KB each, and 300 B in a list. Not for a name
/// that isn't an identifier, which a path would have to quote.
pub fn picks(fields: &[String]) -> bool {
    !fields.is_empty()
        && fields.len() <= MAX_PICKED
        && fields.iter().all(|f| !f.contains('.') && json_path(f).is_ok_and(|p| p.starts_with("$.")))
}

/// [`COLUMNS`] and then `fields` as [`picks`] says, or the whole document.
fn columns(fields: &[String]) -> String {
    if !picks(fields) {
        return format!("{COLUMNS}, {}", bodies::whole_columns("doc_json"));
    }
    let mut out = COLUMNS.to_owned();
    for f in fields {
        // `->` gives JSON, telling a null from a missing field and "1" from 1.
        out.push_str(&format!(", {} -> '$.{f}'", bodies::json_with("doc_json", f)));
    }
    out
}

/// The SQL for `q`, selecting the columns [`crate::Store::query`] reads.
pub fn compile(q: &Query) -> Result<Compiled> {
    compile_selecting(q, &columns(&q.fields))
}

/// The SQL for only the row numbers of `q`'s documents, in its order.
pub fn compile_rows(q: &Query) -> Result<Compiled> {
    compile_selecting(q, "doc_json.doc")
}

/// Whether SQLite has to sort every document matching `q` to find its first few:
/// no index gives them in the order of its first key (`$created` and `$updated`
/// have none). Sorting carries what's selected along, so the documents are read
/// after their row numbers are sorted: the newest email by `$created` read the
/// JSON of all 12,000 on the Pi (2.5 s), each being the newest so far.
pub fn sorts(q: &Query) -> bool {
    let schema = crate::schemas::all().get(q.doc_type.as_str());
    let indexed = |field: &str| schema.is_some_and(|s| s.indexes.iter().any(|i| i == field));
    q.order_by.first().is_some_and(|key| !indexed(&key.0))
}

fn compile_selecting(q: &Query, select: &str) -> Result<Compiled> {
    let of_type = of_type(q)?;
    let limit = q.limit.unwrap_or(DEFAULT_QUERY_LIMIT);
    if limit > MAX_QUERY_LIMIT {
        return bad(format!("limit {limit} is over {MAX_QUERY_LIMIT}"));
    }
    let mut c = Compiler { params: Vec::new(), terms: 0 };
    let filter = c.filter(&q.filter, 0)?;
    let mut order = String::new();
    for key in &q.order_by {
        let dir = match key.1 {
            Direction::Asc => "ASC",
            Direction::Desc => "DESC",
        };
        let column = match key.0.as_str() {
            "$updated" => "d.updated".to_owned(),
            "$created" => "d.created".to_owned(),
            field => extract(&json_path(field)?),
        };
        order.push_str(&format!("{column} {dir}, "));
    }
    // Ties go the way of the last key, so an index on that key, which ends in the
    // row number, read forwards or backwards gives this exact order. With ties
    // always ascending, `date DESC` had to be sorted, and for the newest few of
    // the Pi's 12,000 emails SQLite read and sorted all of them (6 s, not 0.3 ms).
    let ties = match q.order_by.last() {
        Some(key) if key.1 == Direction::Desc => "DESC",
        _ => "ASC",
    };
    c.params.push(Sql::Integer(limit.into()));
    c.params.push(Sql::Integer(q.offset.unwrap_or(0).into()));
    let sql = format!(
        "SELECT {select}
         FROM doc_json JOIN documents d ON d.doc = doc_json.doc
         WHERE {of_type} AND {filter}
         ORDER BY {order}doc_json.doc {ties} LIMIT ?{} OFFSET ?{}",
        c.params.len() - 1,
        c.params.len()
    );
    Ok(Compiled { sql, params: c.params })
}

/// The term for documents of `q`'s type.
fn of_type(q: &Query) -> Result<String> {
    if !valid_type(&q.doc_type) {
        return bad(format!("not a document type: {:?}", q.doc_type));
    }
    Ok(format!("doc_json.type = '{}'", q.doc_type))
}

/// SQL counting the documents matching `q`'s type and filter.
pub fn compile_count(q: &Query) -> Result<Compiled> {
    let of_type = of_type(q)?;
    let mut c = Compiler { params: Vec::new(), terms: 0 };
    let filter = c.filter(&q.filter, 0)?;
    let sql = format!(
        "SELECT count(*) FROM doc_json JOIN documents d ON d.doc = doc_json.doc WHERE {of_type} AND {filter}"
    );
    Ok(Compiled { sql, params: c.params })
}

/// SQL that returns a row if any of the documents `rows` (by row number) matches
/// `q`'s type and filter, ignoring its order and limit. Live queries use it to
/// skip re-running when no changed document matches.
pub fn compile_probe(q: &Query, rows: &[i64]) -> Result<Compiled> {
    let mut c = compile_among(q, rows, "1")?;
    c.sql.push_str(" LIMIT 1");
    Ok(c)
}

/// SQL selecting the documents among `rows` (by row number) that match `q`'s type
/// and filter, ignoring its order and limit: their row numbers.
pub fn compile_matching(q: &Query, rows: &[i64]) -> Result<Compiled> {
    compile_among(q, rows, "doc_json.doc")
}

/// SQL for the document in row `?1`, as the columns [`compile`] selects for `fields`.
pub fn by_row(fields: &[String]) -> String {
    let select = columns(fields);
    format!("SELECT {select} FROM doc_json JOIN documents d ON d.doc = doc_json.doc WHERE doc_json.doc = ?1")
}

fn compile_among(q: &Query, rows: &[i64], select: &str) -> Result<Compiled> {
    let of_type = of_type(q)?;
    let mut c = Compiler { params: Vec::new(), terms: 0 };
    let filter = c.filter(&q.filter, 0)?;
    let list = c.bind(Sql::Text(serde_json::to_string(rows).expect("numbers serialize")));
    let sql = format!(
        "SELECT {select} FROM doc_json JOIN documents d ON d.doc = doc_json.doc
         WHERE doc_json.doc IN (SELECT value FROM json_each({list}))
           AND {of_type} AND {filter}"
    );
    Ok(Compiled { sql, params: c.params })
}

/// `text` as an FTS5 query matching documents that contain every word, with each
/// word quoted so query syntax in it (`AND`, `"`, `*`, `:`) is just text. `None`
/// when there are no words.
pub fn fts_words(text: &str) -> Option<String> {
    let words: Vec<String> =
        text.split_whitespace().map(|w| format!("\"{}\"", w.replace('"', "\"\""))).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// A field path (`from.name`, `items.0`) as a JSON path literal (`$.from.name`,
/// `$.items[0]`). Segments must be identifiers or array indexes.
pub fn json_path(field: &str) -> Result<String> {
    let mut path = String::from("$");
    if field.is_empty() || field.split('.').count() > MAX_DEPTH {
        return bad(format!("not a field path: {field:?}"));
    }
    for seg in field.split('.') {
        let ident = seg.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let index = !seg.is_empty() && seg.len() <= 9 && seg.bytes().all(|b| b.is_ascii_digit());
        if ident {
            path.push('.');
            path.push_str(seg);
        } else if index {
            path.push_str(&format!("[{seg}]"));
        } else {
            return bad(format!("not a field path: {field:?} (segments are names or indexes)"));
        }
    }
    Ok(path)
}

/// SQL for the JSON to look `path` up in. For most fields it's the bare column,
/// the form an expression index matches.
fn source(path: &str) -> String {
    let field = path.trim_start_matches("$.").split(['.', '[']).next().unwrap_or_default();
    bodies::json_with("doc_json", field)
}

fn extract(path: &str) -> String {
    format!("json_extract({}, '{path}')", source(path))
}

fn json_type(path: &str) -> String {
    format!("json_type({}, '{path}')", source(path))
}

fn bad<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

struct Compiler {
    params: Vec<Sql>,
    terms: usize,
}

impl Compiler {
    fn bind(&mut self, v: Sql) -> String {
        self.params.push(v);
        format!("?{}", self.params.len())
    }

    fn term(&mut self) -> Result<()> {
        self.terms += 1;
        if self.terms > MAX_TERMS { bad(format!("filter has more than {MAX_TERMS} terms")) } else { Ok(()) }
    }

    /// An object of field conditions and `$and`/`$or`/`$not`, all of which must hold.
    fn filter(&mut self, f: &Map<String, Value>, depth: usize) -> Result<String> {
        if depth > MAX_DEPTH {
            return bad(format!("filter nests deeper than {MAX_DEPTH}"));
        }
        let mut parts = Vec::new();
        for (key, v) in f {
            parts.push(match key.as_str() {
                "$and" | "$or" => {
                    let Value::Array(items) = v else { return bad(format!("{key} takes a list of filters")) };
                    let mut subs = Vec::new();
                    for item in items {
                        let Value::Object(o) = item else {
                            return bad(format!("{key} takes a list of filters"));
                        };
                        subs.push(self.filter(o, depth + 1)?);
                    }
                    let (join, empty) = if key == "$and" { (" AND ", "1") } else { (" OR ", "0") };
                    if subs.is_empty() { empty.to_owned() } else { format!("({})", subs.join(join)) }
                }
                "$not" => {
                    let Value::Object(o) = v else { return bad("$not takes a filter") };
                    not(&self.filter(o, depth + 1)?)
                }
                // Documents with any field linking to the given id.
                "$linksTo" => {
                    self.term()?;
                    let id = self.bind(Sql::Text(link_id(key, v)?));
                    format!(
                        "EXISTS (SELECT 1 FROM links WHERE links.src = doc_json.doc AND links.dst = {id})"
                    )
                }
                // Documents the given document links to.
                "$linkedFrom" => {
                    self.term()?;
                    let id = self.bind(Sql::Text(link_id(key, v)?));
                    format!(
                        "EXISTS (SELECT 1 FROM links JOIN documents src ON src.doc = links.src \
                         WHERE src.id = {id} AND src.deleted IS NULL AND links.dst = d.id)"
                    )
                }
                // Documents created by the given app or service.
                "$createdBy" => {
                    self.term()?;
                    let Value::String(who) = v else {
                        return bad("$createdBy takes an app id or service name");
                    };
                    let who = self.bind(Sql::Text(who.clone()));
                    format!("(d.creator = {who})")
                }
                // When the document was made or last changed: `{"$created": {"$gte": t}}`.
                "$created" | "$updated" => self.time(key, v)?,
                // The document with this id, to follow one document with a live query
                // (a bound text field does), or any of a list of ids.
                "$id" => {
                    self.term()?;
                    match v {
                        Value::String(id) => {
                            let id = self.bind(Sql::Text(id.clone()));
                            format!("(d.id = {id})")
                        }
                        Value::Array(ids) if !ids.is_empty() && ids.len() <= MAX_ID_LIST => {
                            let mut binds = Vec::with_capacity(ids.len());
                            for id in ids {
                                let Value::String(id) = id else {
                                    return bad("$id takes a document id or a list of them");
                                };
                                binds.push(self.bind(Sql::Text(id.clone())));
                            }
                            format!("(d.id IN ({}))", binds.join(", "))
                        }
                        Value::Array(_) => return bad(format!("$id takes 1 to {MAX_ID_LIST} ids")),
                        _ => return bad("$id takes a document id or a list of them"),
                    }
                }
                k if k.starts_with('$') => return bad(format!("unknown filter operator {k}")),
                field => self.field(field, v)?,
            });
        }
        Ok(if parts.is_empty() { "1".into() } else { format!("({})", parts.join(" AND ")) })
    }

    /// One field's condition: a scalar to equal, or an object of operators.
    fn field(&mut self, field: &str, v: &Value) -> Result<String> {
        let path = &json_path(field)?;
        match v {
            Value::Object(ops) if ops.keys().all(|k| k.starts_with('$')) && !ops.is_empty() => {
                let mut parts = Vec::new();
                for (op, arg) in ops {
                    parts.push(if op == "$link" { self.link(field, arg)? } else { self.op(path, op, arg)? });
                }
                Ok(format!("({})", parts.join(" AND ")))
            }
            Value::Object(_) => {
                bad("to match inside an object, use a dotted path (`from.name`) or operators")
            }
            Value::Array(_) => bad("arrays can't be compared; use $contains for membership"),
            scalar => self.equals(path, scalar),
        }
    }

    /// `$created` or `$updated` compared with times in milliseconds since the Unix
    /// epoch, with `$gt`, `$gte`, `$lt` and `$lte`.
    fn time(&mut self, key: &str, v: &Value) -> Result<String> {
        let column = if key == "$created" { "d.created" } else { "d.updated" };
        let usage =
            || format!("{key} takes comparisons with a time in milliseconds, such as {{\"$gte\": 0}}");
        let Value::Object(ops) = v else { return bad(usage()) };
        if ops.is_empty() {
            return bad(usage());
        }
        let mut parts = Vec::new();
        for (op, arg) in ops {
            self.term()?;
            let sym = match op.as_str() {
                "$gt" => ">",
                "$gte" => ">=",
                "$lt" => "<",
                "$lte" => "<=",
                _ => return bad(usage()),
            };
            let Some(t) = arg.as_i64() else { return bad(usage()) };
            let p = self.bind(Sql::Integer(t));
            parts.push(format!("{column} {sym} {p}"));
        }
        Ok(format!("({})", parts.join(" AND ")))
    }

    fn op(&mut self, path: &str, op: &str, arg: &Value) -> Result<String> {
        Ok(match op {
            "$eq" => self.equals(path, scalar(op, arg)?)?,
            "$ne" => not(&self.equals(path, scalar(op, arg)?)?),
            "$gt" | "$gte" | "$lt" | "$lte" => {
                self.term()?;
                let sym = match op {
                    "$gt" => ">",
                    "$gte" => ">=",
                    "$lt" => "<",
                    _ => "<=",
                };
                let types = match arg {
                    Value::Number(_) => "('integer', 'real')",
                    Value::String(_) => "('text')",
                    _ => return bad(format!("{op} compares numbers or strings")),
                };
                let p = self.bind(sql_value(arg));
                format!("({} {sym} {p} AND {} IN {types})", extract(path), json_type(path))
            }
            "$in" | "$nin" => {
                let Value::Array(items) = arg else { return bad(format!("{op} takes a list")) };
                // Strings and numbers as one `IN (...)` each, which SQLite looks up
                // in the field's expression index value by value. As an OR of
                // equalities it read every document of the type instead: maild's
                // `gmailId $in [100 ids]` took 75 s on the Pi (2026-12-10).
                let (mut texts, mut numbers, mut alts) = (Vec::new(), Vec::new(), Vec::new());
                for item in items {
                    match scalar(op, item)? {
                        Value::String(_) => texts.push(item),
                        Value::Number(_) => numbers.push(item),
                        other => {
                            alts.push(self.equals(path, other)?);
                            continue;
                        }
                    }
                    self.term()?;
                }
                for (values, types) in [(texts, "= 'text'"), (numbers, "IN ('integer', 'real')")] {
                    if values.is_empty() {
                        continue;
                    }
                    let ps: Vec<String> = values.into_iter().map(|v| self.bind(sql_value(v))).collect();
                    alts.push(format!(
                        "({} IN ({}) AND {} {types})",
                        extract(path),
                        ps.join(", "),
                        json_type(path)
                    ));
                }
                let any = if alts.is_empty() { "0".to_owned() } else { format!("({})", alts.join(" OR ")) };
                if op == "$in" { any } else { not(&any) }
            }
            "$exists" => {
                self.term()?;
                let Value::Bool(want) = arg else { return bad("$exists takes true or false") };
                format!("({} IS {} NULL)", json_type(path), if *want { "NOT" } else { "" })
            }
            "$contains" => {
                self.term()?;
                let item = scalar(op, arg)?;
                // json_each over a missing path or a non-array yields no rows; qualify
                // every column (json_each has its own hidden `json`).
                let test = self.typed_match("json_each.value", "json_each.type", item);
                format!(
                    "EXISTS (SELECT 1 FROM json_each({}, '{path}') WHERE {} = 'array' AND {test})",
                    source(path),
                    json_type(path)
                )
            }
            other => return bad(format!("unknown operator {other}")),
        })
    }

    /// The field (or, for an array, one of its items) links to the given id.
    fn link(&mut self, field: &str, arg: &Value) -> Result<String> {
        self.term()?;
        let id = self.bind(Sql::Text(link_id("$link", arg)?));
        let exact = self.bind(Sql::Text(field.to_owned()));
        let below = self.bind(Sql::Text(format!("{field}.")));
        Ok(format!(
            "EXISTS (SELECT 1 FROM links WHERE links.src = doc_json.doc AND links.dst = {id} \
             AND (links.path = {exact} OR substr(links.path, 1, length({below})) = {below}))"
        ))
    }

    /// The field equals `v`, with types: `true` never equals `1`. `null` matches a
    /// null or missing field.
    fn equals(&mut self, path: &str, v: &Value) -> Result<String> {
        self.term()?;
        if v.is_null() {
            let t = json_type(path);
            return Ok(format!("({t} IS NULL OR {t} = 'null')"));
        }
        Ok(self.typed_match(&extract(path), &json_type(path), v))
    }

    /// `value_sql = v`, also checking `type_sql` so numbers, strings and booleans
    /// never compare equal to each other. NULL when the value is missing.
    ///
    /// The value is always compared bare (`json_extract(..) = ?`), booleans too (as
    /// SQLite's 1 or 0), since that's the form an expression index matches; the
    /// type check then only sees the rows the index found. Checking a boolean's
    /// type alone read every document of the type.
    fn typed_match(&mut self, value_sql: &str, type_sql: &str, v: &Value) -> String {
        match v {
            Value::Bool(b) => {
                let p = self.bind(sql_value(v));
                format!("({value_sql} = {p} AND {type_sql} = '{}')", if *b { "true" } else { "false" })
            }
            Value::Null => format!("{type_sql} = 'null'"),
            Value::Number(_) => {
                let p = self.bind(sql_value(v));
                format!("({value_sql} = {p} AND {type_sql} IN ('integer', 'real'))")
            }
            _ => {
                let p = self.bind(sql_value(v));
                format!("({value_sql} = {p} AND {type_sql} = 'text')")
            }
        }
    }
}

/// Negate a condition that may be NULL (a missing field): missing counts as false
/// before negating, so it comes out true.
fn not(cond: &str) -> String {
    format!("(NOT IFNULL({cond}, 0))")
}

/// The document id a link operator takes.
fn link_id(op: &str, v: &Value) -> Result<String> {
    match v {
        Value::String(id) if !id.is_empty() => Ok(id.clone()),
        _ => bad(format!("{op} takes a document id")),
    }
}

fn scalar<'a>(op: &str, v: &'a Value) -> Result<&'a Value> {
    match v {
        Value::Array(_) | Value::Object(_) => bad(format!("{op} takes a string, number, boolean or null")),
        v => Ok(v),
    }
}

fn sql_value(v: &Value) -> Sql {
    match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Sql::Text(s.clone()),
        Value::Bool(b) => Sql::Integer(*b as i64),
        _ => Sql::Null,
    }
}
