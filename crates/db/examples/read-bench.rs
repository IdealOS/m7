//! Times reads of a database through [`db::Store::open_reader`], which can't write,
//! so it's safe beside a running dbd. `read-bench DB [ROUNDS] [CASE]` (only the case so
//! named); `--fill N DB` makes a test database of N emails of about 55 KB, and
//! `--fill-apart` one that keeps their bodies apart (see [`db::bodies`]). Prints no
//! document contents.
use std::path::Path;
use std::time::Instant;

use db::Store;
use protocol::db::Query;
use serde_json::{Value, json};

fn fill(path: &str, n: usize, apart: bool) {
    let mut s = Store::open(Path::new(path)).unwrap();
    if apart {
        s.connection()
            .execute_batch(
                "INSERT INTO meta (key, value) VALUES ('bodies_split', 1); PRAGMA user_version = 12;",
            )
            .unwrap();
    }
    for i in 0..n {
        // A page as maild keeps it: a tree of many small nodes, which take far more
        // memory parsed than as text.
        let node = json!({"tag": "td", "style": {"color": "#333333", "padding": [0, 8]},
            "children": [{"text": "Some \"quoted\" words, a caf\u{e9}."}]});
        let tree = vec![node; 180 + (i * 7919) % 550];
        let d = json!({"messageId": format!("<{i}@x>"), "threadId": format!("t{}", i / 3), "subject": format!("Subject {i} invoice"),
            "from": {"name": "Ana", "address": "ana@example.com"}, "to": [{"address": "bo@example.com"}],
            "date": 1_735_689_600_000i64 + ((i * 7919) % n) as i64 * 600_000, "text": "some words here ".repeat(200),
            "htmlTree": {"tag": "table", "children": tree}, "snippet": "Some quoted words", "read": i % 3 != 0, "labels": ["INBOX"]});
        s.create("Email", d.as_object().unwrap(), "fill").unwrap();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0].starts_with("--fill") {
        return fill(&a[2], a[1].parse().unwrap(), a[0] == "--fill-apart");
    }
    let s = Store::open_reader(Path::new(&a[0])).unwrap();
    let rounds: usize = a.get(1).map_or(5, |r| r.parse().unwrap());
    let list = json!(["subject", "from", "date", "snippet", "read", "labels"]);
    let date = json!([["date", "desc"]]);
    let cases: Vec<(&str, Value)> = vec![
        ("newest 50, whole", json!({"type": "Email", "orderBy": date, "limit": 50})),
        ("newest 100, whole", json!({"type": "Email", "orderBy": date, "limit": 100})),
        ("newest 200, whole", json!({"type": "Email", "orderBy": date, "limit": 200})),
        ("newest 500, whole", json!({"type": "Email", "orderBy": date, "limit": 500})),
        ("newest 50, 6 fields", json!({"type": "Email", "orderBy": date, "limit": 50, "fields": list})),
        ("newest 500, 6 fields", json!({"type": "Email", "orderBy": date, "limit": 500, "fields": list})),
        ("newest 1, 1 field", json!({"type": "Email", "orderBy": date, "limit": 1, "fields": ["subject"]})),
        (
            "unread newest 50, 6 fields",
            json!({"type": "Email", "where": {"read": false}, "orderBy": date, "limit": 50, "fields": list}),
        ),
        ("$created desc 1", json!({"type": "Email", "orderBy": [["$created", "desc"]], "limit": 1})),
        ("$created desc 50", json!({"type": "Email", "orderBy": [["$created", "desc"]], "limit": 50})),
        (
            "$created desc 50, 6 fields",
            json!({"type": "Email", "orderBy": [["$created", "desc"]], "limit": 50, "fields": list}),
        ),
        ("$created asc 1", json!({"type": "Email", "orderBy": [["$created", "asc"]], "limit": 1})),
        ("$updated desc 1", json!({"type": "Email", "orderBy": [["$updated", "desc"]], "limit": 1})),
        ("$updated desc 50", json!({"type": "Email", "orderBy": [["$updated", "desc"]], "limit": 50})),
        ("no order 1", json!({"type": "Email", "limit": 1})),
        ("threads newest 50", json!({"type": "Thread", "orderBy": date, "limit": 50})),
        ("threads newest 10000", json!({"type": "Thread", "orderBy": date, "limit": 10000})),
        (
            "threads 10000, 3 fields",
            json!({"type": "Thread", "orderBy": date, "limit": 10000, "fields": ["subject", "date", "threadId"]}),
        ),
        ("events 10000", json!({"type": "Event", "limit": 10000})),
        ("settings all", json!({"type": "Setting", "limit": 1000})),
    ];
    let only = a.get(2);
    let wanted = |name: &str| only.is_none_or(|o| o == name);
    for (name, q) in cases {
        if !wanted(name) {
            continue;
        }
        let q: Query = serde_json::from_value(q).unwrap();
        let mut ms = Vec::new();
        let (mut bytes, mut docs) = (0, 0);
        for _ in 0..rounds {
            s.begin_read().unwrap();
            let t = Instant::now();
            // As dbd answers it: refused once it's over a bus message.
            match s.query_json(&q, protocol::bus::MAX_FRAME_BYTES as usize) {
                Ok(json) => (bytes, docs) = (json.len(), json.matches(r#","updated":"#).count()),
                Err(db::Error::TooBig { .. }) => (bytes, docs) = (0, 0),
                Err(e) => panic!("{e}"),
            }
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            s.end_read().unwrap();
        }
        row(name, ms, docs, bytes);
    }
    for (name, text) in [("search 'invoice'", "invoice"), ("search 'order shipping'", "order shipping")] {
        if !wanted(name) {
            continue;
        }
        let mut ms = Vec::new();
        let (mut bytes, mut docs) = (0, 0);
        for _ in 0..rounds {
            let t = Instant::now();
            let r = s.search(text, None, 20, &[]).unwrap();
            bytes = serde_json::to_vec(&r).unwrap().len();
            docs = r.len();
            ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
        row(name, ms, docs, bytes);
    }
}

fn row(name: &str, mut ms: Vec<f64>, docs: usize, bytes: usize) {
    let first = ms[0];
    ms.sort_by(f64::total_cmp);
    // Of the whole run so far, so name one case to tell what that takes. Linux only.
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).map_or("?", str::trim);
    println!(
        "{name:30} first {first:8.1}  median {:8.1}  max {:8.1} ms  {docs:5} docs {bytes:9} B  peak {peak}",
        ms[ms.len() / 2],
        ms[ms.len() - 1]
    );
}
