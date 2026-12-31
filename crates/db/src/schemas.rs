//! System schemas: the common document types (`schemas/*.json`), checked on write.
//!
//! Documents are schemaless, except that a document of a system type must match
//! its schema. Unknown fields are always allowed, so apps can add their own.
//!
//! The schemas use a small subset of JSON Schema, which this module checks itself
//! rather than pulling in a full validator: `type`, `properties`, `required`,
//! `items`, `enum`, `const`, `anyOf`, `minimum`/`maximum`, `minLength`/`maxLength`,
//! `minItems`/`maxItems`, `$defs` with local `$ref`, and annotations (`title`,
//! `description`, `format`, `default`, `examples`). Two keywords are our own:
//! `x-kind` (`"link"` or `"blob"`) says a value is `{"$link": id}` or
//! `{"$blob": hash}`, and a schema's top-level `x-indexes` lists the fields that
//! get an expression index of the type's documents, and `x-text` those that are collaborative text from the
//! start (see [`crate::loro_json`]). A schema using anything else fails to load (a test
//! loads them all), so a keyword can't be silently ignored.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use protocol::db::valid_type;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde_json::{Map, Value};

use crate::Result;
use crate::query::json_path;
use crate::refs::{BLOB, LINK, valid_hash};

/// The system schemas, by type name. Each file's name is its type.
const FILES: &[(&str, &str)] = &[
    ("Album", include_str!("../../../schemas/Album.json")),
    ("App", include_str!("../../../schemas/App.json")),
    ("Bookmark", include_str!("../../../schemas/Bookmark.json")),
    ("Calendar", include_str!("../../../schemas/Calendar.json")),
    ("ChatAccount", include_str!("../../../schemas/ChatAccount.json")),
    ("Contact", include_str!("../../../schemas/Contact.json")),
    ("Conversation", include_str!("../../../schemas/Conversation.json")),
    ("Document", include_str!("../../../schemas/Document.json")),
    ("DocumentOcr", include_str!("../../../schemas/DocumentOcr.json")),
    ("DocumentText", include_str!("../../../schemas/DocumentText.json")),
    ("Email", include_str!("../../../schemas/Email.json")),
    ("Event", include_str!("../../../schemas/Event.json")),
    ("Feed", include_str!("../../../schemas/Feed.json")),
    ("FeedItem", include_str!("../../../schemas/FeedItem.json")),
    ("Image", include_str!("../../../schemas/Image.json")),
    ("JellyfinItem", include_str!("../../../schemas/JellyfinItem.json")),
    ("JellyfinServer", include_str!("../../../schemas/JellyfinServer.json")),
    ("Label", include_str!("../../../schemas/Label.json")),
    ("MailAccount", include_str!("../../../schemas/MailAccount.json")),
    ("Message", include_str!("../../../schemas/Message.json")),
    ("PageVisit", include_str!("../../../schemas/PageVisit.json")),
    ("Palette", include_str!("../../../schemas/Palette.json")),
    ("Playlist", include_str!("../../../schemas/Playlist.json")),
    ("SentFile", include_str!("../../../schemas/SentFile.json")),
    ("Setting", include_str!("../../../schemas/Setting.json")),
    ("Sound", include_str!("../../../schemas/Sound.json")),
    ("SheetFile", include_str!("../../../schemas/SheetFile.json")),
    ("SpellingWord", include_str!("../../../schemas/SpellingWord.json")),
    ("StyleSheet", include_str!("../../../schemas/StyleSheet.json")),
    ("TextDocument", include_str!("../../../schemas/TextDocument.json")),
    ("Thread", include_str!("../../../schemas/Thread.json")),
    ("Track", include_str!("../../../schemas/Track.json")),
    ("Video", include_str!("../../../schemas/Video.json")),
    ("WordFile", include_str!("../../../schemas/WordFile.json")),
];

const KEYWORDS: &[&str] = &[
    "type",
    "properties",
    "required",
    "items",
    "enum",
    "const",
    "anyOf",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "$ref",
    "x-kind",
    "additionalProperties",
];
const ANNOTATIONS: &[&str] = &["title", "description", "format", "default", "examples"];
const TOP_LEVEL: &[&str] = &["$schema", "$id", "$defs", "x-indexes", "x-bodies", "x-text"];

/// One system schema.
#[derive(Debug)]
pub struct Schema {
    pub name: String,
    /// The schema as written, for clients that want to show or check it.
    pub json: Value,
    /// Fields with an expression index.
    pub indexes: Vec<String>,
    /// Top-level fields too large to keep in the JSON copy (see [`crate::bodies`]).
    pub bodies: Vec<String>,
    /// Top-level string fields that are always collaborative text, so edits made
    /// apart merge.
    pub text: Vec<String>,
}

static SCHEMAS: OnceLock<BTreeMap<String, Schema>> = OnceLock::new();

/// Every system schema, by type name.
pub fn all() -> &'static BTreeMap<String, Schema> {
    SCHEMAS.get_or_init(|| {
        FILES
            .iter()
            .map(|(name, text)| {
                let schema = load(name, text).unwrap_or_else(|e| panic!("schemas/{name}.json: {e}"));
                (name.to_string(), schema)
            })
            .collect()
    })
}

/// The system schema for documents of `doc_type`, if it has one.
pub fn get(doc_type: &str) -> Option<&'static Schema> {
    all().get(doc_type)
}

/// The text fields of the to-do apps' types, which have no system schema.
const TODO_TEXTS: [(&str, &[&str]); 3] =
    [("Todo", &["title", "notes"]), ("Project", &["title", "notes"]), ("Area", &["title"])];

/// The fields of `doc_type` whose objects and arrays a document holds as one plain
/// value each, set whole by the last writer: its `x-bodies`, which are written
/// once and never merged.
pub fn whole_fields(doc_type: &str) -> &'static [String] {
    get(doc_type).map_or(&[], |s| s.bodies.as_slice())
}

/// The fields of `doc_type` that are always collaborative text.
pub fn text_fields(doc_type: &str) -> &'static [String] {
    static TODO: OnceLock<BTreeMap<&str, Vec<String>>> = OnceLock::new();
    let todo = || TODO_TEXTS.iter().map(|(t, fields)| (*t, fields.iter().map(|f| f.to_string()).collect()));
    match get(doc_type) {
        Some(s) => &s.text,
        None => TODO.get_or_init(|| todo().collect()).get(doc_type).map_or(&[], Vec::as_slice),
    }
}

/// Parse and check one schema file.
pub fn load(name: &str, text: &str) -> std::result::Result<Schema, String> {
    let json: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let Value::Object(top) = &json else { return Err("a schema is an object".into()) };
    if top.get("title").and_then(Value::as_str) != Some(name) {
        return Err(format!("its title must be its type name, {name}"));
    }
    if top.get("type").and_then(Value::as_str) != Some("object") {
        return Err("a document schema has \"type\": \"object\"".into());
    }
    let defs = match top.get("$defs") {
        None => Map::new(),
        Some(Value::Object(d)) => d.clone(),
        Some(_) => return Err("$defs is an object".into()),
    };
    check(&json, "", &defs, true)?;
    for (k, def) in &defs {
        check(def, &format!("$defs/{k}"), &defs, false)?;
    }
    let paths = |key: &str| match top.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(fields)) => fields
            .iter()
            .map(|f| {
                let f = f.as_str().ok_or(format!("{key} lists field paths"))?;
                json_path(f).map_err(|e| e.to_string())?;
                Ok(f.to_owned())
            })
            .collect::<std::result::Result<Vec<String>, String>>(),
        Some(_) => Err(format!("{key} lists field paths")),
    };
    let (indexes, bodies, text) = (paths("x-indexes")?, paths("x-bodies")?, paths("x-text")?);
    for (key, fields) in [("x-bodies", &bodies), ("x-text", &text)] {
        if let Some(f) =
            fields.iter().find(|f| f.contains('.') || f.starts_with(|c: char| c.is_ascii_digit()))
        {
            return Err(format!("{key} lists top-level fields, not {f}"));
        }
    }
    Ok(Schema { name: name.into(), json, indexes, bodies, text })
}

/// Fail on keywords this module doesn't implement, and on malformed ones.
fn check(s: &Value, at: &str, defs: &Map<String, Value>, top: bool) -> std::result::Result<(), String> {
    let Value::Object(o) = s else { return Err(format!("{at}: a schema is an object")) };
    for (k, v) in o {
        let known = KEYWORDS.contains(&k.as_str())
            || ANNOTATIONS.contains(&k.as_str())
            || (top && TOP_LEVEL.contains(&k.as_str()));
        if !known {
            return Err(format!("{at}: unsupported keyword {k}"));
        }
        match k.as_str() {
            "properties" => {
                let Value::Object(props) = v else { return Err(format!("{at}: properties is an object")) };
                for (name, p) in props {
                    check(p, &format!("{at}/{name}"), defs, false)?;
                }
            }
            "items" | "additionalProperties" if v.is_object() => check(v, &format!("{at}/{k}"), defs, false)?,
            "anyOf" => {
                let Value::Array(alts) = v else { return Err(format!("{at}: anyOf is a list")) };
                for (i, alt) in alts.iter().enumerate() {
                    check(alt, &format!("{at}/anyOf/{i}"), defs, false)?;
                }
            }
            "$ref" => {
                let target = v.as_str().and_then(|r| r.strip_prefix("#/$defs/"));
                if !target.is_some_and(|t| defs.contains_key(t)) {
                    return Err(format!("{at}: $ref must name one of this schema's $defs"));
                }
            }
            "x-kind" if v != "link" && v != "blob" => {
                return Err(format!("{at}: x-kind is \"link\" or \"blob\""));
            }
            _ => {}
        }
    }
    Ok(())
}

impl Schema {
    /// Check `data` against this schema; the error says where it doesn't match.
    pub fn validate(&self, data: &Value) -> std::result::Result<(), String> {
        let defs = self.json.get("$defs").and_then(Value::as_object);
        validate(&self.json, data, "", defs)
    }
}

fn validate(
    s: &Value,
    v: &Value,
    at: &str,
    defs: Option<&Map<String, Value>>,
) -> std::result::Result<(), String> {
    let field = || if at.is_empty() { "the document".to_owned() } else { at.to_owned() };
    let Value::Object(s) = s else { return Ok(()) };
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        let name = r.trim_start_matches("#/$defs/");
        if let Some(def) = defs.and_then(|d| d.get(name)) {
            validate(def, v, at, defs)?;
        }
    }
    if let Some(kind) = s.get("x-kind").and_then(Value::as_str) {
        let (key, ok): (&str, fn(&str) -> bool) =
            if kind == "link" { (LINK, |id| !id.is_empty()) } else { (BLOB, valid_hash) };
        let good =
            v.as_object().is_some_and(|o| o.len() == 1 && o.get(key).and_then(Value::as_str).is_some_and(ok));
        if !good {
            return Err(format!("{} must be a {kind}: {{\"{key}\": ...}}", field()));
        }
    }
    if let Some(t) = s.get("type") {
        let types: Vec<&str> = match t {
            Value::String(t) => vec![t.as_str()],
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !types.iter().any(|t| has_type(v, t)) {
            return Err(format!("{} must be {}", field(), types.join(" or ")));
        }
    }
    if let Some(Value::Array(allowed)) = s.get("enum")
        && !allowed.contains(v)
    {
        return Err(format!("{} must be one of {}", field(), Value::Array(allowed.clone())));
    }
    if let Some(c) = s.get("const")
        && c != v
    {
        return Err(format!("{} must be {c}", field()));
    }
    if let Some(Value::Array(alts)) = s.get("anyOf")
        && !alts.iter().any(|alt| validate(alt, v, at, defs).is_ok())
    {
        return Err(format!("{} matches none of the allowed shapes", field()));
    }
    if let Some(n) = v.as_f64() {
        if let Some(min) = s.get("minimum").and_then(Value::as_f64)
            && n < min
        {
            return Err(format!("{} must be at least {min}", field()));
        }
        if let Some(max) = s.get("maximum").and_then(Value::as_f64)
            && n > max
        {
            return Err(format!("{} must be at most {max}", field()));
        }
    }
    let count = |key: &str| s.get(key).and_then(Value::as_u64).map(|n| n as usize);
    let within = |len: usize, what: &str| -> std::result::Result<(), String> {
        if let Some(min) = count(&format!("min{what}"))
            && len < min
        {
            return Err(format!("{} is too short (at least {min})", field()));
        }
        if let Some(max) = count(&format!("max{what}"))
            && len > max
        {
            return Err(format!("{} is too long (at most {max})", field()));
        }
        Ok(())
    };
    match v {
        Value::String(text) => within(text.chars().count(), "Length")?,
        Value::Array(items) => {
            within(items.len(), "Items")?;
            if let Some(item) = s.get("items") {
                for (i, x) in items.iter().enumerate() {
                    validate(item, x, &join(at, &i.to_string()), defs)?;
                }
            }
        }
        Value::Object(o) => {
            if let Some(Value::Array(required)) = s.get("required") {
                for name in required.iter().filter_map(Value::as_str) {
                    if !o.contains_key(name) {
                        return Err(format!("{} is required", join(at, name)));
                    }
                }
            }
            let props = s.get("properties").and_then(Value::as_object);
            for (k, x) in o {
                match props.and_then(|p| p.get(k)) {
                    Some(p) => validate(p, x, &join(at, k), defs)?,
                    // Unknown fields are allowed unless additionalProperties says otherwise.
                    None => match s.get("additionalProperties") {
                        Some(Value::Bool(false)) => return Err(format!("{} isn't allowed", join(at, k))),
                        Some(extra @ Value::Object(_)) => validate(extra, x, &join(at, k), defs)?,
                        _ => {}
                    },
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn has_type(v: &Value, t: &str) -> bool {
    match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "null" => v.is_null(),
        _ => false,
    }
}

fn join(at: &str, key: &str) -> String {
    if at.is_empty() { key.to_owned() } else { format!("{at}.{key}") }
}

/// An expression index on `doc_json` for one `x-indexes` field. Each is on
/// `(type, field)`, the shape the query compiler's SQL can use, and holds the
/// documents of the types whose schema lists the field (`Email` and `Thread` both
/// list `date`), named for the field alone. Over every document, a new one was
/// added to the indexes of all the fields it hasn't got too: 50 of the 67 pages
/// that one chat message wrote.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Index {
    /// `schema_<field>`, dots made underscores.
    pub name: String,
    /// The field's JSON path, as the query compiler writes it.
    path: String,
    /// The types it holds, in order.
    pub types: Vec<String>,
}

impl Index {
    /// The index for `field`, a path `x-indexes` may list, of documents of `types`.
    pub fn for_field(field: &str, types: &[&str]) -> Result<Index> {
        if types.is_empty() || !types.iter().all(|t| valid_type(t)) {
            return Err(crate::Error::Invalid(format!("not document types: {types:?}")));
        }
        let mut types: Vec<String> = types.iter().map(|t| (*t).to_owned()).collect();
        types.sort();
        types.dedup();
        Ok(Index { name: format!("schema_{}", field.replace('.', "_")), path: json_path(field)?, types })
    }

    /// The SQL that makes it, as `sqlite_master` keeps it.
    ///
    /// SQLite uses a partial index for a query whose terms imply its condition. It sees
    /// that `type = 'Email'` implies one side of an `OR`, but not an `IN`.
    fn sql(&self) -> String {
        // Names and paths are checked identifiers, so they're safe to place in SQL.
        format!(
            "CREATE INDEX \"{}\" ON doc_json (type, json_extract(json, '{}')) WHERE {}",
            self.name,
            self.path,
            self.holds()
        )
    }

    /// The condition for the documents it holds. Types are checked identifiers too.
    fn holds(&self) -> String {
        self.types.iter().map(|t| format!("type = '{t}'")).collect::<Vec<_>>().join(" OR ")
    }
}

/// The indexes the system schemas ask for, one per field, in name order.
pub fn wanted() -> Result<Vec<Index>> {
    let mut fields: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, schema) in all() {
        for field in &schema.indexes {
            fields.entry(field).or_default().push(name);
        }
    }
    let mut indexes: Vec<Index> =
        fields.iter().map(|(field, types)| Index::for_field(field, types)).collect::<Result<_>>()?;
    indexes.sort();
    Ok(indexes)
}

/// The schema indexes there are, by name, each with the SQL that made it.
fn existing(conn: &Connection) -> Result<Vec<(String, String)>> {
    let sql = "SELECT name, sql FROM sqlite_master
         WHERE type = 'index' AND tbl_name = 'doc_json' AND name LIKE 'schema\\_%' ESCAPE '\\'";
    Ok(conn.prepare(sql)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
}

/// Drop the schema indexes `wanted` doesn't list (cheap), and return the ones it
/// lists that don't exist yet, or hold other types than it says. Those still answer
/// queries. Building reads every document, so the caller decides when (see
/// [`build_index`]).
pub fn prune_indexes(conn: &Connection, wanted: &[Index]) -> Result<Vec<Index>> {
    let existing = existing(conn)?;
    for (name, _) in existing.iter().filter(|(n, _)| !wanted.iter().any(|i| i.name == *n)) {
        conn.execute_batch(&format!("DROP INDEX \"{name}\""))?;
    }
    let is = |i: &Index| existing.iter().any(|(name, sql)| *name == i.name && *sql == i.sql());
    Ok(wanted.iter().filter(|i| !is(i)).cloned().collect())
}

/// Build `index`, in the place of an older one with its name, if it isn't there as it
/// should be. This is one write transaction: it holds the database's write lock until
/// every document has been read (minutes, for a big mail database on an SD card).
/// Readers on other connections carry on meanwhile (WAL), with the older one, but
/// writers wait or fail as busy.
pub fn build_index(conn: &Connection, index: &Index) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if !existing(&tx)?.iter().any(|(name, sql)| *name == index.name && *sql == index.sql()) {
        tx.execute_batch(&format!("DROP INDEX IF EXISTS \"{}\"; {};", index.name, index.sql()))?;
    }
    Ok(tx.commit()?)
}

/// A connection of its own to a store's file, to build its missing indexes on
/// while the store keeps answering (see [`crate::Store::index_builder`]).
pub struct IndexBuilder {
    pub(crate) conn: Connection,
}

impl IndexBuilder {
    /// Whether an older index with `index`'s name answers queries until it's built, so
    /// that there's no hurry.
    pub fn replaces(&self, index: &Index) -> Result<bool> {
        Ok(existing(&self.conn)?.iter().any(|(name, _)| *name == index.name))
    }

    /// Read what building `index` reads, without holding up writes. If all that fits in
    /// memory, building it takes about as long as doing this a second time.
    pub fn read_ahead(&self, index: &Index) -> Result<()> {
        let sql = format!(
            "SELECT count(json_extract(json, '{}')) FROM doc_json NOT INDEXED WHERE {}",
            index.path,
            index.holds()
        );
        Ok(self.conn.query_row(&sql, [], |_| Ok(()))?)
    }

    /// [`build_index`] on this connection. [`crate::Error::Busy`] if the store
    /// kept the write lock for the whole busy timeout.
    pub fn build(&self, index: &Index) -> Result<()> {
        build_index(&self.conn, index)
    }
}

/// Make `doc_json`'s expression indexes match the schemas' `x-indexes` now: drop
/// the ones no schema lists and build the missing ones, however long that takes.
pub fn sync_indexes(conn: &Connection) -> Result<()> {
    for index in prune_indexes(conn, &wanted()?)? {
        build_index(conn, &index)?;
    }
    Ok(())
}
