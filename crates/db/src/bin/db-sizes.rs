//! `db-sizes --db PATH`: what a database file's space goes to, without changing it.
//!
//! Opens the database at PATH read-only (a live one is fine: dbd can keep
//! writing) and prints Markdown: every table and index with its pages' bytes and
//! how much of them is unused, biggest first, then the file's free pages. It
//! reads every page, so on the Pi's card it takes about a minute for each 1.5 GB.
//!
//! The numbers come from SQLite's `dbstat` table. An index's name starts with
//! `sqlite_autoindex_` where SQLite made it for a primary key or a UNIQUE column.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() {
    if let Err(e) = run() {
        eprintln!("db-sizes: {e}\nusage: db-sizes --db PATH");
        std::process::exit(2);
    }
}

fn run() -> Result<()> {
    let mut db: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => db = Some(args.next().ok_or("--db needs a path")?.into()),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let db = db.ok_or("no database named")?;
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let page: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    let pages: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let free: i64 = conn.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;

    let mut stmt = conn.prepare(
        "SELECT s.name, coalesce(m.type, 'table'), coalesce(m.tbl_name, s.name),
                sum(s.pgsize), sum(s.unused), sum(s.ncell)
         FROM dbstat s LEFT JOIN sqlite_schema m ON m.name = s.name
         GROUP BY s.name ORDER BY sum(s.pgsize) DESC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    println!("`{}`: {} in {pages} pages of {page} bytes\n", db.display(), mb(pages * page));
    println!("| Name | Kind | Size | Unused | Cells |");
    println!("| --- | --- | ---: | ---: | ---: |");
    for (name, kind, table, bytes, unused, cells) in &rows {
        let kind = if kind == "index" { format!("index on {table}") } else { kind.clone() };
        println!("| {name} | {kind} | {} | {} | {cells} |", mb(*bytes), mb(*unused));
    }
    println!("| free pages | | {} | | {free} |", mb(free * page));
    Ok(())
}

/// Bytes as megabytes, to one place.
fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}
