//! `find-bench`: how fast `find` (type-ahead search) is on a real database,
//! without changing it.
//!
//! `find-bench --db PATH [--dir DIR] [--runs N] [TEXT...]` opens the database at
//! PATH read-only (a live one is fine: dbd can keep writing), builds the titles
//! index `find` needs in a scratch database in DIR (default: the temp dir), the
//! the way dbd fills it after the migration, and times it. Then it times `find` for each TEXT as
//! if typed a letter at a time (default: a few words), N runs each (default 20),
//! and prints Markdown: per keystroke, the median and slowest time, the hits and
//! the answer's size in bytes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use db::find::{FILL_BATCH, FILL_BATCH_BYTES, SCHEMA, fill_batch, find_in};
use protocol::db::{FindParams, Matched};
use rusqlite::Connection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Config {
    db: PathBuf,
    dir: PathBuf,
    runs: usize,
    texts: Vec<String>,
}

fn config() -> Result<Config> {
    let mut c = Config { db: PathBuf::new(), dir: std::env::temp_dir(), runs: 20, texts: Vec::new() };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--db" => c.db = value()?.into(),
            "--dir" => c.dir = value()?.into(),
            "--runs" => c.runs = value()?.parse()?,
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}").into()),
            _ => c.texts.push(arg),
        }
    }
    if c.db.as_os_str().is_empty() {
        return Err("usage: find-bench --db PATH [--dir DIR] [--runs N] [TEXT...]".into());
    }
    if c.texts.is_empty() {
        c.texts = ["dinner", "josh", "meeting", "invoice", "a", "the weekend"].map(String::from).to_vec();
    }
    Ok(c)
}

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

fn main() -> Result<()> {
    let c = config()?;
    let scratch = c.dir.join(format!("find-bench-{}.db", std::process::id()));
    let conn = Connection::open(&scratch)?;
    // As dbd opens its database, so commits cost what they do there.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value ANY) STRICT;")?;
    conn.execute_batch(SCHEMA)?;
    // The live database's tables, read-only; `titles` is the scratch one's.
    let uri = format!("file:{}?mode=ro", c.db.display());
    conn.execute("ATTACH DATABASE ?1 AS live", [uri])?;
    db::bodies::add_function(&conn)?;
    if !conn.table_exists(Some("live"), "bodies")? {
        conn.execute_batch("CREATE TABLE bodies (doc INTEGER PRIMARY KEY, fields BLOB NOT NULL) STRICT;")?;
    }

    let docs: i64 = conn.query_row("SELECT count(*) FROM live.doc_json", [], |r| r.get(0))?;
    // Filled as dbd does after opening: a batch at a time, each its own write.
    let started = Instant::now();
    let (mut from, mut batch_times) = (Some(0), Vec::new());
    while let Some(f) = from {
        let t = Instant::now();
        let tx = conn.unchecked_transaction()?;
        from = fill_batch(&tx, f, FILL_BATCH, FILL_BATCH_BYTES)?;
        tx.commit()?;
        batch_times.push(t.elapsed());
        if t.elapsed() > Duration::from_millis(250) {
            let bytes: i64 = conn.query_row(
                "SELECT coalesce(sum(length(json)), 0) FROM live.doc_json WHERE doc >= ?1 AND doc < ?2",
                [f, from.unwrap_or(i64::MAX)],
                |r| r.get(0),
            )?;
            eprintln!("slow batch from row {f}: {} ms, {} KB of JSON", ms(t.elapsed()), bytes / 1024);
        }
    }
    batch_times.sort();
    let batches = batch_times.len();
    let (median, p99) = (batch_times[batches / 2], batch_times[batches * 99 / 100]);
    let slowest = batch_times[batches - 1];
    let built = started.elapsed();
    let titles: i64 = conn.query_row("SELECT count(*) FROM titles", [], |r| r.get(0))?;
    let bytes = std::fs::metadata(&scratch)?.len();
    println!("# find-bench\n");
    println!(
        "{docs} live documents; {titles} titles indexed in {} ms, {batches} batches: median {} ms, p99 {} ms, slowest {} ms; index {} KB\n",
        ms(built),
        ms(median),
        ms(p99),
        ms(slowest),
        bytes / 1024
    );
    println!("| typed | median ms | slowest ms | title hits | body hits | answer bytes |");
    println!("|---|---:|---:|---:|---:|---:|");
    for text in &c.texts {
        let chars: Vec<char> = text.chars().collect();
        for n in 1..=chars.len() {
            let typed: String = chars[..n].iter().collect();
            if typed.ends_with(' ') {
                continue;
            }
            let p = FindParams { text: typed.clone(), fields: vec!["from".into()], ..Default::default() };
            let mut times = Vec::with_capacity(c.runs);
            let mut hits = Vec::new();
            for _ in 0..c.runs {
                let t = Instant::now();
                hits = find_in(&conn, &p, db::find::Bounds::NONE)?;
                times.push(t.elapsed());
            }
            times.sort();
            let title = hits.iter().filter(|h| h.matched == Matched::Title).count();
            let answer = serde_json::to_vec(&protocol::db::FindResult { hits: hits.clone() })?.len();
            println!(
                "| `{typed}` | {} | {} | {title} | {} | {answer} |",
                ms(times[times.len() / 2]),
                ms(times[times.len() - 1]),
                hits.len() - title
            );
        }
    }
    drop(conn);
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", scratch.display()));
    }
    Ok(())
}
