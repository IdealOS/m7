//! Read-only SQL over a few document types, for questions the language model
//! turns into SQL (modeld's `write_sql`, then dbd's `sql`).
//!
//! The model was trained to write SQLite for three tables (IdealOS/model-training):
//! `emails`, `contacts` and `tracks`. These are views of that shape over the live
//! Email, Contact and Track documents, made as TEMP views on the store's own
//! connection. A query may read only those views: an authorizer refuses
//! everything else while it's prepared (other tables, writes, pragmas, attaching),
//! it must be one statement that only reads, it's stopped after [`TIME_LIMIT`],
//! and at most `limit` rows come back.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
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
pub const VIEWS: [(&str, &str, &str); 3] = [
    (
        "emails",
        "Email",
        "SELECT (SELECT id FROM documents WHERE documents.doc = d.doc) AS id,
            json ->> '$.from.name' COLLATE NOCASE AS sender_name,
            json ->> '$.from.address' COLLATE NOCASE AS sender_address,
            json ->> '$.subject' COLLATE NOCASE AS subject,
            strftime('%Y-%m-%d %H:%M', (json ->> '$.date') / 1000, 'unixepoch', 'localtime') AS date,
            CASE WHEN json ->> '$.read' = 0 THEN 0 ELSE 1 END AS is_read,
            EXISTS (SELECT 1 FROM json_each(d.json, '$.labels') WHERE value = 'STARRED') AS is_starred,
            CASE
                WHEN EXISTS (SELECT 1 FROM json_each(d.json, '$.labels') WHERE value = 'SENT') THEN 'sent'
                ELSE coalesce(json ->> '$.category', (
                    SELECT lower(substr(value, 10)) FROM json_each(d.json, '$.labels')
                    WHERE value IN ('CATEGORY_PERSONAL', 'CATEGORY_SOCIAL', 'CATEGORY_PROMOTIONS',
                                    'CATEGORY_UPDATES', 'CATEGORY_FORUMS')))
            END COLLATE NOCASE AS category
        FROM doc_json AS d WHERE type = 'Email'",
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
];

pub use protocol::db::SqlResult as SqlRows;

/// Make the views, if this connection hasn't yet.
fn make_views(conn: &Connection) -> Result<()> {
    for (name, _, select) in VIEWS {
        conn.execute_batch(&format!("CREATE TEMP VIEW IF NOT EXISTS {name} AS {select};"))?;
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
    let views: BTreeSet<&str> = VIEWS.iter().map(|v| v.0).collect();
    // What the authorizer turned down, to say why.
    let why: Arc<Mutex<Option<String>>> = Arc::default();
    let said = why.clone();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| {
        let inside = ctx.accessor.filter(|a| allowed.contains(*a));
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
                let view = ctx.accessor.filter(|a| views.contains(a)).unwrap_or(table_name);
                // A CTE or subquery of its own has no database.
                if inside.is_some() || allowed.contains(table_name) || ctx.database_name.is_none() {
                    Ok(())
                } else if views.contains(view) {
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
    if !stmt.readonly() {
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
