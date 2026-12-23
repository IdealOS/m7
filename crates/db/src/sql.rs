//! Read-only SQL over a few document types, for questions the language model
//! turns into SQL (modeld's `write_sql`, then dbd's `sql`), and for the Companion
//! app's queries.
//!
//! The model was trained to write SQLite for three tables (IdealOS/model-training):
//! `emails`, `contacts` and `tracks`. These, and a few more, are views over the live
//! documents of a type, made as TEMP views on the store's own connection. A query
//! may read only those views: an authorizer refuses everything else while it's
//! prepared (other tables, writes, pragmas, attaching), it must be one statement
//! that only reads, it's stopped after [`TIME_LIMIT`], and at most `limit` rows come
//! back.
//!
//! The authorizer tells a view's own reads of the tables behind it by the name of what
//! is reading. A query can give that name to a part of itself (`WITH tracks AS (SELECT
//! json FROM doc_json) ...`), so the names a query uses count for nothing: each view
//! only reads an inner one, whose name ([`inner`]) is random and never shown.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::ValueRef;
use serde_json::Value;

use crate::{Error, Result};

/// How long a query may run.
pub const TIME_LIMIT: Duration = Duration::from_secs(5);

/// The views, by name: the document type each shows, and its SQL. Each `id` is
/// the document's id, so what a query finds can be opened. Names and words
/// compare without case: the model writes 'jazz' for a genre tagged Jazz.
pub const VIEWS: [(&str, &str, &str); 10] = [
    (
        "emails",
        "Email",
        // email_rows (migration 11) keeps these fields of each live email.
        "SELECT (SELECT id FROM documents WHERE documents.doc = e.doc) AS id,
            sender_name COLLATE NOCASE AS sender_name,
            sender_address COLLATE NOCASE AS sender_address,
            subject COLLATE NOCASE AS subject,
            strftime('%Y-%m-%d %H:%M', date / 1000, 'unixepoch', 'localtime') AS date,
            is_read,
            is_starred,
            category COLLATE NOCASE AS category
        FROM email_rows AS e",
    ),
    (
        "contacts",
        "Contact",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.name' COLLATE NOCASE AS name,
            json ->> '$.emails[0].value' COLLATE NOCASE AS email,
            json ->> '$.phones[0].value' AS phone,
            json ->> '$.birthday' AS birthday,
            json ->> '$.addresses[0].city' COLLATE NOCASE AS city
        FROM doc_json AS d WHERE type = 'Contact'",
    ),
    (
        "tracks",
        "Track",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.title' COLLATE NOCASE AS title,
            json ->> '$.artist' COLLATE NOCASE AS artist,
            json ->> '$.album' COLLATE NOCASE AS album,
            json ->> '$.genre' COLLATE NOCASE AS genre,
            CAST(json ->> '$.year' AS INTEGER) AS year,
            CAST(round(json ->> '$.duration') AS INTEGER) AS duration_seconds,
            coalesce(json ->> '$.playCount', 0) AS play_count
        FROM doc_json AS d WHERE type = 'Track'",
    ),
    (
        "photos",
        "Image",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.caption' COLLATE NOCASE AS caption,
            strftime('%Y-%m-%d %H:%M', json ->> '$.taken' / 1000, 'unixepoch', 'localtime') AS taken,
            json ->> '$.camera' COLLATE NOCASE AS camera,
            json ->> '$.width' AS width,
            json ->> '$.height' AS height,
            json ->> '$.location.lat' AS latitude,
            json ->> '$.location.lon' AS longitude,
            json ->> '$.type' AS type
        FROM doc_json AS d WHERE type = 'Image'",
    ),
    (
        "albums",
        "Album",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.name' COLLATE NOCASE AS name,
            coalesce(json_array_length(json, '$.photos'), 0) AS photo_count
        FROM doc_json AS d WHERE type = 'Album'",
    ),
    (
        "pdfs",
        "Document",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.title' COLLATE NOCASE AS title,
            json ->> '$.author' COLLATE NOCASE AS author,
            json ->> '$.subject' COLLATE NOCASE AS subject,
            json ->> '$.summary' COLLATE NOCASE AS summary,
            json ->> '$.pages' AS pages,
            strftime('%Y-%m-%d %H:%M', json ->> '$.created' / 1000, 'unixepoch', 'localtime') AS created,
            (SELECT group_concat(value, ', ') FROM json_each(d.json, '$.tags')) COLLATE NOCASE AS tags
        FROM doc_json AS d WHERE type = 'Document'",
    ),
    (
        "videos",
        "Video",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.title' COLLATE NOCASE AS title,
            CAST(round(json ->> '$.duration') AS INTEGER) AS duration_seconds,
            json ->> '$.width' AS width,
            json ->> '$.height' AS height
        FROM doc_json AS d WHERE type = 'Video'",
    ),
    (
        "playlists",
        "Playlist",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.name' COLLATE NOCASE AS name,
            coalesce(json_array_length(json, '$.tracks'), 0) AS track_count
        FROM doc_json AS d WHERE type = 'Playlist'",
    ),
    (
        "todos",
        "Todo",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.title' COLLATE NOCASE AS title,
            json ->> '$.notes' COLLATE NOCASE AS notes,
            json ->> '$.when' AS day,
            json ->> '$.deadline' AS deadline,
            strftime('%Y-%m-%d %H:%M', json ->> '$.completed' / 1000, 'unixepoch', 'localtime') AS completed,
            (SELECT group_concat(value, ', ') FROM json_each(d.json, '$.tags')) COLLATE NOCASE AS tags
        FROM doc_json AS d WHERE type = 'Todo'",
    ),
    (
        "notes",
        "TextDocument",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.title' COLLATE NOCASE AS title,
            json ->> '$.body' COLLATE NOCASE AS body,
            json ->> '$.format' AS format,
            (SELECT group_concat(value, ', ') FROM json_each(d.json, '$.tags')) COLLATE NOCASE AS tags
        FROM doc_json AS d WHERE type = 'TextDocument'",
    ),
];

pub use protocol::db::SqlResult as SqlRows;

/// The view behind view `name`, the only one that reads documents.
fn inner(name: &str) -> String {
    static SECRET: OnceLock<String> = OnceLock::new();
    format!("{name}_{}", SECRET.get_or_init(|| uuid::Uuid::now_v7().simple().to_string()))
}

/// Make the views, if this connection hasn't yet.
pub(crate) fn make_views(conn: &Connection) -> Result<()> {
    for (name, _, select) in VIEWS {
        let inner = inner(name);
        conn.execute_batch(&format!(
            "CREATE TEMP VIEW IF NOT EXISTS {inner} AS {select};
             CREATE TEMP VIEW IF NOT EXISTS {name} AS SELECT * FROM {inner};"
        ))?;
    }
    Ok(())
}

fn refused(why: impl Into<String>) -> Error {
    Error::Invalid(why.into())
}

/// Run `sql` over the views in `allowed` (some of [`VIEWS`]' names), returning
/// at most `limit` rows. Refused if it reads anything else, isn't one statement
/// that only reads, or runs past `time` ([`TIME_LIMIT`] for dbd).
pub fn run(
    conn: &mut Connection,
    sql: &str,
    allowed: &[&str],
    limit: usize,
    time: Duration,
) -> Result<SqlRows> {
    make_views(conn)?;
    let allowed: BTreeSet<String> = allowed.iter().map(|s| s.to_string()).collect();
    let trusted: BTreeSet<String> = allowed.iter().map(|s| inner(s)).collect();
    let real = tables(conn)?;
    let views: Vec<(&str, String)> = VIEWS.iter().map(|v| (v.0, inner(v.0))).collect();
    let written = sql.to_ascii_lowercase();
    // What the authorizer turned down, to say why.
    let why: Arc<Mutex<Option<String>>> = Arc::default();
    let said = why.clone();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| {
        let verdict = match ctx.action {
            AuthAction::Select | AuthAction::Recursive => Ok(()),
            AuthAction::Function { function_name } => {
                if function_name.eq_ignore_ascii_case("load_extension") {
                    Err(format!("it may not call {function_name}"))
                } else {
                    Ok(())
                }
            }
            AuthAction::Read { table_name, .. } => {
                let table = table_name.to_ascii_lowercase();
                // Counting rows names no column, and no database either. A CTE or
                // subquery of the query's own has none too. Counting a view's rows may
                // turn into counting its table's, which the query then doesn't mention.
                let counted = || !real.contains(&table) || !written.contains(&table);
                if ctx.accessor.is_some_and(|a| trusted.contains(a))
                    || allowed.contains(&table)
                    || trusted.contains(&table)
                    || (ctx.database_name.is_none() && counted())
                {
                    Ok(())
                } else if let Some((view, _)) = views.iter().find(|(name, inner)| {
                    // Not by an accessor of the view's name: the query may have made that up.
                    table == *name || table == *inner || ctx.accessor == Some(inner)
                }) {
                    Err(format!("it may not read {view}"))
                } else {
                    Err(format!("there's no table {table_name}: only {}", list(&allowed)))
                }
            }
            _ => Err("it may only read".to_string()),
        };
        match verdict {
            Ok(()) => Authorization::Allow,
            Err(w) => {
                said.lock().expect("why").get_or_insert(w);
                Authorization::Deny
            }
        }
    }))?;
    let start = Instant::now();
    conn.progress_handler(1000, Some(move || start.elapsed() >= time))?;
    let result = read(conn, sql, limit, start, time, &why);
    conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    conn.progress_handler(0, None::<fn() -> bool>)?;
    result
}

/// Every name in the database a query could count the rows of, in lower case.
fn tables(conn: &Connection) -> Result<BTreeSet<String>> {
    let sql = "SELECT lower(name) FROM pragma_table_list
         UNION SELECT lower(name) FROM pragma_module_list
         UNION SELECT 'sqlite_master' UNION SELECT 'sqlite_temp_master' UNION SELECT 'sqlite_temp_schema'";
    let mut stmt = conn.prepare_cached(sql)?;
    Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Prepare and run `sql` with the hooks [`run`] set.
fn read(
    conn: &Connection,
    sql: &str,
    limit: usize,
    start: Instant,
    time: Duration,
    why: &Mutex<Option<String>>,
) -> Result<SqlRows> {
    let mut stmt = conn.prepare(sql).map_err(|e| {
        let w = why.lock().expect("why").take();
        match e {
            rusqlite::Error::MultipleStatement => refused("it must be one statement"),
            e => refused(w.unwrap_or_else(|| e.to_string())),
        }
    })?;
    // Explaining a query would name the inner views.
    if !stmt.readonly() || stmt.is_explain() != 0 {
        return Err(refused("it may only read"));
    }
    let columns: Vec<String> = stmt.column_names().map(|c| c.to_string()).collect();
    let n = columns.len();
    let mut rows = Vec::new();
    let mut truncated = false;
    let late = |e: rusqlite::Error| -> Error {
        if start.elapsed() >= time {
            refused(format!("it took longer than {:.1} s", time.as_secs_f64()))
        } else {
            e.into()
        }
    };
    let mut found = stmt.query([]).map_err(late)?;
    while let Some(row) = found.next().map_err(late)? {
        if rows.len() == limit {
            truncated = true;
            break;
        }
        rows.push((0..n).map(|i| value(row.get_ref(i).unwrap_or(ValueRef::Null))).collect());
    }
    Ok(SqlRows { columns, rows, truncated })
}

fn list(names: &BTreeSet<String>) -> String {
    if names.is_empty() { "none".into() } else { names.iter().cloned().collect::<Vec<_>>().join(", ") }
}

fn value(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::String(format!("({} bytes)", b.len())),
    }
}
