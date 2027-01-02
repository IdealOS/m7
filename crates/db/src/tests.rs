use super::*;
use protocol::db::{Direction, OrderBy};
use serde_json::json;

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().expect("an object").clone()
}

fn query(doc_type: &str, filter: Value) -> Query {
    Query { filter: obj(filter), ..Query::all(doc_type) }
}

fn hit_ids(hits: &[protocol::db::Hit]) -> Vec<String> {
    hits.iter().map(|h| h.id.clone()).collect()
}

fn ids(docs: &[Doc]) -> Vec<String> {
    docs.iter().map(|d| d.id.clone()).collect()
}

#[test]
fn create_get_update_delete() {
    let mut s = Store::open_in_memory().unwrap();
    let note = s.create("Note", &obj(json!({"title": "hi", "tags": ["a"]})), "test").unwrap();
    assert_eq!(note.doc_type, "Note");
    assert_eq!(note.created, note.updated);
    assert_eq!(s.get(&note.id).unwrap(), note);

    let changed = s.update(&note.id, &obj(json!({"title": "hello", "tags": null, "n": 2})), "test").unwrap();
    assert_eq!(Value::Object(changed.data.clone()), json!({"title": "hello", "n": 2}));
    assert!(changed.updated >= note.updated);
    assert_eq!(s.get(&note.id).unwrap(), changed);

    let deleted = s.delete(&note.id, "test").unwrap();
    assert!(matches!(s.get(&note.id), Err(Error::NotFound(_))));
    assert!(matches!(s.update(&note.id, &Map::new(), "test"), Err(Error::NotFound(_))));
    assert!(matches!(s.delete(&note.id, "test"), Err(Error::NotFound(_))));
    assert!(s.query(&Query::all("Note")).unwrap().is_empty());
    assert!(s.search("hello", None, 10, &[]).unwrap().is_empty());
    // The state stays, for history and undo; undoing the delete brings it back.
    assert_eq!(loro_json::read(&s.loro(&note.id).unwrap())["title"], "hello");
    s.undo(deleted, "test").unwrap();
    assert_eq!(s.get(&note.id).unwrap().data, changed.data);
}

#[test]
fn creations_can_join_a_change_set_and_undo_together() {
    let mut s = Store::open_in_memory().unwrap();
    let a = s.create("Photo", &obj(json!({"n": 1})), "import").unwrap();
    let set = s.history(&a.id).unwrap()[0].change_set;
    let b = s.create_in("Photo", &obj(json!({"n": 2})), "import", Some(set)).unwrap();
    let c = s.create_in("Song", &obj(json!({"n": 3})), "import", Some(set)).unwrap();
    assert_eq!(s.history(&c.id).unwrap()[0].change_set, set);
    // Only its maker may add to it, and not to an undo.
    assert!(s.create_in("Photo", &Map::new(), "someone", Some(set)).is_err());
    assert!(s.create_in("Photo", &Map::new(), "import", Some(set + 1000)).is_err());
    let undo = s.undo(set, "import").unwrap();
    for id in [&a.id, &b.id, &c.id] {
        assert!(matches!(s.get(id), Err(Error::NotFound(_))), "{id} went with the undo");
    }
    assert!(s.create_in("Photo", &Map::new(), "import", Some(undo)).is_err(), "an undo");
    assert!(s.create_in("Photo", &Map::new(), "import", Some(set)).is_err(), "undone");
}

#[test]
fn many_are_created_at_once_or_none() {
    let mut s = Store::open_in_memory().unwrap();
    let photo = |album: &str| obj(json!({"album": album}));
    let made = s.create_all("Photo", &[photo("a"), photo("b")], "import").unwrap();
    let albums: Vec<&Value> = made.iter().map(|d| &d.data["album"]).collect();
    assert_eq!(albums, ["a", "b"], "in the same order");
    for d in &made {
        assert_eq!(s.get(&d.id).unwrap().data, d.data);
        assert!(s.verify(&d.id).unwrap());
    }
    let sets: Vec<i64> = made.iter().map(|d| s.history(&d.id).unwrap()[0].change_set).collect();
    assert_eq!(sets[0], sets[1]);
    s.undo(sets[0], "import").unwrap();
    assert!(s.query(&Query::all("Photo")).unwrap().is_empty());

    assert!(s.create_all("Photo", &[], "import").unwrap().is_empty());
    assert!(s.create_all("not a type", &[photo("a")], "import").is_err());
    let family = photo("Family");
    let refused = s.guarded(family, |s| s.create_all("Photo", &[photo("Family"), photo("Work")], "app"));
    assert!(matches!(refused, Err(Error::Denied(_))), "{refused:?}");
    assert!(s.query(&Query::all("Photo")).unwrap().is_empty(), "nor the one that may be made");
}

#[test]
fn updates_can_join_a_change_set_and_undo_together() {
    let mut s = Store::open_in_memory().unwrap();
    let a = s.create("Photo", &obj(json!({"n": 1})), "user").unwrap();
    let b = s.create("Photo", &obj(json!({"n": 2})), "user").unwrap();
    let first = s.update(&a.id, &obj(json!({"thumb": "x"})), "import").unwrap();
    let set = s.history(&first.id).unwrap().last().unwrap().change_set;
    s.update_in(&b.id, &obj(json!({"thumb": "y"})), "import", Some(set)).unwrap();
    assert_eq!(s.history(&b.id).unwrap().last().unwrap().change_set, set);
    assert!(s.update_in(&b.id, &obj(json!({"n": 5})), "someone", Some(set)).is_err(), "not theirs");
    s.undo(set, "import").unwrap();
    for (id, n) in [(&a.id, 1), (&b.id, 2)] {
        let doc = s.get(id).unwrap();
        assert_eq!(doc.data, obj(json!({"n": n})), "the refresh went back as one");
    }
}

#[test]
fn queries_can_order_by_when_documents_changed_and_were_made() {
    let mut s = Store::open_in_memory().unwrap();
    // Apart in time, so neither creation nor the update ties (ties go by creation).
    let pause = || std::thread::sleep(std::time::Duration::from_millis(3));
    let a = s.create("Note", &obj(json!({"n": 1})), "t").unwrap();
    pause();
    let b = s.create("Note", &obj(json!({"n": 2})), "t").unwrap();
    pause();
    s.update(&a.id, &obj(json!({"n": 3})), "t").unwrap();
    let ordered = |s: &Store, key: &str, dir| {
        let mut q = Query::all("Note");
        q.order_by = vec![OrderBy(key.into(), dir)];
        ids(&s.query(&q).unwrap())
    };
    assert_eq!(ordered(&s, "$updated", Direction::Desc), [a.id.clone(), b.id.clone()]);
    assert_eq!(ordered(&s, "$updated", Direction::Asc), [b.id.clone(), a.id.clone()]);
    assert_eq!(ordered(&s, "$created", Direction::Desc), [b.id.clone(), a.id.clone()]);
    let mut q = Query::all("Note");
    q.order_by = vec![OrderBy("$deleted".into(), Direction::Asc)];
    assert!(s.query(&q).is_err(), "other $ names aren't sort keys");
}

#[test]
fn queries_can_filter_by_when_documents_changed_and_were_made() {
    let mut s = Store::open_in_memory().unwrap();
    let pause = || std::thread::sleep(std::time::Duration::from_millis(3));
    let a = s.create("Note", &obj(json!({"n": 1})), "t").unwrap();
    pause();
    let b = s.create("Note", &obj(json!({"n": 2})), "t").unwrap();
    pause();
    s.update(&a.id, &obj(json!({"n": 3})), "t").unwrap();
    let a = s.get(&a.id).unwrap();
    let q = |filter| ids(&s.query(&query("Note", filter)).unwrap());
    assert_eq!(q(json!({"$created": {"$gte": b.created}})), std::slice::from_ref(&b.id), "made since b");
    assert_eq!(q(json!({"$created": {"$lt": b.created}})), std::slice::from_ref(&a.id));
    assert_eq!(
        q(json!({"$updated": {"$gt": b.updated}})),
        std::slice::from_ref(&a.id),
        "changed since b was made"
    );
    assert_eq!(q(json!({"$created": {"$gte": a.created, "$lte": b.created}})).len(), 2, "a range");
    assert_eq!(q(json!({"$or": [{"$created": {"$gt": b.created}}, {"n": 2}]})), std::slice::from_ref(&b.id));
    for bad in [
        json!({"$created": 5}),
        json!({"$created": {}}),
        json!({"$created": {"$eq": 5}}),
        json!({"$updated": {"$gt": "now"}}),
    ] {
        assert!(s.query(&query("Note", bad.clone())).is_err(), "{bad}");
    }
}

#[test]
fn ids_sort_by_creation_and_bad_input_is_refused() {
    let mut s = Store::open_in_memory().unwrap();
    let a = s.create("Note", &Map::new(), "test").unwrap();
    let b = s.create("Note", &Map::new(), "test").unwrap();
    assert!(a.id < b.id, "UUIDv7 ids sort by creation");
    assert!(matches!(s.create("not a type", &Map::new(), "test"), Err(Error::Invalid(_))));
    let huge = obj(json!({"body": "x".repeat(MAX_DOC_BYTES)}));
    assert!(matches!(s.create("Note", &huge, "test"), Err(Error::Invalid(_))));
    assert!(matches!(s.update(&a.id, &huge, "test"), Err(Error::Invalid(_))));
    assert_eq!(s.get(&a.id).unwrap().data, Map::new(), "a refused update leaves the document alone");
}

#[test]
fn a_patch_that_changes_nothing_writes_nothing() {
    let mut s = Store::open_in_memory().unwrap();
    let doc = s.create("Note", &obj(json!({"a": 1})), "test").unwrap();
    let count = |s: &Store, table: &str| -> i64 {
        s.connection().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    };
    let sets = count(&s, "change_sets");
    let again = s.update(&doc.id, &obj(json!({"a": 1, "missing": null})), "test").unwrap();
    assert_eq!(again.updated, doc.updated);
    assert_eq!(count(&s, "change_sets"), sets);
    assert_eq!(count(&s, "changes"), 0);
}

#[test]
fn updates_are_logged_then_compacted_without_losing_anything() {
    let mut s = Store::open_in_memory().unwrap();
    let doc = s.create("Counter", &obj(json!({"n": 0})), "test").unwrap();
    let logged = |s: &Store| -> i64 {
        s.connection().query_row("SELECT count(*) FROM changes", [], |r| r.get(0)).unwrap()
    };
    for n in 1..COMPACT_AFTER {
        s.update(&doc.id, &obj(json!({"n": n})), "test").unwrap();
    }
    assert_eq!(logged(&s), COMPACT_AFTER - 1);
    s.update(&doc.id, &obj(json!({"n": COMPACT_AFTER})), "test").unwrap();
    assert_eq!(logged(&s), 0, "folded into the snapshot");
    s.update(&doc.id, &obj(json!({"n": "last"})), "test").unwrap();
    assert_eq!(logged(&s), 1);

    let loro = s.loro(&doc.id).unwrap();
    assert_eq!(Value::Object(loro_json::read(&loro)), json!({"n": "last"}));
    assert_eq!(s.get(&doc.id).unwrap().data, loro_json::read(&loro), "the JSON copy matches the Loro doc");
    // Loro kept every operation, compacted or not: the create and 65 updates.
    assert_eq!(loro.oplog_vv().get(&s.peer).copied(), Some(COMPACT_AFTER as i32 + 2));
}

#[test]
fn reopening_keeps_documents_and_the_peer_id() {
    let dir = std::env::temp_dir().join(format!("db-reopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let (id, peer) = {
        let mut s = Store::open(&path).unwrap();
        (s.create("Note", &obj(json!({"t": 1})), "test").unwrap().id, s.peer)
    };
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.peer, peer);
    s.update(&id, &obj(json!({"t": 2})), "test").unwrap();
    assert_eq!(s.get(&id).unwrap().data["t"], 2);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Writes take the write lock before they read. A deferred transaction reads,
/// then takes the lock at its first write; in WAL mode, if another connection
/// committed in between, SQLite fails that write as busy at once, whatever the
/// busy timeout (a second `Store::open` committing `PRAGMA optimize` did this to
/// a splice). Here another connection tries to commit after every SQLite
/// instruction the store runs, which lands commits inside a write's reads
/// unless the store already holds the lock.
#[test]
fn another_connections_commit_cant_slip_into_a_write() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    let dir = std::env::temp_dir().join(format!("db-write-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut s = Store::open(&path).unwrap();
    let doc = s.create("Note", &obj(json!({"text": "hello"})), "t").unwrap();

    let other = Connection::open(&path).unwrap();
    // Don't wait: the store is waiting on this, on the same thread.
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    // Commits that get in land before a write's BEGIN takes the lock, or between writes.
    let (refused, failed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (r, f) = (refused.clone(), failed.clone());
    let mut tick = 0i64;
    s.conn
        .progress_handler(
            1,
            Some(move || {
                tick += 1;
                let sql = "INSERT OR REPLACE INTO meta (key, value) VALUES ('test-tick', ?1)";
                match other.execute(sql, [tick]) {
                    Ok(_) => 0,
                    Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => {
                        r.fetch_add(1, Relaxed)
                    }
                    Err(_) => f.fetch_add(1, Relaxed),
                };
                false
            }),
        )
        .unwrap();

    s.splice(&doc.id, "text", 5, 0, ", world", "t").unwrap();
    s.update(&doc.id, &obj(json!({"n": 1})), "t").unwrap();
    let deleted = s.delete(&doc.id, "t").unwrap();
    s.undo(deleted, "t").unwrap();
    s.create("Note", &obj(json!({"text": "another"})), "t").unwrap();
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();

    assert_eq!(failed.load(Relaxed), 0);
    assert!(refused.load(Relaxed) > 0, "the store held the write lock while it read");
    assert_eq!(s.get(&doc.id).unwrap().data, obj(json!({"text": "hello, world", "n": 1})));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn origins_are_recorded_per_change_set() {
    let mut s = Store::open_in_memory().unwrap();
    let doc = s.create("Note", &Map::new(), "org.example.notes").unwrap();
    s.update(&doc.id, &obj(json!({"x": 1})), "db-test").unwrap();
    let origins: Vec<String> = s
        .connection()
        .prepare("SELECT origin FROM change_sets ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(origins, ["org.example.notes", "db-test"]);
}

/// The plan's inbox query, end to end.
#[test]
fn queries_filter_order_and_limit() {
    let mut s = Store::open_in_memory().unwrap();
    for (i, (read, labels)) in [
        (false, json!(["INBOX"])),
        (true, json!(["INBOX"])),
        (false, json!(["Spam"])),
        (false, json!(["INBOX", "Work"])),
    ]
    .into_iter()
    .enumerate()
    {
        s.create(
            "Mail",
            &obj(json!({"subject": format!("m{i}"), "date": i, "read": read, "labels": labels})),
            "t",
        )
        .unwrap();
    }
    s.create("Note", &obj(json!({"read": false, "labels": ["INBOX"]})), "t").unwrap();
    let mut q = query("Mail", json!({"read": false, "labels": {"$contains": "INBOX"}}));
    q.order_by = vec![OrderBy("date".into(), Direction::Desc)];
    let subjects: Vec<Value> = s.query(&q).unwrap().iter().map(|d| d.data["subject"].clone()).collect();
    assert_eq!(subjects, [json!("m3"), json!("m0")]);
    q.limit = Some(1);
    assert_eq!(s.query(&q).unwrap().len(), 1);
    q.offset = Some(1);
    assert_eq!(s.query(&q).unwrap()[0].data["subject"], "m0");
    assert_eq!(s.query(&Query::all("Mail")).unwrap().len(), 4);
}

#[test]
fn bad_queries_are_refused_before_reaching_sqlite() {
    let s = Store::open_in_memory().unwrap();
    for filter in [
        json!({"$where": "1"}),
        json!({"a": {"$regex": "x"}}),
        json!({"a": {"b": 1}}),
        json!({"a": [1]}),
        json!({"a": {"$in": 1}}),
        json!({"a": {"$gt": true}}),
        json!({"a": {"$exists": 1}}),
        json!({"a": {"$contains": [1]}}),
        json!({"$or": {}}),
        json!({"$not": []}),
        json!({"a'); DROP TABLE documents; --": 1}),
        json!({"a..b": 1}),
        json!({"": 1}),
        json!({"a-b": 1}),
    ] {
        assert!(matches!(s.query(&query("Note", filter.clone())), Err(Error::Invalid(_))), "{filter}");
    }
    assert!(matches!(
        s.query(&Query { limit: Some(MAX_QUERY_LIMIT_PLUS), ..Query::all("Note") }),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(s.query(&Query::all("Note'--")), Err(Error::Invalid(_))));
    let mut deep = json!({"a": 1});
    for _ in 0..40 {
        deep = json!({"$not": deep});
    }
    assert!(matches!(s.query(&query("Note", deep)), Err(Error::Invalid(_))));
    let many: Map<String, Value> = (0..300).map(|i| (format!("f{i}"), json!(i))).collect();
    assert!(matches!(s.query(&Query { filter: many, ..Query::all("Note") }), Err(Error::Invalid(_))));
    // Bound values carry anything, including SQL.
    assert!(s.query(&query("Note", json!({"a": "'); DROP TABLE documents; --"}))).unwrap().is_empty());
    assert_eq!(s.query(&Query::all("Note")).unwrap().len(), 0);
}

const MAX_QUERY_LIMIT_PLUS: u32 = protocol::db::MAX_QUERY_LIMIT + 1;

/// A query on a field with an expression index uses it, so the compiler's SQL
/// matches index expressions exactly (Spike C's 18.8 ms -> 0.21 ms).
#[test]
fn compiled_paths_match_expression_indexes() {
    let s = Store::open_in_memory().unwrap();
    s.connection()
        .execute("CREATE INDEX email_date ON doc_json (type, json_extract(json, '$.date'))", [])
        .unwrap();
    let mut q = query("Mail", json!({"date": {"$gt": 5}}));
    q.order_by = vec![OrderBy("date".into(), Direction::Desc)];
    let compiled = query::compile(&q).unwrap();
    let plan: Vec<String> = s
        .connection()
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .unwrap()
        .query_map(rusqlite::params_from_iter(&compiled.params), |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(plan.iter().any(|step| step.contains("email_date")), "{plan:?}");
}

/// A store in memory whose schema indexes hold documents of `types` too, which have no
/// schema of their own.
fn with_indexes_for(types: &[&str]) -> Store {
    let mut indexes = schemas::wanted().unwrap();
    for index in &mut indexes {
        index.types.extend(types.iter().map(|t| (*t).to_owned()));
    }
    Store::init(Connection::open_in_memory().unwrap(), &indexes, u64::MAX).unwrap()
}

/// The plan SQLite makes for `q`, a step per line.
fn plan(s: &Store, q: &Query) -> Vec<String> {
    let compiled = query::compile(q).unwrap();
    s.connection()
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .unwrap()
        .query_map(rusqlite::params_from_iter(&compiled.params), |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Regression (Pi, 2026-12-10): maild's live queries for the few emails waiting
/// on it (pictures asked for; changes to tell Gmail) read every email, 74 s each
/// on the Pi, because `showWebImages` had no index. With statistics sampled the
/// way `optimize` samples them, each such filter is answered from its index.
#[test]
fn filters_for_the_few_emails_waiting_on_maild_use_an_index() {
    let mut s = with_indexes_for(&["Big"]);
    for i in 0..3000 {
        let data = if i % 1000 == 0 {
            json!({"n": i, "showWebImages": true, "pending": true})
        } else {
            json!({"n": i})
        };
        s.create("Big", &obj(data), "t").unwrap();
    }
    // Statistics shaped like the Pi's: `optimize` samples 2000 rows of each index,
    // so with ~100,000 documents each schema index looks like it narrows a type to
    // ~2,000 rows, and doc_json_type like a type is half of them.
    s.connection()
        .execute_batch(
            "PRAGMA analysis_limit = 2000; ANALYZE;
             UPDATE sqlite_stat1 SET stat = '100000 2001 2001' WHERE idx LIKE 'schema\\_%' ESCAPE '\\';
             UPDATE sqlite_stat1 SET stat = '100000 50000 1' WHERE idx = 'doc_json_type';
             ANALYZE sqlite_schema;",
        )
        .unwrap();
    let limited = |filter: Value, limit: u32| Query { limit: Some(limit), ..query("Big", filter) };
    let pictures = limited(json!({"showWebImages": true, "webImages": {"$exists": false}}), 20);
    let p = plan(&s, &pictures);
    assert!(p.iter().any(|step| step.contains("schema_showWebImages")), "{p:?}");
    for field in ["pending", "outbox"] {
        let p = plan(&s, &limited(json!({field: true}), 1000));
        assert!(p.iter().any(|step| step.contains(&format!("schema_{field}"))), "{field}: {p:?}");
    }
    assert_eq!(s.query(&pictures).unwrap().len(), 3);
    // `$in` looks each value up (`<expr>=?`), not every document of the type in
    // the index (`type=?` alone): maild's `gmailId $in [100 ids]` took 75 s.
    let ids: Vec<Value> = (0..100).map(|i| json!(format!("id{i}"))).collect();
    let p = plan(&s, &limited(json!({"gmailId": {"$in": ids}}), 1000));
    assert!(p.iter().any(|step| step.contains("schema_gmailId (type=? AND <expr>=?)")), "{p:?}");
}

/// A schema index too slow to build as the store opens (a schema started listing
/// a field, and the database is big) is built afterwards on a connection of its
/// own. Until then queries on the field are answered without it; while it's
/// being built, reads go on and writes fail fast as busy; once built, it's used.
#[test]
fn a_missing_index_is_built_after_opening_without_stopping_queries() {
    let dir = std::env::temp_dir().join(format!("db-late-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    {
        let mut s = Store::open(&path).unwrap();
        for n in 0..2000 {
            s.create("Mail", &obj(json!({"rank": n % 100, "n": n})), "t").unwrap();
        }
    }
    let rank = schemas::Index::for_field("rank", &["Mail"]).unwrap();
    let mut wanted = schemas::wanted().unwrap();
    wanted.push(rank.clone());
    // Every file counts as too big to build it while opening.
    let mut s = Store::open_with(&path, &wanted, 0).unwrap();
    assert_eq!(s.missing_indexes(), std::slice::from_ref(&rank));

    let q = query("Mail", json!({"rank": 7}));
    let expected: Vec<i64> = (0..2000).filter(|n| n % 100 == 7).collect();
    let ns = |s: &Store| -> Vec<i64> {
        let mut ns: Vec<i64> = s.query(&q).unwrap().iter().map(|d| d.data["n"].as_i64().unwrap()).collect();
        ns.sort();
        ns
    };
    assert_eq!(ns(&s), expected);
    let before = plan(&s, &q);
    assert!(!before.iter().any(|step| step.contains("schema_rank")), "{before:?}");

    // The build is one write transaction on the builder's connection. While one
    // holds the write lock, reads carry on and a write fails fast as busy rather
    // than holding up the store's thread.
    let builder = s.index_builder().unwrap().expect("a file has a builder");
    s.building_index(true).unwrap();
    builder.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let refused = s.create("Mail", &obj(json!({"rank": 7, "n": 9999})), "t");
    assert!(matches!(refused, Err(Error::Busy)), "{refused:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(ns(&s), expected);
    builder.conn.execute_batch("ROLLBACK").unwrap();

    builder.build(&rank).unwrap();
    s.building_index(false).unwrap();
    s.index_built(&rank).unwrap();
    assert!(s.missing_indexes().is_empty());
    let after = plan(&s, &q);
    assert!(after.iter().any(|step| step.contains("schema_rank")), "{after:?}");
    assert_eq!(ns(&s), expected);
    s.create("Mail", &obj(json!({"rank": 7, "n": 9999})), "t").unwrap();
    drop(s);

    // A small enough file builds its missing indexes as it opens, as before.
    let mut more = wanted.clone();
    more.push(schemas::Index::for_field("n", &["Mail"]).unwrap());
    let s = Store::open_with(&path, &more, BUILD_INDEXES_AT_OPEN_BELOW).unwrap();
    assert!(s.missing_indexes().is_empty());
    assert!(plan(&s, &query("Mail", json!({"n": 5}))).iter().any(|step| step.contains("schema_n")));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The schema indexes there are, with the types each holds documents of.
fn held(s: &Store) -> std::collections::BTreeMap<String, Vec<String>> {
    let conn = s.connection();
    let mut out = std::collections::BTreeMap::new();
    for index in schemas::wanted().unwrap() {
        let sql = format!(
            "SELECT DISTINCT type FROM doc_json INDEXED BY {} WHERE {} ORDER BY type",
            index.name,
            index.types.iter().map(|t| format!("type = '{t}'")).collect::<Vec<_>>().join(" OR ")
        );
        let mut stmt = conn.prepare(&sql).unwrap();
        let types = stmt.query_map([], |r| r.get(0)).unwrap();
        out.insert(index.name, types.collect::<rusqlite::Result<_>>().unwrap());
    }
    out
}

/// Every new document used to be added to the index of every field that any schema
/// lists, so a chat message of 200 bytes wrote 67 pages of the database (#1361).
#[test]
fn a_document_is_only_in_the_indexes_of_its_type() {
    let dir = std::env::temp_dir().join(format!("db-typed-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut s = Store::open(&path).unwrap();
    let message = |n: i64| {
        obj(json!({"conversation": link("c"), "remoteId": format!("m{n}"), "sent": n, "text": "hi"}))
    };
    for n in 0..300 {
        s.create("Message", &message(n), "t").unwrap();
    }
    for (index, types) in held(&s) {
        let listed = ["schema_outbox", "schema_pending", "schema_remoteId", "schema_sent"];
        let expected: &[&str] = if listed.contains(&index.as_str()) { &["Message"] } else { &[] };
        assert_eq!(types, expected, "{index}");
    }
    s.connection().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    for n in 300..310 {
        s.create("Message", &message(n), "t").unwrap();
    }
    let pages = wal_bytes(&path) / 4096 / 10;
    assert!(pages < 30, "{pages} pages for a message");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A database from before the indexes held only some types has them over every document.
/// They're built again under the same names, and used meanwhile, and by an older system
/// afterwards, whose queries bind the type.
#[test]
fn indexes_over_every_type_are_built_again() {
    let dir = std::env::temp_dir().join(format!("db-old-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let wanted = schemas::wanted().unwrap();
    {
        let mut s = Store::open(&path).unwrap();
        for n in 0..400 {
            let from = json!({"address": format!("a{n}@x")});
            s.create("Email", &obj(json!({"from": from, "date": n, "threadId": format!("t{n}")})), "t")
                .unwrap();
            s.create("Note", &obj(json!({"date": n})), "t").unwrap();
        }
        let conn = s.connection();
        for index in &wanted {
            let sql: String = conn
                .query_row("SELECT sql FROM sqlite_master WHERE name = ?1", [&index.name], |r| r.get(0))
                .unwrap();
            let old = sql.split(" WHERE ").next().unwrap();
            conn.execute_batch(&format!("DROP INDEX {}; {old};", index.name)).unwrap();
        }
    }
    // Every file counts as too big to build them while opening.
    let mut s = Store::open_with(&path, &wanted, 0).unwrap();
    assert_eq!(s.missing_indexes(), wanted);
    let q = query("Email", json!({"threadId": "t7"}));
    let used =
        |s: &Store| plan(s, &q).iter().any(|step| step.contains("schema_threadId (type=? AND <expr>=?)"));
    assert!(used(&s), "the old one until then");
    let builder = s.index_builder().unwrap().unwrap();
    for index in &wanted {
        assert!(builder.replaces(index).unwrap());
        builder.read_ahead(index).unwrap();
        builder.build(index).unwrap();
        s.index_built(index).unwrap();
        assert_eq!(s.query(&q).unwrap().len(), 1);
    }
    assert!(used(&s));
    assert_eq!(held(&s)["schema_date"], ["Email"]);
    assert_eq!(
        s.connection().query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(),
        "ok"
    );
    let bound = "EXPLAIN QUERY PLAN SELECT doc FROM doc_json
         WHERE doc_json.type = ?1 AND json_extract(doc_json.json, '$.threadId') = ?2";
    let steps: String = s.connection().query_row(bound, ["Email", "t7"], |r| r.get(3)).unwrap();
    assert!(steps.contains("schema_threadId"), "{steps}");
    drop((s, builder));
    assert!(Store::open_with(&path, &wanted, 0).unwrap().missing_indexes().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `PRAGMA optimize` reads all of a table's indexes again while one has no statistics,
/// and ANALYZE writes none for an index without documents: every hour, for a type the
/// user has none of.
#[test]
fn indexes_without_documents_have_statistics_too() {
    let mut s = Store::open_in_memory().unwrap();
    for n in 0..50 {
        s.create("Message", &obj(json!({"conversation": link("c"), "sent": n})), "t").unwrap();
    }
    s.optimize().unwrap();
    let stat = |s: &Store, index: &str| s.index_stat(index).unwrap();
    for index in schemas::wanted().unwrap() {
        assert!(stat(&s, &index.name).is_some(), "{}", index.name);
    }
    assert_eq!(stat(&s, "schema_sent"), Some((50, 50)));
    // Nothing to do, so what's written here stays.
    s.connection().execute("UPDATE sqlite_stat1 SET stat = '51 51 1' WHERE idx = 'schema_sent'", []).unwrap();
    s.optimize().unwrap();
    assert_eq!(stat(&s, "schema_sent"), Some((51, 51)), "not read again");
    // Until there is one.
    for n in 0..5 {
        s.create("Bookmark", &obj(json!({"url": format!("https://x/{n}")})), "t").unwrap();
    }
    s.optimize().unwrap();
    assert_eq!(stat(&s, "schema_url"), Some((5, 5)));
}

/// maild asks for emails with changes to send Gmail, and for the outbox, before
/// every sync. Both match almost nothing, so without an index each read every
/// email: on a Pi with 1.3 GB of them, over two minutes each, every two minutes.
#[test]
fn the_mail_push_queries_use_indexes_not_a_scan() {
    let s = Store::open_in_memory().unwrap();
    let mut pending = query("Email", json!({"pending": true}));
    pending.limit = Some(1000);
    let mut outbox = query("Email", json!({"outbox": true, "sendError": {"$exists": false}}));
    outbox.limit = Some(4);
    let pending_plan = plan(&s, &pending);
    assert!(pending_plan.iter().any(|step| step.contains("schema_pending")), "{pending_plan:?}");
    let outbox_plan = plan(&s, &outbox);
    assert!(outbox_plan.iter().any(|step| step.contains("schema_outbox")), "{outbox_plan:?}");
}

/// With statistics from a store like the Pi's (many documents, a flag set on a
/// few), a filter on a rare boolean goes through its index, and still matches
/// only booleans: `true` isn't the number 1.
#[test]
fn boolean_filters_use_their_index_and_keep_their_types() {
    let mut s = with_indexes_for(&["Mail"]);
    // Mail has no schema, so a number can go where Email would only take a boolean.
    for i in 0..400 {
        s.create("Mail", &obj(json!({"n": i, "read": i % 3 == 0})), "t").unwrap();
    }
    let flagged: Vec<String> =
        (0..2).map(|_| s.create("Mail", &obj(json!({"pending": true})), "t").unwrap().id).collect();
    s.create("Mail", &obj(json!({"pending": 1})), "t").unwrap();
    s.create("Mail", &obj(json!({"pending": false})), "t").unwrap();
    s.connection().execute_batch("ANALYZE").unwrap();
    let pending = query("Mail", json!({"pending": true}));
    let steps = plan(&s, &pending);
    assert!(steps.iter().any(|step| step.contains("schema_pending")), "{steps:?}");
    assert_eq!(ids(&s.query(&pending).unwrap()), flagged);
    assert_eq!(s.query(&query("Mail", json!({"pending": false}))).unwrap().len(), 1);
    assert_eq!(s.query(&query("Mail", json!({"pending": 1}))).unwrap().len(), 1, "the number, not the trues");
    // A common value is cheaper read in order than through the index (two in three
    // are unread here), and the planner knows it; the index is for the rare ones.
    let mut unread = query("Mail", json!({"read": false}));
    unread.limit = Some(1000);
    assert_eq!(s.query(&unread).unwrap().len(), 266);
}

#[test]
fn search_finds_words_anywhere_and_treats_syntax_as_text() {
    let mut s = Store::open_in_memory().unwrap();
    let report = s
        .create("Mail", &obj(json!({"subject": "Quarterly report", "body": {"text": "numbers inside"}})), "t")
        .unwrap();
    s.create("Mail", &obj(json!({"subject": "Lunch"})), "t").unwrap();
    s.create("Note", &obj(json!({"text": "quarterly plans"})), "t").unwrap();
    assert_eq!(
        hit_ids(&s.search("quarterly report", None, 10, &[]).unwrap()),
        std::slice::from_ref(&report.id)
    );
    assert_eq!(
        hit_ids(&s.search("NUMBERS", Some("Mail"), 10, &[]).unwrap()),
        std::slice::from_ref(&report.id)
    );
    assert_eq!(s.search("quarterly", None, 10, &[]).unwrap().len(), 2);
    assert_eq!(s.search("quarterly", Some("Note"), 10, &[]).unwrap().len(), 1);
    for syntax in ["\"", "AND", "report*", "subject:x", "(", "NEAR(a b)", "   "] {
        assert!(s.search(syntax, None, 10, &[]).is_ok(), "{syntax}");
    }
    // An update re-indexes.
    s.update(&report.id, &obj(json!({"subject": "Annual summary"})), "t").unwrap();
    assert!(s.search("report", None, 10, &[]).unwrap().is_empty());
    assert_eq!(hit_ids(&s.search("annual", None, 10, &[]).unwrap()), [report.id]);
}

// ---- The compiled SQL agrees with a plain evaluation of the filter language ----

/// The filter language, evaluated directly on a document's JSON.
fn matches(filter: &Map<String, Value>, doc: &Value) -> bool {
    filter.iter().all(|(key, v)| match key.as_str() {
        "$and" => v.as_array().unwrap().iter().all(|f| matches(f.as_object().unwrap(), doc)),
        "$or" => v.as_array().unwrap().iter().any(|f| matches(f.as_object().unwrap(), doc)),
        "$not" => !matches(v.as_object().unwrap(), doc),
        field => {
            let found = lookup(doc, field);
            match v {
                Value::Object(ops) => ops.iter().all(|(op, arg)| op_holds(found, op, arg)),
                scalar => equals(found, scalar),
            }
        }
    })
}

fn lookup<'a>(doc: &'a Value, field: &str) -> Option<&'a Value> {
    field.split('.').try_fold(doc, |v, seg| match seg.parse::<usize>() {
        Ok(i) => v.as_array()?.get(i),
        Err(_) => v.as_object()?.get(seg),
    })
}

fn equals(found: Option<&Value>, want: &Value) -> bool {
    match (found, want) {
        (None | Some(Value::Null), Value::Null) => true,
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Some(Value::String(a)), Value::String(b)) => a == b,
        (Some(Value::Bool(a)), Value::Bool(b)) => a == b,
        _ => false,
    }
}

fn op_holds(found: Option<&Value>, op: &str, arg: &Value) -> bool {
    use std::cmp::Ordering;
    let order = || match (found, arg) {
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64().unwrap().partial_cmp(&b.as_f64().unwrap()),
        (Some(Value::String(a)), Value::String(b)) => Some(a.as_str().cmp(b.as_str())),
        _ => None,
    };
    match op {
        "$eq" => equals(found, arg),
        "$ne" => !equals(found, arg),
        "$gt" => order() == Some(Ordering::Greater),
        "$gte" => matches!(order(), Some(Ordering::Greater | Ordering::Equal)),
        "$lt" => order() == Some(Ordering::Less),
        "$lte" => matches!(order(), Some(Ordering::Less | Ordering::Equal)),
        "$in" => arg.as_array().unwrap().iter().any(|a| equals(found, a)),
        "$nin" => !arg.as_array().unwrap().iter().any(|a| equals(found, a)),
        "$exists" => found.is_some() == arg.as_bool().unwrap(),
        "$contains" => match found {
            Some(Value::Array(items)) => items.iter().any(|item| match arg {
                Value::Null => item.is_null(),
                _ => equals(Some(item), arg),
            }),
            _ => false,
        },
        _ => unreachable!("{op}"),
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % n
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize].clone()
    }
}

fn random_scalar(rng: &mut Rng) -> Value {
    rng.pick(&[
        json!(0),
        json!(1),
        json!(1.0),
        json!(2.5),
        json!(-3),
        json!("a"),
        json!("b"),
        json!("1"),
        json!(""),
        json!(true),
        json!(false),
        json!(null),
    ])
}

fn random_doc(rng: &mut Rng) -> Map<String, Value> {
    let mut m = Map::new();
    for field in ["a", "b", "c"] {
        if rng.below(4) > 0 {
            m.insert(field.into(), random_scalar(rng));
        }
    }
    if rng.below(3) > 0 {
        let items = (0..rng.below(4)).map(|_| random_scalar(rng)).collect();
        m.insert("arr".into(), Value::Array(items));
    }
    if rng.below(3) > 0 {
        m.insert("obj".into(), json!({"x": random_scalar(rng)}));
    }
    m
}

fn random_filter(rng: &mut Rng, depth: u32) -> Map<String, Value> {
    let mut f = Map::new();
    for _ in 0..1 + rng.below(2) {
        let choice = if depth > 2 { 3 + rng.below(7) } else { rng.below(10) };
        match choice {
            0 | 1 => {
                let key = if choice == 0 { "$and" } else { "$or" };
                let subs = (0..rng.below(3)).map(|_| Value::Object(random_filter(rng, depth + 1))).collect();
                f.insert(key.into(), Value::Array(subs));
            }
            2 => {
                f.insert("$not".into(), Value::Object(random_filter(rng, depth + 1)));
            }
            _ => {
                let field = rng.pick(&["a", "b", "c", "arr", "obj.x", "arr.0", "missing", "obj"]);
                let cond = match rng.below(11) {
                    0 => random_scalar(rng),
                    1 => json!({"$eq": random_scalar(rng)}),
                    2 => json!({"$ne": random_scalar(rng)}),
                    3 | 4 => {
                        let op = rng.pick(&["$gt", "$gte", "$lt", "$lte"]);
                        let arg = rng.pick(&[json!(0), json!(1), json!(2.5), json!("a"), json!("1")]);
                        json!({ op: arg })
                    }
                    5 => json!({"$in": (0..rng.below(3)).map(|_| random_scalar(rng)).collect::<Vec<_>>()}),
                    6 => json!({"$nin": (0..rng.below(3)).map(|_| random_scalar(rng)).collect::<Vec<_>>()}),
                    7 => json!({"$exists": rng.below(2) == 0}),
                    8 | 9 => json!({"$contains": random_scalar(rng)}),
                    _ => json!({"$gte": 0, "$lt": 2}),
                };
                f.insert(field.into(), cond);
            }
        }
    }
    f
}

/// Random documents and random filters: the SQL returns exactly the documents the
/// plain evaluator matches. `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn compiled_queries_agree_with_the_filter_language() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut s = Store::open_in_memory().unwrap();
        let mut docs = Vec::new();
        for _ in 0..60 {
            let d = s.create("T", &random_doc(&mut rng), "fuzz").unwrap();
            docs.push((d.id, Value::Object(d.data)));
        }
        for _ in 0..200 {
            let filter = random_filter(&mut rng, 0);
            let q = Query { filter: filter.clone(), limit: Some(1000), ..Query::all("T") };
            let got = ids(&s.query(&q).unwrap_or_else(|e| panic!("seed {seed}: {e}: {filter:?}")));
            let want: Vec<String> =
                docs.iter().filter(|(_, json)| matches(&filter, json)).map(|(id, _)| id.clone()).collect();
            assert_eq!(got, want, "seed {seed}: filter {}", Value::Object(filter));
        }
    }
}

// ---- History and undo ----

fn data(s: &Store, id: &str) -> Value {
    Value::Object(s.get(id).unwrap().data)
}

#[test]
fn history_lists_every_change_and_reads_old_versions() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"title": "one"})), "app.a").unwrap();
    s.update(&d.id, &obj(json!({"title": "two"})), "app.b").unwrap();
    s.update(&d.id, &obj(json!({"title": "two"})), "app.b").unwrap(); // no change, no version
    s.delete(&d.id, "app.c").unwrap();
    let h = s.history(&d.id).unwrap();
    let kinds: Vec<(Kind, &str)> = h.iter().map(|v| (v.kind, v.origin.as_str())).collect();
    assert_eq!(kinds, [(Kind::Create, "app.a"), (Kind::Update, "app.b"), (Kind::Delete, "app.c")]);
    assert_eq!(Value::Object(s.at(&d.id, h[0].change_set).unwrap()), json!({"title": "one"}));
    assert_eq!(Value::Object(s.at(&d.id, h[1].change_set).unwrap()), json!({"title": "two"}));
    assert_eq!(Value::Object(s.at(&d.id, h[2].change_set).unwrap()), json!({"title": "two"}));
    let other = s.create("Note", &Map::new(), "t").unwrap();
    assert!(matches!(s.at(&other.id, h[0].change_set), Err(Error::Invalid(_))));
    assert!(matches!(s.history("nope"), Err(Error::NotFound(_))));
}

#[test]
fn old_versions_survive_compaction() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Counter", &obj(json!({"n": 0})), "t").unwrap();
    for n in 1..=(COMPACT_AFTER * 2) {
        s.update(&d.id, &obj(json!({"n": n})), "t").unwrap();
    }
    let h = s.history(&d.id).unwrap();
    assert_eq!(h.len() as i64, COMPACT_AFTER * 2 + 1);
    assert_eq!(s.at(&d.id, h[5].change_set).unwrap()["n"], 5);
}

#[test]
fn undo_reverts_one_change_and_keeps_later_ones() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"title": "a", "body": "x", "tags": ["t"]})), "t").unwrap();
    s.update(&d.id, &obj(json!({"title": "b", "tags": null})), "t").unwrap();
    let edit = s.history(&d.id).unwrap().last().unwrap().change_set;
    s.update(&d.id, &obj(json!({"body": "y"})), "t").unwrap(); // later, a different field

    let undo = s.undo(edit, "user").unwrap();
    assert_eq!(data(&s, &d.id), json!({"title": "a", "body": "y", "tags": ["t"]}));
    let last = s.history(&d.id).unwrap().pop().unwrap();
    assert_eq!((last.change_set, last.undoes, last.origin.as_str()), (undo, Some(edit), "user"));
    // The JSON copy, search and queries follow.
    assert_eq!(s.search("a", Some("Note"), 10, &[]).unwrap().len(), 1);
    assert_eq!(s.query(&query("Note", json!({"tags": {"$contains": "t"}}))).unwrap().len(), 1);

    // Undoing the undo redoes the edit.
    s.undo(undo, "user").unwrap();
    assert_eq!(data(&s, &d.id), json!({"title": "b", "body": "y"}));
    let loro = s.loro(&d.id).unwrap();
    assert_eq!(s.get(&d.id).unwrap().data, loro_json::read(&loro), "the JSON copy matches the Loro doc");
}

#[test]
fn undo_of_a_field_changed_later_restores_the_old_value() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"title": "a"})), "t").unwrap();
    s.update(&d.id, &obj(json!({"title": "b"})), "t").unwrap();
    let edit = s.history(&d.id).unwrap()[1].change_set;
    s.update(&d.id, &obj(json!({"title": "c"})), "t").unwrap();
    s.undo(edit, "t").unwrap();
    assert_eq!(data(&s, &d.id), json!({"title": "a"}));
}

#[test]
fn undoing_creates_and_deletes() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"title": "keep me"})), "t").unwrap();
    let created = s.history(&d.id).unwrap()[0].change_set;
    s.delete(&d.id, "t").unwrap();
    let deleted = s.history(&d.id).unwrap()[1].change_set;

    let restore = s.undo(deleted, "t").unwrap();
    assert_eq!(data(&s, &d.id), json!({"title": "keep me"}));
    assert_eq!(s.search("keep", None, 10, &[]).unwrap().len(), 1);
    // A second undo of the same delete has nothing left to do.
    assert!(matches!(s.undo(deleted, "t"), Err(Error::Invalid(_))));
    s.undo(restore, "t").unwrap();
    assert!(matches!(s.get(&d.id), Err(Error::NotFound(_))));
    s.undo(deleted, "t").unwrap();
    s.undo(created, "t").unwrap();
    assert!(matches!(s.get(&d.id), Err(Error::NotFound(_))));
    assert!(s.query(&Query::all("Note")).unwrap().is_empty());
    let kinds: Vec<Kind> = s.history(&d.id).unwrap().iter().map(|v| v.kind).collect();
    use Kind::*;
    assert_eq!(kinds, [Create, Delete, Restore, Delete, Restore, Delete]);
}

#[test]
fn undo_refuses_what_it_cannot_do() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"n": 1})), "t").unwrap();
    s.update(&d.id, &obj(json!({"n": 2})), "t").unwrap();
    let edit = s.history(&d.id).unwrap()[1].change_set;
    s.delete(&d.id, "t").unwrap();
    assert!(matches!(s.undo(edit, "t"), Err(Error::Invalid(_))), "edits of a deleted document");
    assert!(matches!(s.undo(9999, "t"), Err(Error::Invalid(_))));
    let sets_before = s.change_sets(100).unwrap().len();
    let _ = s.undo(edit, "t");
    assert_eq!(s.change_sets(100).unwrap().len(), sets_before, "a refused undo leaves no change set");
}

#[test]
fn change_sets_list_recent_writes() {
    let mut s = Store::open_in_memory().unwrap();
    let a = s.create("Note", &Map::new(), "one").unwrap();
    s.update(&a.id, &obj(json!({"x": 1})), "two").unwrap();
    let sets = s.change_sets(10).unwrap();
    assert_eq!(sets.len(), 2);
    assert_eq!((sets[0].origin.as_str(), &sets[0].docs), ("two", &vec![a.id.clone()]));
    assert_eq!(s.change_sets(1).unwrap().len(), 1);
}

/// A database made by the first schema (before history) opens, migrates and works;
/// its old documents just have no history from before.
#[test]
fn version_1_databases_migrate() {
    let dir = std::env::temp_dir().join(format!("db-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v1.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute("INSERT INTO meta (key, value) VALUES ('peer', 7)", []).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
    }
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.peer, 7);
    let v: i64 = s.connection().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let d = s.create("Note", &obj(json!({"a": 1})), "t").unwrap();
    s.update(&d.id, &obj(json!({"a": 2})), "t").unwrap();
    s.undo(s.history(&d.id).unwrap()[1].change_set, "t").unwrap();
    assert_eq!(data(&s, &d.id), json!({"a": 1}));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undoing_an_edit_leaves_later_edits_to_the_list_alone() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("T", &obj(json!({"tags": ["a", "b"]})), "t").unwrap();
    let set = |s: &mut Store, tags: Value| {
        s.update(&d.id, &obj(json!({ "tags": tags })), "t").unwrap();
        s.history(&d.id).unwrap().last().unwrap().change_set
    };
    let tags = |s: &Store| s.get(&d.id).unwrap().data["tags"].clone();
    let added = set(&mut s, json!(["a", "b", "mid", "end"]));
    let removed = set(&mut s, json!(["b", "mid", "end"]));
    set(&mut s, json!(["new", "b", "mid", "end"]));
    let undo = s.undo(added, "t").unwrap();
    assert_eq!(tags(&s), json!(["new", "b"]));
    // Undone, redone, and undone again.
    s.undo(undo, "t").unwrap();
    assert_eq!(tags(&s), json!(["new", "b", "mid", "end"]));
    s.undo(added, "t").unwrap();
    assert_eq!(tags(&s), json!(["new", "b"]));
    s.undo(removed, "t").unwrap();
    let mut back: Vec<Value> = tags(&s).as_array().unwrap().clone();
    back.sort_by_key(|v| v.to_string());
    assert_eq!(back, [json!("a"), json!("b"), json!("new")]);
    // Versions before it read as they were.
    assert_eq!(s.at(&d.id, added).unwrap()["tags"], json!(["a", "b", "mid", "end"]));
}

/// Cards saves a game as its moves, all of them after each move. Written whole each time,
/// a document of 1.7 KB had 3,915 versions that took the Pi 2 to 3 s to read, for each save.
#[test]
fn adding_a_move_to_a_long_game_logs_only_the_move() {
    let mut s = Store::open_in_memory().unwrap();
    let moves = |n: usize| -> Vec<Value> {
        (0..n).map(|i| if i % 10 == 0 { json!("stock") } else { json!([i % 13, i % 7, 1]) }).collect()
    };
    let d = s.create("CardGame", &obj(json!({"steps": moves(200)})), "t").unwrap();
    let logged = |s: &Store| -> i64 {
        s.connection().query_row("SELECT sum(length(bytes)) FROM changes", [], |r| r.get(0)).unwrap()
    };
    s.update(&d.id, &obj(json!({"steps": moves(201)})), "t").unwrap();
    assert!(logged(&s) < 400, "{} bytes", logged(&s));
    for n in (150..201).rev().chain(151..260) {
        s.update(&d.id, &obj(json!({"steps": moves(n)})), "t").unwrap();
        assert_eq!(s.get(&d.id).unwrap().data["steps"], json!(moves(n)));
    }
    let bytes = s.loro(&d.id).unwrap().export(loro::ExportMode::Snapshot).unwrap().len();
    assert!(bytes < 20_000, "{bytes} bytes of history");
    assert!(s.verify(&d.id).unwrap());

    // An object among them is written as before, the list whole.
    let mixed = json!([[1, 2], {"a": 1}, [[3]]]);
    s.update(&d.id, &obj(json!({"steps": mixed})), "t").unwrap();
    assert_eq!(s.get(&d.id).unwrap().data["steps"], mixed);
    s.update(&d.id, &obj(json!({"steps": moves(3)})), "t").unwrap();
    assert_eq!(s.get(&d.id).unwrap().data["steps"], json!(moves(3)));
    assert!(s.verify(&d.id).unwrap());
}

/// Random lists of plain values, and of lists of them, set and undone newest first, then undone back
/// again: each undo gives exactly the list there was. `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn random_list_edits_undo_and_redo() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut s = Store::open_in_memory().unwrap();
        let random = |rng: &mut Rng| -> Value {
            let row = |rng: &mut Rng| -> Value { (0..rng.below(3)).map(|_| random_scalar(rng)).collect() };
            let rows = seed % 2 == 1;
            let item = |rng: &mut Rng| if rows && rng.below(3) > 0 { row(rng) } else { random_scalar(rng) };
            (0..rng.below(7)).map(|_| item(rng)).collect()
        };
        let first = random(&mut rng);
        let d = s.create("T", &obj(json!({ "list": first })), "t").unwrap();
        // The lists there have been, and the change set that made each from the one before.
        let mut were = vec![(0, first)];
        for step in 0..60 {
            if were.len() == 1 || rng.below(3) > 0 {
                let list = random(&mut rng);
                if list == were.last().unwrap().1 {
                    continue;
                }
                s.update(&d.id, &obj(json!({ "list": list })), "t").unwrap();
                were.push((s.history(&d.id).unwrap().last().unwrap().change_set, list));
            } else {
                let (set, list) = were.pop().unwrap();
                let undo = s.undo(set, "t").unwrap();
                if rng.below(2) == 0 {
                    were.push((s.undo(undo, "t").unwrap(), list));
                }
            }
            let data = obj(json!({ "list": were.last().unwrap().1 }));
            assert_eq!(s.get(&d.id).unwrap().data, data, "seed {seed} step {step}");
            assert_eq!(loro_json::read(&s.loro(&d.id).unwrap()), data, "seed {seed} step {step}: Loro");
        }
    }
}

/// A key a change touched: its name, value before and value after (None = absent).
type KeyChange = (String, Option<Value>, Option<Value>);

/// Random edits and undos of flat documents, against a model of the rule: undoing
/// a change set puts each key it touched back to its value before (removing it if
/// it was absent) and leaves other keys alone. The JSON copy always matches the
/// Loro document. `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn random_undos_follow_the_rule() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let keys = ["a", "b", "c", "d"];
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut s = Store::open_in_memory().unwrap();
        let d = s.create("T", &Map::new(), "t").unwrap();
        let mut model = Map::new();
        // Each update's change set and, per key it touched, (before, after).
        let mut edits: Vec<(i64, Vec<KeyChange>)> = Vec::new();
        for step in 0..60 {
            if edits.is_empty() || rng.below(3) > 0 {
                let mut patch = Map::new();
                for _ in 0..1 + rng.below(3) {
                    let key = rng.pick(&keys).to_string();
                    let v = if rng.below(4) == 0 { Value::Null } else { json!(rng.below(5)) };
                    patch.insert(key, v);
                }
                let mut touched = Vec::new();
                for (k, v) in &patch {
                    let before = model.get(k).cloned();
                    let after = (!v.is_null()).then(|| v.clone());
                    if before != after {
                        touched.push((k.clone(), before, after.clone()));
                        match after {
                            Some(v) => model.insert(k.clone(), v),
                            None => model.remove(k),
                        };
                    }
                }
                s.update(&d.id, &patch, "t").unwrap();
                if !touched.is_empty() {
                    let set = s.history(&d.id).unwrap().last().unwrap().change_set;
                    edits.push((set, touched));
                }
            } else {
                let (set, touched) = edits[rng.below(edits.len() as u64) as usize].clone();
                let mut changes = Vec::new();
                for (k, before, _) in &touched {
                    let now = model.get(k).cloned();
                    if now != *before {
                        changes.push((k.clone(), now, before.clone()));
                        match before {
                            Some(v) => model.insert(k.clone(), v.clone()),
                            None => model.remove(k),
                        };
                    }
                }
                match s.undo(set, "t") {
                    Ok(undo) => {
                        assert!(
                            !changes.is_empty(),
                            "seed {seed} step {step}: undo of {set} changed nothing"
                        );
                        edits.push((undo, changes));
                    }
                    Err(Error::Invalid(_)) => {
                        assert!(changes.is_empty(), "seed {seed} step {step}: refused undo")
                    }
                    Err(e) => panic!("{e}"),
                }
            }
            assert_eq!(s.get(&d.id).unwrap().data, model, "seed {seed} step {step}");
            assert_eq!(loro_json::read(&s.loro(&d.id).unwrap()), model, "seed {seed} step {step}: Loro");
        }
    }
}

/// Apply a live query's part to a client's copy of its result, the way
/// [`WatchEvent`]'s docs say to.
fn apply(list: &mut Vec<Doc>, event: WatchEvent) {
    match event {
        WatchEvent::Initial { docs, .. } => *list = docs,
        WatchEvent::Diff { added, changed, removed, order, .. } => {
            assert!(
                !(added.is_empty() && changed.is_empty() && removed.is_empty() && order.is_none()),
                "an empty diff was sent"
            );
            list.retain(|d| !removed.contains(&d.id));
            for doc in changed {
                let slot = list.iter_mut().find(|d| d.id == doc.id).expect("a changed doc is in the list");
                *slot = doc;
            }
            list.extend(added);
            if let Some(order) = order {
                assert_eq!(order.len(), list.len(), "order lists every document");
                list.sort_by_key(|d| order.iter().position(|id| *id == d.id).expect("in order"));
            }
        }
    }
}

use protocol::db::WatchEvent;

/// [`crate::Watches`], with what it sends collected and read.
struct Watches(crate::Watches);

impl Watches {
    fn new(s: &Store) -> crate::Result<Watches> {
        Ok(Watches(crate::Watches::new(s)?))
    }

    /// The first part of a result that's only one.
    fn add(&mut self, s: &Store, key: u64, q: Query) -> crate::Result<WatchEvent> {
        let mut parts = self.add_parts(s, key, q)?;
        assert_eq!(parts.len(), 1);
        Ok(parts.remove(0))
    }

    fn add_parts(&mut self, s: &Store, key: u64, q: Query) -> crate::Result<Vec<WatchEvent>> {
        let mut sent = Vec::new();
        self.0.add(s, key, q, &mut |at, part| {
            assert_eq!(at, key);
            sent.push(read_event(part.unwrap()));
        })?;
        Ok(sent)
    }

    fn refresh(&mut self, s: &Store) -> crate::Result<Vec<(u64, crate::Result<WatchEvent>)>> {
        let mut sent = Vec::new();
        self.0.refresh(s, &mut |key, part| sent.push((key, part.map(read_event))))?;
        Ok(sent)
    }

    fn remove(&mut self, key: u64) -> bool {
        self.0.remove(key)
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn stats(&self) -> (u64, u64) {
        self.0.stats()
    }
}

fn more(event: &WatchEvent) -> bool {
    matches!(event, WatchEvent::Initial { more: true, .. } | WatchEvent::Diff { more: true, .. })
}

fn read_event(json: String) -> WatchEvent {
    serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}"))
}

#[test]
fn live_queries_report_what_changed() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    let a = s.create("Task", &obj(json!({"n": 1, "done": false})), "t").unwrap();
    let q = Query {
        order_by: vec![OrderBy("n".into(), Direction::Asc)],
        limit: Some(2),
        ..query("Task", json!({"done": false}))
    };
    let mut list = Vec::new();
    apply(&mut list, w.add(&s, 7, q.clone()).unwrap());
    assert_eq!(ids(&list), [a.id.as_str()]);
    assert!(w.refresh(&s).unwrap().is_empty(), "the create before the watch was already in its result");

    // Added: the order says where.
    let b = s.create("Task", &obj(json!({"n": 0, "done": false})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let [(7, Ok(WatchEvent::Diff { added, order: Some(order), .. }))] = &parts[..] else {
        panic!("{parts:?}")
    };
    assert_eq!(ids(added), [b.id.as_str()]);
    assert_eq!(order, &[b.id.clone(), a.id.clone()]);
    for (_, part) in parts {
        apply(&mut list, part.unwrap());
    }

    // Changed in place: no order.
    s.update(&a.id, &obj(json!({"title": "x"})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let [(7, Ok(WatchEvent::Diff { changed, order: None, added, removed, .. }))] = &parts[..] else {
        panic!("{parts:?}")
    };
    assert!(added.is_empty() && removed.is_empty());
    assert_eq!(changed[0].data["title"], "x");
    apply(&mut list, parts.into_iter().next().unwrap().1.unwrap());

    // Several writes between refreshes become one part: a third task pushes `a`
    // past the limit, then `b` stops matching, so `a` is back and `c` is in.
    let c = s.create("Task", &obj(json!({"n": -1, "done": false})), "t").unwrap();
    s.update(&b.id, &obj(json!({"done": true})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    assert_eq!(parts.len(), 1);
    let part = parts.into_iter().next().unwrap().1.unwrap();
    let WatchEvent::Diff { added, removed, .. } = part.clone() else { panic!() };
    assert_eq!((ids(&added), removed), (vec![c.id.clone()], vec![b.id.clone()]));
    apply(&mut list, part);
    assert_eq!(list, s.query(&q).unwrap());

    // Deleting, and undoing the delete.
    s.delete(&c.id, "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let [(7, Ok(WatchEvent::Diff { removed, order: None, .. }))] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!(removed, &[c.id.as_str()]);
    let deleted = s.history(&c.id).unwrap().last().unwrap().change_set;
    s.undo(deleted, "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let [(7, Ok(WatchEvent::Diff { added, .. }))] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!(ids(added), [c.id.as_str()]);

    // Stopped: nothing more.
    assert!(w.remove(7));
    s.create("Task", &obj(json!({"n": -5, "done": false})), "t").unwrap();
    assert!(w.refresh(&s).unwrap().is_empty());
    assert!(w.is_empty());
}

/// Following one document by id, as a bound text field does: its own changes
/// arrive, a sibling's don't.
#[test]
fn a_live_query_can_follow_one_document() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    let a = s.create("Note", &obj(json!({"text": "one"})), "t").unwrap();
    let b = s.create("Note", &obj(json!({"text": "two"})), "t").unwrap();
    let WatchEvent::Initial { docs, .. } = w.add(&s, 1, query("Note", json!({"$id": a.id}))).unwrap() else {
        panic!()
    };
    assert_eq!(ids(&docs), [a.id.as_str()]);
    s.update(&b.id, &obj(json!({"text": "other"})), "t").unwrap();
    assert!(w.refresh(&s).unwrap().is_empty(), "another document");
    s.update(&a.id, &obj(json!({"text": "uno"})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let [(1, Ok(WatchEvent::Diff { changed, .. }))] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!(changed[0].data["text"], "uno");
}

/// Each part says the newest change set it reflects, so a writer can tell a
/// part made before its write from one made after.
#[test]
fn live_query_parts_say_what_change_set_they_are_as_of() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    let a = s.create("Note", &obj(json!({"text": "one"})), "t").unwrap();
    let created = s.newest_change_set().unwrap();
    let WatchEvent::Initial { as_of, .. } = w.add(&s, 1, query("Note", json!({"$id": a.id}))).unwrap() else {
        panic!()
    };
    assert_eq!(as_of, Some(created));
    let first = s.splice(&a.id, "text", 3, 0, "!", "t").unwrap();
    let second = s.splice(&a.id, "text", 4, 0, "?", "t").unwrap();
    assert!(second > first && first > created);
    let parts = w.refresh(&s).unwrap();
    let [(1, Ok(WatchEvent::Diff { changed, as_of, .. }))] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!(changed[0].data["text"], "one!?");
    assert_eq!(*as_of, Some(second), "as of the newest write the refresh covers");
}

#[test]
fn live_queries_rerun_only_for_changed_types_and_refuse_bad_queries() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    w.add(&s, 1, Query::all("Note")).unwrap();
    s.create("Task", &obj(json!({})), "t").unwrap();
    assert!(w.refresh(&s).unwrap().is_empty());
    assert_eq!(
        s.types_changed_between(0, s.newest_version().unwrap()).unwrap().into_iter().collect::<Vec<_>>(),
        ["Task"]
    );
    assert!(matches!(w.add(&s, 2, query("Note", json!({"a": {"$regex": "x"}}))), Err(Error::Invalid(_))));
    assert_eq!(w.len(), 1, "a refused query isn't added");
}

/// An import puts every document it makes in its first one's change set, so one
/// undo takes the import back. Each document that joins that set after a refresh
/// still reaches live queries, even once other writes have made newer sets.
#[test]
fn live_queries_see_documents_that_join_an_earlier_change_set() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    w.add(&s, 1, Query::all("Song")).unwrap();
    let mut added = |s: &Store| {
        let parts = w.refresh(s).unwrap();
        let [(1, Ok(WatchEvent::Diff { added, .. }))] = &parts[..] else { panic!("{parts:?}") };
        ids(added)
    };

    let first = s.create("Song", &obj(json!({"n": 1})), "import").unwrap();
    let set = s.history(&first.id).unwrap()[0].change_set;
    assert_eq!(added(&s), [first.id.as_str()]);

    let second = s.create_in("Song", &obj(json!({"n": 2})), "import", Some(set)).unwrap();
    assert_eq!(added(&s), [second.id.as_str()], "joined the newest change set");

    s.create("Note", &obj(json!({})), "someone").unwrap();
    let third = s.create_in("Song", &obj(json!({"n": 3})), "import", Some(set)).unwrap();
    assert_eq!(added(&s), [third.id.as_str()], "joined a change set older than the newest");
}

/// One thread read or archived among the 10,000 Mail lists used to re-run the
/// whole query, with dbd answering nothing else meanwhile.
#[test]
fn a_change_that_moves_nothing_is_patched_into_a_live_query_not_rerun() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches::new(&s).unwrap();
    let ids: Vec<String> = (0..4)
        .map(|n| s.create("T", &obj(json!({"date": n, "labels": ["INBOX"]})), "t").unwrap().id)
        .collect();
    let all =
        Query { order_by: vec![OrderBy("date".into(), Direction::Desc)], limit: Some(4), ..Query::all("T") };
    let inbox = Query { limit: Some(10), ..query("T", json!({"labels": {"$contains": "INBOX"}})) };
    w.add(&s, 1, all).unwrap();
    w.add(&s, 2, inbox).unwrap();
    w.refresh(&s).unwrap();
    let before = w.stats().1;

    s.update(&ids[1], &obj(json!({"labels": []})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let as_of = Some(s.newest_change_set().unwrap());
    let changed = vec![s.get(&ids[1]).unwrap()];
    let diff = |changed, removed| WatchEvent::Diff {
        as_of,
        added: vec![],
        changed,
        removed,
        order: None,
        more: false,
    };
    let parts: Vec<_> = parts.into_iter().map(|(key, part)| (key, part.unwrap())).collect();
    assert_eq!(parts, [(1, diff(changed, vec![])), (2, diff(vec![], vec![ids[1].clone()]))]);
    assert_eq!(w.stats().1, before, "neither re-ran");

    // Moved to the top, or gone from a full result: only the query knows what's where.
    s.update(&ids[0], &obj(json!({"date": 9})), "t").unwrap();
    w.refresh(&s).unwrap();
    assert_eq!(w.stats().1, before + 1);
    s.delete(&ids[0], "t").unwrap();
    w.refresh(&s).unwrap();
    assert_eq!(w.stats().1, before + 2);
}

/// A result or change over the size of a part comes in several, all but the last
/// marked `more`: an initial and then what to add, and of a change what's gone and the
/// order at the end. A document bigger than a part goes alone.
#[test]
fn big_live_query_results_and_changes_come_in_parts() {
    let mut s = Store::open_in_memory().unwrap();
    let mut w = Watches(crate::Watches::with_part_bytes(&s, 1000).unwrap());
    let note = |n: i64, size: usize| obj(json!({"n": n, "text": "x".repeat(size)}));
    let made: Vec<Doc> = [(0, 300), (1, 300), (2, 5000), (3, 300), (4, 300), (5, 300)]
        .map(|(n, size)| s.create("Note", &note(n, size), "t").unwrap())
        .into();
    let q = Query { order_by: vec![OrderBy("n".into(), Direction::Asc)], ..Query::all("Note") };
    let first = w.add_parts(&s, 1, q.clone()).unwrap();
    let sizes: Vec<usize> = first
        .iter()
        .map(|p| match p {
            WatchEvent::Initial { docs, .. } => docs.len(),
            WatchEvent::Diff { added, .. } => added.len(),
        })
        .collect();
    assert_eq!(sizes, [2, 1, 2, 1]);
    assert_eq!(first.iter().map(more).collect::<Vec<_>>(), [true, true, true, false]);
    let mut list = vec![made[0].clone()]; // what an `Initial` replaces
    first.into_iter().for_each(|p| apply(&mut list, p));
    assert_eq!(list, made);

    s.delete(&made[3].id, "t").unwrap();
    s.update(&made[0].id, &note(9, 600), "t").unwrap();
    for n in 6..9 {
        s.create("Note", &note(n, 600), "t").unwrap();
    }
    let parts: Vec<WatchEvent> = w.refresh(&s).unwrap().into_iter().map(|(_, p)| p.unwrap()).collect();
    assert_eq!(parts.iter().map(more).collect::<Vec<_>>(), [true, true, true, false]);
    for (i, p) in parts.iter().enumerate() {
        let WatchEvent::Diff { removed, order, .. } = p else { panic!("{p:?}") };
        assert_eq!((removed.len(), order.is_some()), if i == 3 { (1, true) } else { (0, false) });
    }
    parts.into_iter().for_each(|p| apply(&mut list, p));
    assert_eq!(list, s.query(&q).unwrap());
}

/// Regression (Pi, 2026-12-22): a query for 500 whole emails read and parsed them all
/// (568 MB), only for the bus to refuse the answer. It stops at the first document
/// that takes the answer over the most there may be.
#[test]
fn an_answer_too_big_to_send_stops_being_read() {
    let mut s = Store::open_in_memory().unwrap();
    for n in 0..20 {
        s.create("Note", &obj(json!({"n": n, "text": "x".repeat(1000)})), "t").unwrap();
    }
    let q = Query::all("Note");
    let whole = s.query_json(&q, usize::MAX).unwrap().len();
    assert_eq!(s.query_json(&q, whole).unwrap().len(), whole, "one that just fits");
    assert!(matches!(s.query_json(&q, whole - 1), Err(Error::TooBig { .. })));
    // Reading any further would fail differently.
    s.connection().execute("UPDATE doc_json SET json = '\"x\"' WHERE doc = 8", []).unwrap();
    assert!(matches!(s.query_json(&q, 5000), Err(Error::TooBig { most: 5000 })));
    assert!(matches!(s.query_json(&q, whole), Err(Error::Invalid(_))));
}

/// Search answers have the same limit, counting only what the caller may read.
#[test]
fn search_answers_too_big_to_send_stop_being_read() {
    use crate::find::Bounds;
    let mut s = Store::open_in_memory().unwrap();
    let ids: Vec<String> = (0..10)
        .map(|_| s.create("Note", &obj(json!({"text": "apple ".repeat(200)})), "t").unwrap().id)
        .collect();
    let fields = ["text".to_string()];
    let search = |bounds: Bounds| s.search_within("apple", None, 10, &fields, bounds);
    let all = |_: &str| true;
    assert_eq!(search(Bounds { allowed: &all, most: 20_000 }).unwrap().len(), 10);
    assert!(matches!(search(Bounds { allowed: &all, most: 5000 }), Err(Error::TooBig { .. })));
    let two = |id: &str| ids[..2].iter().any(|i| i == id);
    assert_eq!(search(Bounds { allowed: &two, most: 5000 }).unwrap().len(), 2);
    let p = protocol::db::FindParams { text: "apple".into(), fields: fields.to_vec(), ..Default::default() };
    assert!(matches!(s.find_within(&p, Bounds { allowed: &all, most: 5000 }), Err(Error::TooBig { .. })));
}

/// Random writes to random live queries (filters, orders, limits), refreshing
/// after random batches: applying every part to a client's copy always gives
/// what running the query again gives, and so does [`Store::query_json`].
/// `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn live_query_parts_rebuild_the_result() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut s = Store::open_in_memory().unwrap();
        // Some in many parts, of a document or a few each.
        let part_bytes = [crate::live::PART_BYTES, 1, 400][(seed % 3) as usize];
        let mut w = Watches(crate::Watches::with_part_bytes(&s, part_bytes).unwrap());
        let mut queries = Vec::new();
        let mut lists: Vec<Vec<Doc>> = Vec::new();
        for key in 0..6u64 {
            let order_by = match rng.below(3) {
                0 => Vec::new(),
                _ => vec![OrderBy(
                    rng.pick(&["a", "b", "obj.x"]).into(),
                    rng.pick(&[Direction::Asc, Direction::Desc]),
                )],
            };
            let q = Query {
                filter: if rng.below(3) == 0 { Map::new() } else { random_filter(&mut rng, 1) },
                order_by,
                limit: (rng.below(2) == 0).then(|| 1 + rng.below(6) as u32),
                offset: (rng.below(4) == 0).then(|| rng.below(3) as u32),
                fields: if rng.below(3) == 0 { vec!["a".into(), "c".into()] } else { Vec::new() },
                ..Query::all("T")
            };
            let mut list = Vec::new();
            for part in w.add_parts(&s, key, q.clone()).unwrap() {
                apply(&mut list, part);
            }
            queries.push(q);
            lists.push(list);
        }
        let mut live: Vec<String> = Vec::new();
        let mut sets: Vec<i64> = Vec::new();
        for step in 0..150 {
            match rng.below(10) {
                0..=3 => {
                    let doc_type = if rng.below(5) == 0 { "Other" } else { "T" };
                    let d = s.create(doc_type, &random_doc(&mut rng), "t").unwrap();
                    live.push(d.id);
                }
                4..=6 if !live.is_empty() => {
                    let id = rng.pick(&live);
                    let mut patch = random_doc(&mut rng);
                    if rng.below(3) == 0 {
                        patch.insert(rng.pick(&["a", "b", "c"]).into(), Value::Null);
                    }
                    s.update(&id, &patch, "t").unwrap();
                }
                7 if !live.is_empty() => {
                    let id = live.remove(rng.below(live.len() as u64) as usize);
                    s.delete(&id, "t").unwrap();
                }
                8 if !sets.is_empty() => {
                    // Undo something; refusals are fine, the result just mustn't drift.
                    let _ = s.undo(rng.pick(&sets), "t");
                    live = s
                        .connection()
                        .prepare("SELECT d.id FROM documents d JOIN doc_json j ON j.doc = d.doc")
                        .unwrap()
                        .query_map([], |r| r.get(0))
                        .unwrap()
                        .map(|r| r.unwrap())
                        .collect();
                }
                _ => {}
            }
            sets.push(s.newest_change_set().unwrap());
            if rng.below(4) == 0 {
                let parts = w.refresh(&s).unwrap();
                for (i, (key, part)) in parts.iter().enumerate() {
                    let part = part.as_ref().unwrap();
                    let last = parts.get(i + 1).is_none_or(|next| next.0 != *key);
                    assert_eq!(more(part), !last, "seed {seed} step {step}: {parts:?}");
                    apply(&mut lists[*key as usize], part.clone());
                }
                for (key, q) in queries.iter().enumerate() {
                    let docs = s.query(q).unwrap();
                    assert_eq!(lists[key], docs, "seed {seed} step {step} query {key}: {q:?}");
                    let json = serde_json::to_string(&protocol::db::DocsResult { docs }).unwrap();
                    assert_eq!(s.query_json(q, usize::MAX).unwrap(), json, "seed {seed} step {step}: {q:?}");
                }
            }
        }
    }
}

// --- Links, blobs, schemas, snapshots, diffs ----------------------------------

/// A fresh directory under the system temp dir, removed when dropped.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("db-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn link(id: &str) -> Value {
    json!({ "$link": id })
}

#[test]
fn links_are_followed_both_ways() {
    let mut s = Store::open_in_memory().unwrap();
    let c = s.create("Contact", &obj(json!({"name": "Ada"})), "t").unwrap();
    let e = s
        .create("Email", &obj(json!({"from": {"address": "ada@x", "contact": link(&c.id)}, "date": 1})), "t")
        .unwrap();
    let n = s
        .create("Note", &obj(json!({"refs": [link(&c.id), link(&e.id)], "loose": link("nobody")})), "t")
        .unwrap();

    let (out, back) = s.links(&c.id).unwrap();
    assert!(out.is_empty());
    let backs: Vec<(String, String)> = back.iter().map(|b| (b.id.clone(), b.path.clone())).collect();
    assert_eq!(backs, [(e.id.clone(), "from.contact".into()), (n.id.clone(), "refs.0".into())]);
    let (out, _) = s.links(&n.id).unwrap();
    let outs: Vec<(&str, &str, bool)> =
        out.iter().map(|l| (l.path.as_str(), l.id.as_str(), l.exists)).collect();
    assert_eq!(
        outs,
        [("loose", "nobody", false), ("refs.0", c.id.as_str(), true), ("refs.1", e.id.as_str(), true)]
    );

    // Queries: a field (or anything under it) linking to a document, any link to
    // it, and the documents another links to.
    let q = |t: &str, f: Value| ids(&s.query(&query(t, f)).unwrap());
    assert_eq!(q("Email", json!({"from": {"$link": c.id}})), [e.id.as_str()]);
    assert_eq!(q("Email", json!({"from.contact": {"$link": c.id}})), [e.id.as_str()]);
    assert!(q("Email", json!({"to": {"$link": c.id}})).is_empty());
    assert_eq!(q("Note", json!({"$linksTo": c.id})), [n.id.as_str()]);
    assert_eq!(q("Note", json!({"refs": {"$link": e.id}})), [n.id.as_str()]);
    assert_eq!(q("Email", json!({"$linkedFrom": n.id})), [e.id.as_str()]);
    assert_eq!(q("Contact", json!({"$not": {"$linkedFrom": n.id}})), Vec::<String>::new());
    // A field named like a prefix doesn't match: `ref` isn't `refs`.
    assert!(q("Note", json!({"ref": {"$link": c.id}})).is_empty());

    // Changing a field moves its link; deleting a document takes its links out of
    // both directions, and undoing the delete brings them back.
    s.update(&n.id, &obj(json!({"refs": [link(&e.id)]})), "t").unwrap();
    assert_eq!(s.links(&c.id).unwrap().1.len(), 1);
    s.delete(&e.id, "t").unwrap();
    assert!(s.links(&c.id).unwrap().1.is_empty());
    assert!(!s.links(&n.id).unwrap().0.iter().find(|l| l.id == e.id).unwrap().exists);
    let deleted = s.history(&e.id).unwrap().last().unwrap().change_set;
    s.undo(deleted, "t").unwrap();
    assert_eq!(s.links(&c.id).unwrap().1.len(), 1);

    for bad in [json!({"x": {"$link": 5}}), json!({"x": {"$link": "a", "y": 1}}), json!({"x": {"$link": ""}})]
    {
        assert!(matches!(s.create("Note", &obj(bad.clone()), "t"), Err(Error::Invalid(_))), "{bad}");
    }
    assert!(matches!(s.query(&query("Note", json!({"$linksTo": 3}))), Err(Error::Invalid(_))));
    assert!(matches!(s.links("nope"), Err(Error::NotFound(_))));
}

/// The links and blob_refs tables always match the links and blob references in
/// live documents' data, through random creates, updates, deletes and undos.
#[test]
fn link_and_blob_tables_follow_the_documents() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let hashes = [refs_hash(b"one"), refs_hash(b"two")];
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut s = Store::open_in_memory().unwrap();
        for h in &hashes {
            s.add_blob(h, 3).unwrap();
        }
        let mut docs: Vec<String> = Vec::new();
        let mut sets: Vec<i64> = Vec::new();
        for step in 0..80 {
            let value = |rng: &mut Rng, docs: &[String]| match rng.below(5) {
                0 if !docs.is_empty() => link(&rng.pick(docs)),
                1 => link("missing"),
                2 => json!({ "$blob": rng.pick(&hashes) }),
                3 => json!([link("x"), {"$blob": rng.pick(&hashes)}]),
                _ => json!(rng.below(3)),
            };
            match rng.below(6) {
                0 | 1 => {
                    let mut data = Map::new();
                    for k in ["a", "b"] {
                        data.insert(k.into(), value(&mut rng, &docs));
                    }
                    docs.push(s.create("T", &data, "t").unwrap().id);
                }
                2 | 3 if !docs.is_empty() => {
                    let id = rng.pick(&docs);
                    let patch = obj(json!({ rng.pick(&["a", "b", "c"]): value(&mut rng, &docs) }));
                    let _ = s.update(&id, &patch, "t");
                }
                4 if !docs.is_empty() => {
                    let _ = s.delete(&rng.pick(&docs), "t");
                }
                5 if !sets.is_empty() => {
                    let _ = s.undo(rng.pick(&sets), "t");
                }
                _ => {}
            }
            sets.push(s.newest_change_set().unwrap());
            check_ref_tables(&s, &format!("seed {seed} step {step}"));
        }
    }
}

fn refs_hash(data: &[u8]) -> String {
    crate::sha256::hex(data)
}

fn check_ref_tables(s: &Store, at: &str) {
    let conn = s.connection();
    let live: Vec<(i64, String)> = conn
        .prepare("SELECT doc, json FROM doc_json ORDER BY doc")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut want_links = Vec::new();
    let mut want_blobs = Vec::new();
    for (row, json) in &live {
        for r in refs::find(&serde_json::from_str(json).unwrap()).unwrap() {
            match r {
                refs::Ref::Link { path, id } => want_links.push((*row, path, id)),
                refs::Ref::Blob { path, hash } => want_blobs.push((*row, path, hash)),
            }
        }
    }
    let rows = |sql: &str| -> Vec<(i64, String, String)> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    want_links.sort();
    want_blobs.sort();
    assert_eq!(rows("SELECT src, path, dst FROM links ORDER BY src, path, dst"), want_links, "{at}: links");
    assert_eq!(
        rows("SELECT doc, path, hash FROM blob_refs ORDER BY doc, path, hash"),
        want_blobs,
        "{at}: blobs"
    );
}

#[test]
fn blobs_are_stored_once_by_hash_and_counted() {
    let dir = TempDir::new("blobs");
    // A half-written upload left by a crash is cleaned up when the store opens.
    std::fs::create_dir_all(dir.0.join("blobs")).unwrap();
    std::fs::write(dir.0.join("blobs").join(".incoming-crashed"), b"half").unwrap();
    let blobs = Blobs::new(dir.0.join("blobs")).unwrap();
    assert!(!dir.0.join("blobs").join(".incoming-crashed").exists());
    let mut s = Store::open_in_memory().unwrap();
    let bytes = b"hello, blob".repeat(100_000);
    let (hash, size) = blobs.write(&mut &bytes[..], blobs::MAX_BLOB_BYTES).unwrap();
    assert_eq!((hash.as_str(), size), (crate::sha256::hex(&bytes).as_str(), bytes.len() as u64));
    let path = blobs.path(&hash).unwrap();
    assert!(path.ends_with(format!("{}/{}", &hash[..2], &hash[2..])));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o444, "read-only");
    // The same bytes again: same blob, nothing new on disk.
    assert_eq!(blobs.write(&mut &bytes[..], blobs::MAX_BLOB_BYTES).unwrap().0, hash);
    let mut back = Vec::new();
    std::io::Read::read_to_end(&mut blobs.open(&hash).unwrap(), &mut back).unwrap();
    assert_eq!(back, bytes);

    // Documents may only refer to recorded blobs; references are counted.
    let doc = obj(json!({"file": {"$blob": hash}}));
    assert!(matches!(s.create("Note", &doc, "t"), Err(Error::Invalid(_))));
    assert_eq!(s.add_blob(&hash, size).unwrap().refs, 0);
    let d = s.create("Note", &doc, "t").unwrap();
    s.create("Note", &obj(json!({"files": [{"$blob": hash}, {"$blob": hash}]})), "t").unwrap();
    assert_eq!(s.blob_info(&hash).unwrap().refs, 3);
    s.delete(&d.id, "t").unwrap();
    assert_eq!(s.blob_info(&hash).unwrap().refs, 2);
    assert_eq!(s.add_blob(&hash, size).unwrap().size, size, "recording twice is harmless");

    // Too big: refused, and nothing is left behind.
    assert!(matches!(blobs.write(&mut &bytes[..], 10), Err(Error::Invalid(_))));
    let leftovers = std::fs::read_dir(blobs.dir())
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".incoming"));
    assert_eq!(leftovers.count(), 0);
    for bad in ["", "AB", "../etc/passwd", &"g".repeat(64)] {
        assert!(matches!(blobs.open(bad), Err(Error::Invalid(_))), "{bad}");
    }
    assert!(matches!(blobs.open(&"0".repeat(64)), Err(Error::NotFound(_))));
    assert!(matches!(s.blob_info(&"0".repeat(64)), Err(Error::NotFound(_))));
}

#[test]
fn usage_counts_documents_and_their_bytes_by_type() {
    let mut s = Store::open_in_memory().unwrap();
    for i in 0..3 {
        s.create("Note", &obj(json!({"text": "x".repeat(1000 * (i + 1))})), "t").unwrap();
    }
    s.create("Task", &obj(json!({"done": false})), "t").unwrap();
    let gone = s.create("Note", &obj(json!({"text": "deleted"})), "t").unwrap();
    s.delete(&gone.id, "t").unwrap();
    let all = s.usage(None).unwrap();
    assert_eq!((all["Note"].count, all["Task"].count), (3, 1), "live documents only");
    // The JSON copy alone is over 6,000 bytes; the Loro state adds to it.
    assert!(all["Note"].bytes > 6000 && all["Note"].bytes < 20_000, "{:?}", all["Note"]);
    let notes = s.usage(Some("Note")).unwrap();
    assert_eq!(notes.keys().collect::<Vec<_>>(), ["Note"]);
    assert_eq!(notes["Note"], all["Note"]);
    // Bytes, not characters: 3,000 é's are 6,000 bytes of JSON where 3,000 x's
    // are 3,000. (Counting characters, the two came out the same, but for the
    // Loro state, which compresses a repeated character to next to nothing.)
    s.create("Plain", &obj(json!({"text": "x".repeat(3000)})), "t").unwrap();
    s.create("Accented", &obj(json!({"text": "é".repeat(3000)})), "t").unwrap();
    let all = s.usage(None).unwrap();
    let more = all["Accented"].bytes - all["Plain"].bytes;
    assert!((3000..3200).contains(&more), "{more} more bytes for the accented text");
}

/// Regression (Pi, 2026-12-10): with statistics saying one type is nearly every
/// document (email, on a mail-heavy device), the grouped usage query scanned
/// doc_state and sorted by type, and its sorter held every document's JSON and
/// snapshot: a temporary file the size of the email, which overflowed /tmp and
/// failed as "database or disk is full". The per-type query must never sort.
#[test]
fn usage_never_sorts_the_documents_into_a_temporary_file() {
    let mut s = Store::open_in_memory().unwrap();
    for i in 0..20 {
        s.create(if i % 10 == 0 { "Note" } else { "Big" }, &obj(json!({"n": i})), "t").unwrap();
    }
    let before = s.usage(None).unwrap();
    let c = s.connection();
    c.execute_batch(
        "ANALYZE;
         DELETE FROM sqlite_stat1 WHERE tbl IN ('doc_json', 'doc_state');
         INSERT INTO sqlite_stat1 VALUES ('doc_json', 'doc_json_type', '1000000 1000000 1');
         ANALYZE sqlite_schema;",
    )
    .unwrap();
    let plan: Vec<String> = c
        .prepare(&format!("EXPLAIN QUERY PLAN {}", crate::USAGE_SQL))
        .unwrap()
        .query_map(["Big"], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(!plan.iter().any(|step| step.contains("TEMP B-TREE")), "{plan:?}");
    assert!(
        plan.iter().any(|step| step.starts_with("SEARCH j") && step.contains("(type=?)")),
        "finds the type by an index: {plan:?}"
    );
    assert_eq!(s.usage(None).unwrap(), before);
    assert_eq!((before["Big"].count, before["Note"].count), (18, 2));
}

#[test]
fn a_query_can_ask_for_only_some_fields() {
    let mut s = Store::open_in_memory().unwrap();
    let big = "x".repeat(100_000);
    s.create(
        "Email",
        &obj(json!({"from": {"address": "a@example.com"}, "date": 1, "subject": "Hi", "text": big})),
        "t",
    )
    .unwrap();
    let q = Query { fields: vec!["subject".into(), "date".into()], ..query("Email", json!({})) };
    let docs = s.query(&q).unwrap();
    assert_eq!(Value::Object(docs[0].data.clone()), json!({"subject": "Hi", "date": 1}));
    // A live query's parts are cut the same way.
    let mut w = Watches::new(&s).unwrap();
    let first = w.add(&s, 1, q).unwrap();
    assert!(serde_json::to_string(&first).unwrap().len() < 1000, "no body in the first part");
    s.update(&docs[0].id, &obj(json!({"subject": "Hello", "text": big.repeat(2)})), "t").unwrap();
    let parts = w.refresh(&s).unwrap();
    let part = serde_json::to_string(&parts[0].1.as_ref().unwrap()).unwrap();
    assert!(part.contains("Hello") && part.len() < 1000, "{part}");
}

/// Asked for by name, a field is exactly what the whole document has, whatever it
/// holds; one it hasn't got is left out, not null.
#[test]
fn fields_asked_for_are_as_the_whole_document_has_them() {
    let mut s = Store::open_in_memory().unwrap();
    let data = json!({
        "null": null, "no": false, "zero": 0, "float": 1.0, "big": 9_007_199_254_740_993i64,
        "text": "caf\u{e9} \"q\" \\ \n \u{1f600}", "digits": "12", "empty": "", "list": [1, "2", null, {"a": []}],
        "object": {"text": 1, "x.y": 2}, "a.b": 3, "with space": 4, "0": 5, "$x": 6, "it's": 7,
    });
    s.create("Thing", &obj(data.clone()), "t").unwrap();
    let mut names: Vec<String> = data.as_object().unwrap().keys().cloned().collect();
    names.push("missing".into());
    let ask = |fields: Vec<String>| {
        let docs = s.query(&Query { fields, ..query("Thing", json!({})) }).unwrap();
        Value::Object(docs[0].data.clone())
    };
    for name in &names {
        let want: Map<String, Value> =
            data.get(name).map(|v| (name.clone(), v.clone())).into_iter().collect();
        assert_eq!(ask(vec![name.clone()]), Value::Object(want), "{name}");
    }
    assert_eq!(ask(names.clone()), data, "names SQL can't pick among them");
    let plain = vec!["null".to_owned(), "float".into(), "list".into(), "float".into(), "missing".into()];
    assert_eq!(ask(plain), json!({"null": null, "float": 1.0, "list": [1, "2", null, {"a": []}]}));
    // More than are picked in SQL.
    let many = (0..3000).map(|i| format!("f{i}")).chain(["zero".to_owned()]).collect();
    assert_eq!(ask(many), json!({"zero": 0}));
}

#[test]
fn search_returns_titles_and_snippets_and_the_fields_asked_for() {
    let mut s = Store::open_in_memory().unwrap();
    let html = "<p>quarterly</p>".repeat(1000);
    let d = json!({"subject": "Numbers", "text": "The quarterly report is in", "html": html, "from": {"name": "Sam"}});
    let d = s.create("Mail", &obj(d), "t").unwrap();
    let hits = s.search("quarterly REPORT", None, 10, &[]).unwrap();
    assert_eq!(
        (hits.len(), hits[0].id.as_str(), hits[0].title.as_deref()),
        (1, d.id.as_str(), Some("Numbers"))
    );
    assert_eq!(hits[0].snippet.as_deref(), Some("The quarterly report is in"));
    assert!(hits[0].data.is_empty());
    let hits = s.search("quarterly", None, 10, &["from".into(), "html".into(), "missing".into()]).unwrap();
    assert_eq!(Value::Object(hits[0].data.clone()), json!({"from": {"name": "Sam"}, "html": html}));
    // A name SQL can't pick.
    s.update(&d.id, &obj(json!({"x y": 1})), "t").unwrap();
    let hits = s.search("quarterly", None, 10, &["x y".into()]).unwrap();
    assert_eq!(Value::Object(hits[0].data.clone()), json!({"x y": 1}));
}

/// An installed app's `schemes`: web and mail addresses, and `settings:` (which
/// app-host lets only Settings list). Nothing else.
#[test]
fn an_apps_schemes_are_web_mail_and_settings_addresses() {
    let mut s = Store::open_in_memory().unwrap();
    let app =
        |schemes: Value| obj(json!({"id": "org.moxon-os.settings", "name": "Settings", "schemes": schemes}));
    s.create("App", &app(json!(["settings"])), "t").unwrap();
    s.create("App", &app(json!(["https", "http"])), "t").unwrap();
    s.create("App", &app(json!(["mailto"])), "t").unwrap();
    assert!(matches!(s.create("App", &app(json!(["file"])), "t"), Err(Error::Invalid(_))));
}

#[test]
fn system_schemas_load_and_check_writes() {
    let all = schemas::all();
    assert_eq!(all.len(), 34);
    let mut s = Store::open_in_memory().unwrap();
    // Required fields, types and nested shapes are checked; unknown fields pass.
    let err = |r: Result<Doc>| match r {
        Err(Error::Invalid(why)) => why,
        other => panic!("{other:?}"),
    };
    assert!(
        err(s.create("Email", &obj(json!({"from": {"address": "a@x"}})), "t")).contains("date is required")
    );
    assert!(
        err(s.create("Email", &obj(json!({"from": {"name": "A"}, "date": 1})), "t")).contains("from.address")
    );
    assert!(
        err(s.create("Email", &obj(json!({"from": {"address": "a"}, "date": "today"})), "t"))
            .contains("date")
    );
    let ok =
        s.create("Email", &obj(json!({"from": {"address": "a"}, "date": 1, "x-mailer": "me"})), "t").unwrap();
    assert!(err(s.update(&ok.id, &obj(json!({"read": "yes"})), "t")).contains("read must be boolean"));
    assert!(
        err(s.create("TextDocument", &obj(json!({"format": "rtf"})), "t")).contains("format must be one of")
    );
    assert!(
        err(s.create("TextDocument", &obj(json!({"tags": ["ok", 3]})), "t"))
            .contains("tags.1 must be string")
    );
    s.create("TextDocument", &obj(json!({"title": "t", "format": "markdown", "tags": ["draft"]})), "t")
        .unwrap();
    assert!(
        err(s.create("Playlist", &obj(json!({"name": "p", "tracks": ["t1"]})), "t"))
            .contains("tracks.0 must be a link")
    );
    s.create("Playlist", &obj(json!({"name": "p", "tracks": [link("t1")]})), "t").unwrap();
    assert!(err(s.create("Contact", &obj(json!({"name": ""})), "t")).contains("too short"));
    assert!(err(s.create("Bookmark", &obj(json!({"title": "Servo"})), "t")).contains("url is required"));
    s.create("Bookmark", &obj(json!({"url": "https://servo.org/", "title": "Servo"})), "t").unwrap();
    assert!(err(s.create("PageVisit", &obj(json!({"title": "Servo"})), "t")).contains("url is required"));
    s.create("PageVisit", &obj(json!({"url": "https://servo.org/", "title": "Servo"})), "t").unwrap();
    let palette = |colors: Value| obj(json!({"name": "Brand", "colors": colors}));
    assert!(err(s.create("Palette", &palette(json!([])), "t")).contains("colors"));
    assert!(err(s.create("Palette", &palette(json!([{"name": "red"}])), "t")).contains("colors.0"));
    s.create("Palette", &palette(json!([{"color": "oklch(60% 0.2 30)", "name": "red"}])), "t").unwrap();
    let feed = s.create("Feed", &obj(json!({"url": "https://blog.example.com/feed.xml"})), "t").unwrap();
    assert!(
        err(s.create("FeedItem", &obj(json!({"feed": link(&feed.id)})), "t")).contains("key is required")
    );
    assert!(
        err(s.create("FeedItem", &obj(json!({"feed": feed.id, "key": "g1"})), "t"))
            .contains("must be a link")
    );
    s.create(
        "FeedItem",
        &obj(json!({"feed": link(&feed.id), "key": "g1", "title": "Hi", "read": false})),
        "t",
    )
    .unwrap();
    // Chat: a message links to its conversation, which links to its account.
    let account = s.create("ChatAccount", &obj(json!({"service": "dummy", "user": "@me:x"})), "t").unwrap();
    assert!(
        err(s.create(
            "Conversation",
            &obj(json!({"account": link(&account.id), "remoteId": "!r", "kind": "dm"})),
            "t"
        ))
        .contains("kind must be one of")
    );
    let room =
        s.create("Conversation", &obj(json!({"account": link(&account.id), "remoteId": "!r"})), "t").unwrap();
    assert!(
        err(s.create("Message", &obj(json!({"conversation": "!r", "sent": 1})), "t"))
            .contains("must be a link")
    );
    s.create(
        "Message",
        &obj(json!({"conversation": link(&room.id), "sent": 1, "text": "hi", "reactions": [{"emoji": "👍", "count": 1, "mine": true}]})),
        "t",
    )
    .unwrap();
    // Types without a schema take anything.
    s.create("Whatever", &obj(json!({"date": "today"})), "t").unwrap();

    // Each x-indexes field has an expression index the compiled query uses.
    let index_names: Vec<String> = s
        .connection()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'schema_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(index_names.contains(&"schema_date".to_string()), "{index_names:?}");
    // One per field, whichever schemas list it; an older database's per-type
    // index goes when the indexes are next made to match.
    s.connection()
        .execute_batch("CREATE INDEX schema_Email_date ON doc_json (type, json_extract(json, '$.date'))")
        .unwrap();
    schemas::sync_indexes(s.connection()).unwrap();
    let count = |name: &str| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = ?1", [name], |r| {
                r.get(0)
            })
            .unwrap()
    };
    assert_eq!((count("schema_date"), count("schema_Email_date")), (1, 0));
    let q = Query { order_by: vec![OrderBy("date".into(), Direction::Desc)], ..query("Email", json!({})) };
    let compiled = query::compile(&q).unwrap();
    let plan: Vec<String> = s
        .connection()
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .unwrap()
        .query_map(rusqlite::params_from_iter(&compiled.params), |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(plan.iter().any(|p| p.contains("schema_date")), "{plan:?}");

    // A schema using a keyword the checker doesn't implement doesn't load.
    let unsupported =
        r#"{"title": "X", "type": "object", "properties": {"a": {"type": "string", "pattern": "^a"}}}"#;
    assert!(schemas::load("X", unsupported).unwrap_err().contains("pattern"));
    assert!(schemas::load("X", r#"{"title": "Y", "type": "object"}"#).is_err());
}

#[test]
fn diffs_between_versions_list_changed_fields() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"a": 1, "o": {"x": 1}, "arr": [1, 2]})), "t").unwrap();
    s.update(&d.id, &obj(json!({"a": 2, "o": {"y": 2}, "b": 3, "arr": [1]})), "t").unwrap();
    let h = s.history(&d.id).unwrap();
    let changes = s.diff(&d.id, h[0].change_set, h[1].change_set).unwrap();
    let got: Vec<(&str, Option<Value>, Option<Value>)> =
        changes.iter().map(|c| (c.path.as_str(), c.before.clone(), c.after.clone())).collect();
    assert_eq!(
        got,
        [
            ("a", Some(json!(1)), Some(json!(2))),
            ("arr", Some(json!([1, 2])), Some(json!([1]))),
            ("b", None, Some(json!(3))),
            ("o.y", None, Some(json!(2))),
        ]
    );
    assert_eq!(s.diff(&d.id, 0, h[0].change_set).unwrap().len(), 3, "everything is new at creation");
    assert!(s.diff(&d.id, h[1].change_set, h[1].change_set).unwrap().is_empty());
    assert!(matches!(s.diff(&d.id, 999, h[1].change_set), Err(Error::Invalid(_))));
}

/// A version 2 database (before links) migrates, and links already in documents'
/// data are found.
#[test]
fn version_2_databases_migrate_and_backfill_links() {
    let dir = TempDir::new("migrate-v2");
    let path = dir.0.join("v2.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute("INSERT INTO meta (key, value) VALUES ('peer', 7)", []).unwrap();
        conn.execute("INSERT INTO documents (id, type, created, updated) VALUES ('n1', 'Note', 1, 1)", [])
            .unwrap();
        conn.execute(
            r#"INSERT INTO doc_json (doc, type, json) VALUES (1, 'Note', '{"to": {"$link": "n2"}}')"#,
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO documents (id, type, created, updated) VALUES ('n2', 'Note', 1, 1)", [])
            .unwrap();
        conn.execute(r#"INSERT INTO doc_json (doc, type, json) VALUES (2, 'Note', '{"to": {"$link": "n1"}, "bad": {"$link": 1}}')"#, []).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
    }
    let s = Store::open(&path).unwrap();
    let rows: Vec<(String, String)> = s
        .connection()
        .prepare("SELECT path, dst FROM links")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    // A document with a malformed link keeps its data but gets no links.
    assert_eq!(rows, [("to".to_string(), "n2".to_string())]);
    assert_eq!(s.links("n2").unwrap().1[0].id, "n1");
}

#[test]
fn splicing_text_edits_a_field_as_collaborative_text() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"title": "hello", "meta": {"n": 1}})), "t").unwrap();
    // A plain string becomes text on the first splice; positions are characters.
    s.splice(&d.id, "title", 5, 0, " wörld", "t").unwrap();
    assert_eq!(data(&s, &d.id)["title"], "hello wörld");
    s.splice(&d.id, "title", 6, 5, "there", "t").unwrap();
    assert_eq!(data(&s, &d.id)["title"], "hello there");
    // Missing fields and maps are created.
    s.splice(&d.id, "meta.body", 0, 0, "x", "t").unwrap();
    s.splice(&d.id, "draft.text", 0, 0, "y", "t").unwrap();
    assert_eq!(
        data(&s, &d.id),
        json!({"title": "hello there", "meta": {"n": 1, "body": "x"}, "draft": {"text": "y"}})
    );
    // Searchable, in history, and undoable like any change.
    assert_eq!(hit_ids(&s.search("there", None, 5, &[]).unwrap()), [d.id.as_str()]);
    let last = s.history(&d.id).unwrap().last().unwrap().change_set;
    s.undo(last, "t").unwrap();
    assert!(data(&s, &d.id).get("draft").and_then(|v| v.get("text")).is_none());
    // An edit that changes nothing writes nothing; bad ranges and paths are refused.
    assert_eq!(s.splice(&d.id, "title", 0, 0, "", "t").unwrap(), 0);
    assert!(matches!(s.splice(&d.id, "title", 50, 0, "x", "t"), Err(Error::Invalid(_))));
    assert!(
        matches!(s.splice(&d.id, "title", 1, usize::MAX, "", "t"), Err(Error::Invalid(_))),
        "no overflow"
    );
    assert!(matches!(s.splice(&d.id, "meta.n", 0, 0, "x", "t"), Err(Error::Invalid(_))));
    assert!(matches!(s.splice(&d.id, "title..x", 0, 0, "x", "t"), Err(Error::Invalid(_))));
    assert!(matches!(s.splice("nope", "title", 0, 0, "x", "t"), Err(Error::NotFound(_))));
    // A merge patch can still replace the whole field.
    s.update(&d.id, &obj(json!({"title": "fresh"})), "t").unwrap();
    assert_eq!(data(&s, &d.id)["title"], "fresh");
    assert!(s.verify(&d.id).unwrap());
}

#[test]
fn typing_undone_together_is_redone_together() {
    // An empty field, and one with words in it already.
    for start in ["", "héllo "] {
        let mut s = Store::open_in_memory().unwrap();
        let d = s.create("Note", &obj(json!({"title": "", "body": start})), "t").unwrap();
        let at = start.chars().count();
        let mut last: Vec<i64> = ["x", "y", "z"]
            .iter()
            .enumerate()
            .map(|(i, c)| s.splice(&d.id, "body", at + i, 0, c, "t").unwrap())
            .collect();
        // Back and forth more than once: each undo is itself undone.
        for _ in 0..2 {
            last = last.iter().rev().map(|&c| s.undo(c, "t").unwrap()).collect();
            assert_eq!(data(&s, &d.id)["body"], start);
            last = last.iter().rev().map(|&c| s.undo(c, "t").unwrap()).collect();
            assert_eq!(data(&s, &d.id)["body"], format!("{start}xyz"));
        }
        assert!(s.verify(&d.id).unwrap());
    }
}

#[test]
fn undoing_an_edit_leaves_later_edits_to_the_text_alone() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"body": "one two three"})), "t").unwrap();
    let insert = s.splice(&d.id, "body", 4, 0, "and ", "t").unwrap();
    let delete = s.splice(&d.id, "body", 11, 6, "", "t").unwrap();
    assert_eq!(data(&s, &d.id)["body"], "one and two");
    // Before it, inside it and after it.
    s.splice(&d.id, "body", 0, 0, "zéro ", "t").unwrap();
    s.splice(&d.id, "body", 10, 0, "!", "t").unwrap();
    assert_eq!(data(&s, &d.id)["body"], "zéro one a!nd two");
    let undone = s.undo(insert, "t").unwrap();
    assert_eq!(data(&s, &d.id)["body"], "zéro one !two");
    s.undo(delete, "t").unwrap();
    assert_eq!(data(&s, &d.id)["body"], "zéro one !two three");
    s.undo(undone, "t").unwrap();
    let back = data(&s, &d.id)["body"].as_str().unwrap().to_owned();
    assert!(back.starts_with("zéro one ") && back.contains('!') && back.ends_with("two three"), "{back}");
    assert!(s.verify(&d.id).unwrap());
}

#[test]
fn splicing_nothing_into_a_plain_string_writes_nothing() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Note", &obj(json!({"body": "hi"})), "t").unwrap();
    assert_eq!(s.splice(&d.id, "body", 0, 0, "", "t").unwrap(), 0);
    assert_eq!(s.history(&d.id).unwrap().len(), 1);
    assert!(s.verify(&d.id).unwrap());
}

#[test]
fn creators_are_recorded_and_backfilled_by_the_migration() {
    let dir = std::env::temp_dir().join(format!("db-creator-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v3.db");
    let old = {
        let mut s = Store::open(&path).unwrap();
        let d = s.create("Note", &obj(json!({"a": 1})), "org.x.old").unwrap();
        // Make it look like a version 3 database, from before creators (and before
        // version 5's pins and version blobs, version 6's version order and version
        // 7's change set indexes, version 8's cache, version 9's sync and version 10's titles).
        s.connection()
            .execute_batch(
                "DROP TRIGGER email_rows_insert; DROP TRIGGER email_rows_update; DROP TRIGGER email_rows_delete; DROP TABLE email_rows; DROP TABLE titles; DROP TABLE sync_sent; DELETE FROM meta WHERE key IN ('sync_seq', 'sync_types', 'titles_from');
                 DROP TABLE cache_refs; DROP TABLE cache; DROP INDEX changes_set; DROP INDEX change_sets_undoes;
                 DROP INDEX documents_creator; ALTER TABLE documents DROP COLUMN creator;
                 DROP TABLE version_blobs; ALTER TABLE doc_versions DROP COLUMN pinned;
                 DROP INDEX doc_versions_seq; ALTER TABLE doc_versions DROP COLUMN seq; DELETE FROM meta WHERE key = 'version_seq';",
            )
            .unwrap();
        s.connection().pragma_update(None, "user_version", 3).unwrap();
        d.id
    };
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.creator(&old).unwrap().as_deref(), Some("org.x.old"));
    let new = s.create("Note", &obj(json!({"a": 2})), "org.x.new").unwrap();
    s.update(&new.id, &obj(json!({"a": 3})), "someone.else").unwrap();
    assert_eq!(s.creator(&new.id).unwrap().as_deref(), Some("org.x.new"), "updates don't change it");
    let mine = s.query(&query("Note", json!({"$createdBy": "org.x.new"}))).unwrap();
    // One document by its id, as a bound field follows it.
    assert_eq!(ids(&s.query(&query("Note", json!({"$id": new.id}))).unwrap()), std::slice::from_ref(&new.id));
    assert!(s.query(&query("Note", json!({"$id": 7}))).is_err());
    // Or any of a list, as audiod reads a queue's tracks.
    let both = s.query(&query("Note", json!({"$id": [new.id, old, "no-such-id"]}))).unwrap();
    assert_eq!(both.len(), 2);
    assert!(s.query(&query("Note", json!({"$id": []}))).is_err());
    assert!(s.query(&query("Note", json!({"$id": [new.id, 7]}))).is_err());
    let many: Vec<String> = (0..10_001).map(|i| format!("id{i}")).collect();
    assert!(s.query(&query("Note", json!({"$id": many}))).is_err());
    assert!(s.query(&query("Note", json!({"$id": &many[..10_000]}))).unwrap().is_empty());
    assert_eq!(ids(&mine), std::slice::from_ref(&new.id));
    assert!(s.query(&query("Note", json!({"$createdBy": 3}))).is_err());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guarded_writes_roll_back_when_the_result_is_out_of_reach() {
    let mut s = Store::open_in_memory().unwrap();
    let family = obj(json!({"album": "Family"}));
    // A create outside the guard isn't made at all.
    let refused = s.guarded(family.clone(), |s| s.create("Photo", &obj(json!({"album": "Work"})), "app"));
    assert!(matches!(refused, Err(Error::Denied(_))), "{refused:?}");
    assert!(s.query(&Query::all("Photo")).unwrap().is_empty());
    let d =
        s.guarded(family.clone(), |s| s.create("Photo", &obj(json!({"album": "Family"})), "app")).unwrap();
    // Nor is an update that moves it out, or a splice.
    let moved = s.guarded(family.clone(), |s| s.update(&d.id, &obj(json!({"album": "Work"})), "app"));
    assert!(matches!(moved, Err(Error::Denied(_))));
    let spliced = s.guarded(family.clone(), |s| s.splice(&d.id, "album", 0, 6, "Work", "app"));
    assert!(matches!(spliced, Err(Error::Denied(_))));
    assert_eq!(data(&s, &d.id), json!({"album": "Family"}));
    assert_eq!(s.history(&d.id).unwrap().len(), 1, "nothing refused was recorded");
    assert!(s.verify(&d.id).unwrap());
    // Inside it is fine, and without a guard anything goes.
    s.guarded(family.clone(), |s| s.update(&d.id, &obj(json!({"year": 2024})), "app")).unwrap();
    s.update(&d.id, &obj(json!({"album": "Work"})), "system").unwrap();
    assert!(!s.matches(&d.id, &family).unwrap());
    assert!(s.matches(&d.id, &obj(json!({"year": 2024}))).unwrap());
    assert!(matches!(s.matches("nope", &family), Err(Error::NotFound(_))));
}

// --- History compaction ------------------------------------------------------

/// The time compaction runs at in these tests: noon UTC on day 20601 of the epoch
/// (2026-05-28, a Thursday). Days with `d % 7 == 4` are Mondays.
const NOW: i64 = 20601 * retention::DAY_MS + 12 * HOUR;
const HOUR: i64 = 60 * 60 * 1000;

/// Noon (plus `hour`) on epoch day `day`.
fn day(day: i64, hour: i64) -> i64 {
    day * retention::DAY_MS + hour * HOUR
}

/// Date the newest change set `at`, and return it.
fn dated(s: &Store, at: i64) -> i64 {
    let set = s.newest_change_set().unwrap();
    s.conn.execute("UPDATE change_sets SET at = ?2 WHERE id = ?1", rusqlite::params![set, at]).unwrap();
    set
}

/// Patch document `id` with `patch`, dated `at`; returns the change set.
fn edit_at(s: &mut Store, id: &str, patch: Value, at: i64) -> i64 {
    s.update(id, &obj(patch), "t").unwrap();
    dated(s, at)
}

fn kept(s: &Store, id: &str) -> Vec<i64> {
    s.history(id).unwrap().iter().map(|v| v.change_set).collect()
}

#[test]
fn compaction_keeps_recent_history_then_the_last_of_each_day_then_of_each_week() {
    let mut s = Store::open_in_memory().unwrap();
    let id = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
    let created = dated(&s, day(20000, 0));
    // Over a year old, so weekly. Days 20227 to 20233 are one week, 20234 (a Monday)
    // to 20240 the next.
    let a = edit_at(&mut s, &id, json!({"n": 1}), day(20228, 0));
    let b = edit_at(&mut s, &id, json!({"n": 2}), day(20230, 0));
    let c = edit_at(&mut s, &id, json!({"n": 3}), day(20234, 0));
    let d = edit_at(&mut s, &id, json!({"n": 4}), day(20235, 0));
    // A hundred days old, so daily; f is pinned.
    let e = edit_at(&mut s, &id, json!({"n": 5}), day(20500, 1));
    let f = edit_at(&mut s, &id, json!({"n": 6}), day(20500, 2));
    let g = edit_at(&mut s, &id, json!({"n": 7}), day(20500, 3));
    let h = edit_at(&mut s, &id, json!({"n": 8}), day(20501, 0));
    s.pin(&id, f, true).unwrap();
    // Recent: all kept.
    let i = edit_at(&mut s, &id, json!({"n": 9}), day(20590, 1));
    let j = edit_at(&mut s, &id, json!({"n": 10}), day(20590, 2));
    assert!(matches!(s.pin(&id, 999, true), Err(Error::NotFound(_))));

    let (versions, _) = s.thin_history(NOW, &Retention::default()).unwrap();
    assert_eq!(versions, 3);
    assert_eq!(kept(&s, &id), vec![created, b, d, f, g, h, i, j]);
    assert!(!kept(&s, &id).iter().any(|v| [a, c, e].contains(v)));
    assert!(s.history(&id).unwrap().iter().find(|v| v.change_set == f).unwrap().pinned);
    // Kept versions still read back, and diffs span the gaps.
    assert_eq!(s.at(&id, d).unwrap()["n"], 4);
    assert_eq!(s.diff(&id, b, d).unwrap().len(), 1);
    // A second pass finds nothing more.
    assert_eq!(s.thin_history(NOW, &Retention::default()).unwrap().0, 0);
}

/// Thinned a few documents at a time (as dbd does, so other requests get in
/// between), history loses just what one pass over all of it drops.
#[test]
fn thinning_in_batches_drops_what_one_pass_does() {
    let build = || {
        let mut s = Store::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for d in 0..7 {
            let id = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
            // Document d: d + 1 edits on each of two old days, and one recent.
            for n in 0..=d {
                edit_at(&mut s, &id, json!({"n": n + 1}), day(20500, n));
                edit_at(&mut s, &id, json!({"n": n + 100}), day(20501, n));
            }
            edit_at(&mut s, &id, json!({"n": 999}), day(20590, 1));
            ids.push(id);
        }
        (s, ids)
    };
    let r = Retention::default();
    let (mut whole, ids) = build();
    let cutoff = whole.thin_cutoff(NOW, &r).unwrap();
    let all = whole.thin_versions(NOW, &r, cutoff, 0, i64::MAX).unwrap();
    assert_eq!(all.next, None);
    // Of each old day's d + 1 edits the last stays: 2 * (0 + 1 + … + 6) go.
    assert_eq!(all.versions, 42);

    for rows in [1, 5, 11] {
        let (mut s, ids2) = build();
        let (mut versions, mut after, mut batches) = (0, 0, 0);
        loop {
            let t = s.thin_versions(NOW, &r, cutoff, after, rows).unwrap();
            versions += t.versions;
            batches += 1;
            let Some(next) = t.next else { break };
            assert!(next > after, "each batch moves on");
            after = next;
        }
        assert_eq!(versions, 42, "{rows} rows a batch");
        assert!(batches > 1, "{rows} rows a batch took {batches}");
        for (a, b) in ids.iter().zip(&ids2) {
            assert_eq!(kept(&s, b).len(), kept(&whole, a).len(), "{rows} rows a batch");
        }
    }
}

/// Thinning reads no version newer than the cutoff, and loses nothing by it: the
/// cutoff is the newest change set a droppable version could share a day with.
#[test]
fn thinning_reads_only_versions_old_enough_to_go() {
    let r = Retention::default();
    let mut s = Store::open_in_memory().unwrap();
    // Nothing old: nothing to read at all.
    let young = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
    for n in 0..5 {
        edit_at(&mut s, &young, json!({"n": n + 1}), NOW - 3 * retention::DAY_MS + n);
    }
    assert_eq!(s.thin_cutoff(NOW, &r).unwrap(), 0);
    assert_eq!(s.thin_versions(NOW, &r, 0, 0, i64::MAX).unwrap().versions, 0);

    // A day that straddles the 30 days: edits just past them and one just short of
    // them, all on one UTC day. A day keeps the last written of its versions, and
    // nothing under 30 days old goes.
    let edge = NOW - r.keep_all;
    let start = edge - edge % retention::DAY_MS;
    assert!(edge - start > 3 && start + retention::DAY_MS - edge > 1, "NOW is not at a day's edge");
    let id = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
    edit_at(&mut s, &id, json!({"n": 1}), edge - 2);
    edit_at(&mut s, &id, json!({"n": 2}), edge - 1);
    edit_at(&mut s, &id, json!({"n": 3}), edge + 1);
    // One made since, which is never read; and then an old one written last, as
    // after a clock was set back: the cutoff goes by the time, so it reaches it.
    edit_at(&mut s, &id, json!({"n": 4}), NOW - retention::DAY_MS);
    edit_at(&mut s, &id, json!({"n": 5}), edge - 3);
    let cutoff = s.thin_cutoff(NOW, &r).unwrap();
    let newest: i64 = s.conn.query_row("SELECT max(id) FROM change_sets", [], |row| row.get(0)).unwrap();
    assert_eq!(cutoff, newest, "the newest old change set");
    // The two old ones before the last written go. Reading every version (no
    // cutoff) then finds nothing the cutoff left behind.
    let with = s.thin_versions(NOW, &r, cutoff, 0, i64::MAX).unwrap().versions;
    assert_eq!(with, 2);
    assert_eq!(s.thin_versions(NOW, &r, i64::MAX, 0, i64::MAX).unwrap().versions, 0, "nothing was missed");
    assert_eq!(s.get(&id).unwrap().data["n"], 5);
}

#[test]
fn compaction_drops_change_sets_once_nothing_needs_them() {
    let mut s = Store::open_in_memory().unwrap();
    let id = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
    let gone = edit_at(&mut s, &id, json!({"n": 1}), day(20500, 1));
    edit_at(&mut s, &id, json!({"n": 2}), day(20500, 2));
    // An undone change set stays while the undo points at it.
    let undone = edit_at(&mut s, &id, json!({"n": 3}), day(20501, 1));
    s.undo(undone, "t").unwrap();
    dated(&s, day(20501, 2));
    let r = Retention::default();
    // The thinned change set's update is still logged, unfolded, so it stays.
    assert_eq!(s.thin_history(NOW, &r).unwrap(), (2, 0));
    // Fold the log (every COMPACT_AFTER updates), then it can go.
    for n in 0..COMPACT_AFTER {
        s.update(&id, &obj(json!({"m": n})), "t").unwrap();
    }
    let (_, change_sets) = s.thin_history(NOW, &r).unwrap();
    assert_eq!(change_sets, 1);
    assert!(matches!(s.change_set(gone), Err(Error::NotFound(_))));
    assert!(s.change_set(undone).is_ok());
}

#[test]
fn compaction_leaves_history_dated_while_the_clock_was_unset() {
    let mut s = Store::open_in_memory().unwrap();
    let id = s.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
    // 1970: written before the network set the clock.
    let a = edit_at(&mut s, &id, json!({"n": 1}), 1_000);
    let b = edit_at(&mut s, &id, json!({"n": 2}), 2_000);
    s.thin_history(NOW, &Retention::default()).unwrap();
    assert!(kept(&s, &id).contains(&a) && kept(&s, &id).contains(&b));
}

#[test]
fn compaction_deletes_only_the_blobs_nothing_needs() {
    let dir = TempDir::new("sweep");
    let blobs = Blobs::new(dir.0.join("blobs")).unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let put = |s: &mut Store, bytes: &[u8], created: i64| {
        let (hash, size) = blobs.write(&mut &bytes[..], blobs::MAX_BLOB_BYTES).unwrap();
        s.add_blob(&hash, size).unwrap();
        s.conn
            .execute("UPDATE blobs SET created = ?2 WHERE hash = ?1", rusqlite::params![hash, created])
            .unwrap();
        hash
    };
    let old = day(20100, 0);
    let live = put(&mut s, b"live", old);
    let thinned = put(&mut s, b"thinned", old);
    let in_kept = put(&mut s, b"in a kept version", old);
    let deleted = put(&mut s, b"of a deleted doc", old);
    let unused = put(&mut s, b"never used", old);
    let fresh = put(&mut s, b"just uploaded", NOW - HOUR);
    let unset = put(&mut s, b"stored in 1970", 1_000);
    let blob = |h: &str| json!({"$blob": h});

    s.create("Note", &obj(json!({"f": blob(&live)})), "t").unwrap();
    // Used only by a version thinned out: later that day the field changed.
    let b = s.create("Note", &obj(json!({})), "t").unwrap().id;
    dated(&s, day(20100, 0));
    edit_at(&mut s, &b, json!({"f": blob(&thinned)}), day(20500, 1));
    edit_at(&mut s, &b, json!({"f": null}), day(20500, 2));
    // Used by the last version of a day, which is kept.
    let c = s.create("Note", &obj(json!({})), "t").unwrap().id;
    dated(&s, day(20100, 0));
    edit_at(&mut s, &c, json!({"f": blob(&in_kept)}), day(20500, 1));
    edit_at(&mut s, &c, json!({"f": null}), day(20501, 1));
    // A deleted document keeps its blobs, so undoing the delete works.
    let d = s.create("Note", &obj(json!({"f": blob(&deleted)})), "t").unwrap().id;
    dated(&s, day(20100, 0));
    s.delete(&d, "t").unwrap();
    dated(&s, day(20100, 1));
    // A file the database never recorded (a crash before add_blob), long ago,
    // and one written just now.
    let (stray, stray_size) = blobs.write(&mut &b"stray"[..], blobs::MAX_BLOB_BYTES).unwrap();
    let long_ago =
        std::time::UNIX_EPOCH + std::time::Duration::from_millis((NOW - 2 * retention::DAY_MS) as u64);
    std::fs::File::open(blobs.path(&stray).unwrap()).unwrap().set_modified(long_ago).unwrap();
    let (uploading, _) = blobs.write(&mut &b"being uploaded"[..], blobs::MAX_BLOB_BYTES).unwrap();

    let done = compact_history(&mut s, &blobs, NOW, &Retention::default(), &Default::default()).unwrap();
    assert_eq!(done.blobs, 3, "{done:?}");
    assert_eq!(done.blob_bytes, (b"thinned".len() + b"never used".len()) as u64 + stray_size);
    for h in [&thinned, &unused, &stray] {
        assert!(matches!(blobs.open(h), Err(Error::NotFound(_))), "{h} should be gone");
        assert!(matches!(s.blob_info(h), Err(Error::NotFound(_))));
    }
    for h in [&live, &in_kept, &deleted, &fresh, &unset] {
        assert!(blobs.open(h).is_ok() && s.blob_info(h).is_ok(), "{h} should stay");
    }
    assert!(blobs.open(&uploading).is_ok(), "a fresh file the database doesn't know yet stays");
    // Undoing the delete still finds its blob.
    let delete = s.history(&d).unwrap().last().unwrap().change_set;
    s.undo(delete, "t").unwrap();
    assert_eq!(s.get(&d).unwrap().data["f"], blob(&deleted));
    assert_eq!(
        compact_history(&mut s, &blobs, NOW, &Retention::default(), &Default::default()).unwrap().blobs,
        0
    );
}

#[test]
fn upgrading_records_the_blobs_of_existing_versions() {
    let dir = TempDir::new("version-blobs");
    let path = dir.0.join("test.db");
    let blobs = Blobs::new(dir.0.join("blobs")).unwrap();
    let rows = |s: &Store| -> Vec<(i64, i64, String)> {
        s.conn
            .prepare("SELECT doc, change_set, hash FROM version_blobs ORDER BY doc, change_set, hash")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let before = {
        let mut s = Store::open(&path).unwrap();
        let mut hashes = Vec::new();
        for bytes in [&b"one"[..], b"two"] {
            let (h, n) = blobs.write(&mut &bytes[..], blobs::MAX_BLOB_BYTES).unwrap();
            s.add_blob(&h, n).unwrap();
            hashes.push(h);
        }
        let id = s.create("Note", &obj(json!({"a": {"$blob": hashes[0]}})), "t").unwrap().id;
        s.update(&id, &obj(json!({"b": {"$blob": hashes[1]}})), "t").unwrap();
        s.update(&id, &obj(json!({"a": null})), "t").unwrap();
        s.delete(&id, "t").unwrap();
        s.create("Note", &obj(json!({"none": 1})), "t").unwrap();
        let rows = rows(&s);
        assert_eq!(rows.len(), 1 + 2 + 1 + 1, "create, update, update, delete");
        // Back to schema version 4, as a database from before compaction (and
        // version 6's version order and version 7's change set indexes, version 8's cache, version 9's sync and version 10's titles).
        s.conn
            .execute_batch(
                "DROP TRIGGER email_rows_insert; DROP TRIGGER email_rows_update; DROP TRIGGER email_rows_delete; DROP TABLE email_rows; DROP TABLE titles; DROP TABLE sync_sent; DELETE FROM meta WHERE key IN ('sync_seq', 'sync_types', 'titles_from');
                 DROP TABLE cache_refs; DROP TABLE cache; DROP INDEX changes_set; DROP INDEX change_sets_undoes;
                 DROP TABLE version_blobs; ALTER TABLE doc_versions DROP COLUMN pinned;
                 DROP INDEX doc_versions_seq; ALTER TABLE doc_versions DROP COLUMN seq; DELETE FROM meta WHERE key = 'version_seq'; PRAGMA user_version = 4;",
            )
            .unwrap();
        rows
    };
    let s = Store::open(&path).unwrap();
    assert_eq!(rows(&s), before);
}

/// `optimize` samples a big index rather than reading all of it. On the Pi, an
/// unlimited ANALYZE (the 0x10 bit missing from the mask) read about 900 MB of
/// indexes before dbd could serve, whenever a table grew tenfold or had an
/// index without statistics.
#[test]
fn optimize_samples_big_indexes_rather_than_reading_them() {
    let s = Store::open_in_memory().unwrap();
    // Shaped like the schema indexes: a leading column with few values (`type`).
    s.connection()
        .execute_batch(
            "CREATE TABLE big (n INTEGER);
             WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r WHERE i < 50000)
             INSERT INTO big SELECT i FROM r;
             CREATE INDEX big_kind ON big (n % 3, n);",
        )
        .unwrap();
    s.optimize().unwrap();
    let stat: String = s
        .connection()
        .query_row("SELECT stat FROM sqlite_stat1 WHERE idx = 'big_kind'", [], |r| r.get(0))
        .unwrap();
    // Read in full, the rows per leading value would be exact: "50000 16667 1".
    // Sampled, it stops counting after the limit (2000 rows).
    let per_kind: u64 = stat.split(' ').nth(1).unwrap().parse().unwrap();
    assert!(per_kind < 16667, "{stat}");
}

/// Regression (Pi, 2026-12-10): sampled, doc_json_type's statistics said a type
/// has about 400 documents where there were 28,000 emails, so scanning the type
/// beat looking up 100 `gmailId`s in their index (90 s). `optimize` reads that
/// small index in full, and the lookup wins again.
#[test]
fn optimize_counts_each_type_exactly_so_lookups_beat_scanning_it() {
    let mut s = with_indexes_for(&["Big", "Note"]);
    for i in 0..5000 {
        s.create(if i % 10 == 0 { "Note" } else { "Big" }, &obj(json!({"gmailId": format!("g{i}")})), "t")
            .unwrap();
    }
    // Sampled like the Pi's (each schema index narrows a type to 2 rows).
    s.connection()
        .execute_batch(
            "PRAGMA analysis_limit = 400; ANALYZE;
             UPDATE sqlite_stat1 SET stat = '5000 401 2' WHERE idx = 'schema_gmailId';
             ANALYZE sqlite_schema;",
        )
        .unwrap();
    let ids: Vec<Value> = (0..100).map(|i| json!(format!("g{}", i * 7))).collect();
    let q = Query { limit: Some(1000), ..query("Big", json!({"gmailId": {"$in": ids}})) };
    let before = plan(&s, &q);
    assert!(before.iter().any(|step| step.contains("doc_json_type")), "the regression's plan: {before:?}");
    s.optimize().unwrap();
    let stat: String = s
        .connection()
        .query_row("SELECT stat FROM sqlite_stat1 WHERE idx = 'doc_json_type'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stat, "5000 2500 1");
    let after = plan(&s, &q);
    assert!(after.iter().any(|step| step.contains("schema_gmailId (type=? AND <expr>=?)")), "{after:?}");
    let limit: i64 = s.connection().query_row("PRAGMA analysis_limit", [], |r| r.get(0)).unwrap();
    assert_eq!(limit, 400, "left as it was");
}

/// Documents alike in every sort key go by when they were made, the way of the
/// last key, whichever index answers the query and however it's paged.
#[test]
fn ties_go_by_creation_the_way_of_the_last_key() {
    let mut s = Store::open_in_memory().unwrap();
    // `date` has an index; `rank` doesn't.
    for n in 0..40 {
        s.create("Mail", &obj(json!({"n": n, "date": n % 4, "rank": n % 4, "same": 1})), "t").unwrap();
    }
    let ordered = |keys: &[(&str, Direction)], limit: u32, offset: u32| -> Vec<i64> {
        let q = Query {
            order_by: keys.iter().map(|(k, d)| OrderBy((*k).into(), *d)).collect(),
            limit: Some(limit),
            offset: Some(offset),
            ..Query::all("Mail")
        };
        s.query(&q).unwrap().iter().map(|d| d.data["n"].as_i64().unwrap()).collect()
    };
    use Direction::{Asc, Desc};
    let mut up: Vec<i64> = (0..40).collect();
    assert_eq!(ordered(&[], 100, 0), up, "no keys: oldest first");
    assert_eq!(ordered(&[("same", Desc)], 100, 0), up.iter().rev().copied().collect::<Vec<_>>());
    up.sort_by_key(|n| (n % 4, *n));
    let down: Vec<i64> = up.iter().rev().copied().collect();
    for key in ["date", "rank"] {
        assert_eq!(ordered(&[(key, Asc)], 100, 0), up, "{key}");
        assert_eq!(ordered(&[(key, Desc)], 100, 0), down, "{key}");
        assert_eq!(ordered(&[("same", Asc), (key, Desc)], 100, 0), down, "{key}: the last key's way");
        let pages: Vec<i64> = (0..6).flat_map(|page| ordered(&[(key, Desc)], 7, page * 7)).collect();
        assert_eq!(pages, down, "{key}, paged");
    }
}

/// Regression (Pi, 2026-12-22): the newest email by `$created` took 2.5 s. No index
/// has that order, and SQLite carried every email's JSON into the sort.
#[test]
fn sorting_without_an_index_reads_only_the_documents_returned() {
    let mut s = Store::open_in_memory().unwrap();
    for n in 0..30 {
        let doc_type = if n % 3 == 0 { "Talk" } else { "Mail" };
        s.create(doc_type, &obj(json!({"n": n, "even": n % 2 == 0, "text": "x"})), "t").unwrap();
        // Times of their own, last changed in the opposite order to being made.
        let times = "UPDATE documents SET created = 1000 + ?1, updated = 9000 - ?1
             WHERE doc = (SELECT max(doc) FROM documents)";
        s.connection().execute(times, [n]).unwrap();
    }
    let sorted = |key: &str, dir: Direction, limit: u32| Query {
        order_by: vec![OrderBy(key.into(), dir)],
        limit: Some(limit),
        ..query("Mail", json!({}))
    };
    let ns = |q: &Query| -> Vec<i64> {
        s.query(q).unwrap().iter().map(|d| d.data["n"].as_i64().unwrap()).collect()
    };
    use Direction::{Asc, Desc};
    assert_eq!(ns(&sorted("$created", Desc, 4)), [29, 28, 26, 25]);
    assert_eq!(ns(&sorted("$created", Asc, 3)), [1, 2, 4]);
    assert_eq!(ns(&sorted("$updated", Desc, 3)), [1, 2, 4]);
    assert_eq!(ns(&sorted("n", Desc, 100)).len(), 20);
    let mut q = sorted("$created", Desc, 2);
    q.offset = Some(1);
    q.filter = obj(json!({"even": true}));
    q.fields = vec!["n".into()];
    assert_eq!(ns(&q), [26, 22]);
    assert_eq!(s.query(&q).unwrap()[0].data.len(), 1, "only the fields asked for");
    q.fields = vec!["n".into(), "odd.name".into()];
    assert_eq!(ns(&q), [26, 22], "fields that can't be picked out in SQL");

    for key in ["$created", "$updated"] {
        let rows = crate::query::compile_rows(&sorted(key, Desc, 1)).unwrap();
        let mut stmt = s.connection().prepare(&format!("EXPLAIN QUERY PLAN {}", rows.sql)).unwrap();
        let steps =
            stmt.query_map(rusqlite::params_from_iter(&rows.params), |r| r.get::<_, String>(3)).unwrap();
        let steps: Vec<String> = steps.collect::<rusqlite::Result<_>>().unwrap();
        assert!(
            steps[0].contains("doc_json USING COVERING INDEX"),
            "no document is read to sort by {key}: {steps:?}"
        );
    }
    let by_date = |doc_type| Query { doc_type: String::from(doc_type), ..sorted("date", Desc, 1) };
    assert!(!crate::query::sorts(&by_date("Email")), "an index has this order");
    assert!(crate::query::sorts(&by_date("Mail")), "but only for the types it holds");
}

/// Regression (Pi, 2026-12-22): the newest email took 6 s, and the newest 7
/// 0.2 s. Ties always went oldest first, so `date desc` needed sorting even from
/// its index, and sampled statistics said a type has 126 documents, so for a few
/// rows SQLite read all 12,000 emails and sorted them instead.
#[test]
fn the_newest_few_of_a_type_come_from_the_index_unsorted() {
    let mut s = with_indexes_for(&["Mail", "Talk", "Note"]);
    for i in 0..5000 {
        let doc_type = ["Mail", "Mail", "Mail", "Talk", "Note"][i % 5];
        let data = json!({
            "date": i / 3, "threadId": format!("t{}", i / 10), "from": {"address": format!("a{}@x", i % 500)},
        });
        s.create(doc_type, &obj(data), "t").unwrap();
    }
    let newest = |doc_type: &str, filter: Value, limit: u32| Query {
        order_by: vec![OrderBy("date".into(), Direction::Desc)],
        limit: Some(limit),
        ..query(doc_type, filter)
    };
    let unsorted = |s: &Store, when: &str| {
        for (doc_type, limit) in [("Mail", 1), ("Mail", 6), ("Mail", 7), ("Mail", 50), ("Talk", 1)] {
            let p = plan(s, &newest(doc_type, json!({}), limit));
            assert!(p.iter().any(|step| step.contains("schema_date (type=?)")), "{when}, {limit}: {p:?}");
            assert!(!p.iter().any(|step| step.contains("TEMP B-TREE")), "{when}, {limit}: {p:?}");
        }
    };
    // The Pi's statistics: exact for doc_json_type alone, the rest sampled.
    s.connection()
        .execute_batch(
            "PRAGMA analysis_limit = 0; ANALYZE;
             DELETE FROM sqlite_stat4 WHERE idx LIKE 'schema\\_%' ESCAPE '\\';
             UPDATE sqlite_stat1 SET stat = '23233 126 126' WHERE idx LIKE 'schema\\_%' ESCAPE '\\';
             UPDATE sqlite_stat1 SET stat = '23233 126 5' WHERE idx = 'schema_date';
             UPDATE sqlite_stat1 SET stat = '29582 91 91' WHERE idx = 'schema_uid';
             ANALYZE sqlite_schema;",
        )
        .unwrap();
    unsorted(&s, "the Pi's statistics");

    s.optimize().unwrap();
    unsorted(&s, "after optimize");
    let stat = |s: &Store, idx: &str| -> String {
        let sql = "SELECT stat FROM sqlite_stat1 WHERE idx = ?1";
        s.connection().query_row(sql, [idx], |r| r.get(0)).unwrap()
    };
    // Every type has 1667 documents on average, and every (type, thread) 3 or so.
    assert_eq!(stat(&s, "schema_uid"), "5000 1667 1667", "a field no document has narrows nothing");
    assert_eq!(stat(&s, "schema_threadId"), "5000 1667 4");
    // Read from the index alone: samples would mean reading documents.
    let sampled = "SELECT count(*) FROM sqlite_stat4 WHERE idx LIKE 'schema\\_%' ESCAPE '\\'";
    assert_eq!(s.connection().query_row(sampled, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    // One sender's or one thread's few emails are looked up, not picked out of
    // every email newest first (which the sampled counts made look as good).
    for (field, value, index) in
        [("from.address", "a7@x", "schema_from_address"), ("threadId", "t7", "schema_threadId")]
    {
        let p = plan(&s, &newest("Mail", json!({field: value}), 50));
        assert!(
            p.iter().any(|step| step.contains(&format!("{index} (type=? AND <expr>=?)"))),
            "{field}: {p:?}"
        );
    }

    // Counts that are about right are left alone, and read again once they aren't.
    let doctor = |s: &Store, stat: &str| {
        let sql = "UPDATE sqlite_stat1 SET stat = ?1 WHERE idx = 'schema_uid'";
        s.connection().execute(sql, [stat]).unwrap();
    };
    doctor(&s, "4900 1600 1600");
    s.optimize().unwrap();
    assert_eq!(stat(&s, "schema_uid"), "4900 1600 1600");
    doctor(&s, "4000 1600 1600");
    s.optimize().unwrap();
    assert_eq!(stat(&s, "schema_uid"), "5000 1667 1667");
}

/// An email-like document: a big HTML body (unlike the rest, compressible only
/// so far) and its text.
fn mail_data(i: usize) -> Map<String, Value> {
    let html: String = (0..1500)
        .map(|n| {
            format!(
                "<td style=\"padding:{}px;color:#{:06x}\">htmlword{} </td>\n",
                n % 9,
                (n + i) * 7919 % 0xff_ffff,
                n
            )
        })
        .collect();
    obj(json!({"subject": format!("mail {i}"), "text": format!("textword {i}"), "html": html, "n": i}))
}

fn state_bytes(s: &Store, id: &str) -> i64 {
    s.connection()
        .query_row(
            "SELECT length(snapshot) + (SELECT IFNULL(sum(length(bytes)), 0) FROM changes c WHERE c.doc = s.doc)
             FROM doc_state s JOIN documents d ON d.doc = s.doc WHERE d.id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn trimming_drops_history_and_unset_fields_for_good() {
    let mut s = Store::open_in_memory().unwrap();
    let mail = s.create("Mail", &mail_data(1), "maild").unwrap();
    for read in [true, false, true] {
        s.update(&mail.id, &obj(json!({"read": read})), "maild").unwrap();
    }
    // Removing the field by an update leaves it in the state: Loro keeps it.
    let other = s.create("Mail", &mail_data(2), "maild").unwrap();
    let full = state_bytes(&s, &other.id);
    s.update(&other.id, &obj(json!({"html": null})), "maild").unwrap();
    assert!(state_bytes(&s, &other.id) > full / 2, "an update frees little");

    let before = state_bytes(&s, &mail.id);
    let t = s.trim(&Query::all("Mail"), &["html".into()], 0, 100, "osctl").unwrap();
    assert_eq!((t.looked_at, t.trimmed, t.next), (2, 2, None));
    assert!(t.bytes_after * 5 < t.bytes_before, "{t:?}");
    assert!(state_bytes(&s, &mail.id) * 5 < before);
    let data = s.get(&mail.id).unwrap().data;
    assert_eq!(
        Value::Object(data.clone()),
        json!({"subject": "mail 1", "text": "textword 1", "n": 1, "read": true})
    );
    assert!(s.verify(&mail.id).unwrap());
    // The HTML's words are out of search too; the rest are still found.
    assert!(s.search("htmlword7", None, 10, &[]).unwrap().is_empty());
    assert_eq!(hit_ids(&s.search("textword", None, 10, &[]).unwrap()).len(), 2);

    // One version is left, of the state as it is now; undoing it does nothing.
    let history = s.history(&mail.id).unwrap();
    assert_eq!(history.len(), 1);
    let trim_set = history[0].change_set;
    assert_eq!((history[0].origin.as_str(), history[0].kind), ("osctl", Kind::Update));
    assert_eq!(s.at(&mail.id, trim_set).unwrap(), data);
    assert!(s.undo(trim_set, "test").is_err());

    // Later edits are recorded, read back and undone as before.
    let set = s.update(&mail.id, &obj(json!({"read": false, "flag": 1})), "maild").unwrap();
    let edit = s.history(&mail.id).unwrap()[1].change_set;
    assert_eq!(s.at(&mail.id, edit).unwrap(), set.data);
    assert_eq!(s.diff(&mail.id, trim_set, edit).unwrap().len(), 2);
    s.undo(edit, "test").unwrap();
    assert_eq!(s.get(&mail.id).unwrap().data, data);
    assert!(s.verify(&mail.id).unwrap());
    // And folding logged updates into the snapshot keeps it trimmed.
    for i in 0..COMPACT_AFTER {
        s.update(&mail.id, &obj(json!({"n": i})), "maild").unwrap();
    }
    assert!(state_bytes(&s, &mail.id) * 5 < before);
    assert!(s.verify(&mail.id).unwrap());
}

#[test]
fn trimming_makes_an_old_emails_page_tree_whole() {
    use loro::{ExportMode, ValueOrContainer};
    let mut s = Store::open_in_memory().unwrap();
    let kids: Vec<Value> = (0..200).map(|n| json!({"tag": "p", "children": [format!("Line {n}")]})).collect();
    let tree = json!({"tag": "div", "children": kids});
    let data = obj(json!({
        "from": {"address": "a@example.com"}, "date": 1, "subject": "Fruit", "read": false, "htmlTree": tree,
    }));
    let old = s.create("Email", &data, "t").unwrap();
    let new = s.create("Email", &data, "t").unwrap();
    // As a build from before whole fields wrote it: a container for every node.
    let doc = s.loro(&old.id).unwrap();
    let map = loro_json::data(&doc);
    map.delete("htmlTree").unwrap();
    loro_json::merge(&map, &obj(json!({"htmlTree": tree})), &[], &[]).unwrap();
    doc.commit();
    s.connection()
        .execute(
            "UPDATE doc_state SET snapshot = ?2 WHERE doc = (SELECT doc FROM documents WHERE id = ?1)",
            rusqlite::params![old.id, doc.export(ExportMode::Snapshot).unwrap()],
        )
        .unwrap();
    let nested = |s: &Store, id: &str| {
        matches!(loro_json::data(&s.loro(id).unwrap()).get("htmlTree"), Some(ValueOrContainer::Container(_)))
    };
    assert!(nested(&s, &old.id) && !nested(&s, &new.id));

    let before = state_bytes(&s, &old.id);
    let t = s.trim(&Query::all("Email"), &[], 0, 100, "osctl").unwrap();
    assert_eq!((t.looked_at, t.trimmed), (2, 2));
    assert!(t.bytes_after < t.bytes_before, "{t:?}");
    let after = state_bytes(&s, &old.id);
    assert!(after * 2 < before, "{after} bytes of state, from {before}");
    let made_whole = state_bytes(&s, &new.id);
    assert!(after < made_whole * 2, "{after} bytes, and {made_whole} for one written whole (from {before})");
    assert!(!nested(&s, &old.id));
    for id in [&old.id, &new.id] {
        assert_eq!(s.get(id).unwrap().data, data, "the same document");
        assert_eq!(loro_json::read(&s.loro(id).unwrap()), data);
    }
    // Still an email like any other: it updates, and the update undoes.
    s.update(&old.id, &obj(json!({"read": true})), "t").unwrap();
    s.undo(s.newest_change_set().unwrap(), "t").unwrap();
    assert_eq!(s.get(&old.id).unwrap().data, data);

    let again = s.trim(&Query::all("Email"), &[], 0, 100, "osctl").unwrap();
    assert_eq!(again.trimmed, 1, "only the one edited since");
    assert_eq!(s.trim(&Query::all("Email"), &[], 0, 100, "osctl").unwrap().trimmed, 0);
}

#[test]
fn trimming_goes_through_matching_documents_a_batch_at_a_time() {
    let mut s = Store::open_in_memory().unwrap();
    let mut made = Vec::new();
    for i in 0..7 {
        made.push(s.create("Mail", &mail_data(i), "maild").unwrap().id);
    }
    let note = s.create("Note", &obj(json!({"html": "keep"})), "t").unwrap();
    let gone = s.create("Mail", &mail_data(9), "maild").unwrap();
    s.delete(&gone.id, "t").unwrap();

    let old = Query { filter: obj(json!({"n": {"$lt": 4}})), ..Query::all("Mail") };
    let (mut after, mut trimmed, mut calls) = (0, 0, 0);
    loop {
        let t = s.trim(&old, &["html".into()], after, 3, "osctl").unwrap();
        trimmed += t.trimmed;
        calls += 1;
        match t.next {
            Some(n) => after = n,
            None => break,
        }
    }
    assert_eq!((trimmed, calls), (4, 3));
    for (i, id) in made.iter().enumerate() {
        assert_eq!(s.get(id).unwrap().data.contains_key("html"), i >= 4, "mail {i}");
    }
    assert_eq!(s.get(&note.id).unwrap().data["html"], "keep", "other types are left alone");
    assert!(loro_json::read(&s.loro(&gone.id).unwrap()).contains_key("html"), "deleted ones too");

    // Trimmed already, they're left as they are; without `unset`, the rest
    // just lose their history.
    let t = s.trim(&old, &["html".into()], 0, 100, "osctl").unwrap();
    assert_eq!((t.looked_at, t.trimmed), (7, 0));
    let t = s.trim(&Query::all("Mail"), &[], 0, 100, "osctl").unwrap();
    assert_eq!(t.trimmed, 3);
    assert!(s.get(&made[6]).unwrap().data.contains_key("html"));
    assert_eq!(s.history(&made[6]).unwrap().len(), 1);

    assert!(matches!(s.trim(&Query::all("Mail"), &["$id".into()], 0, 10, "t"), Err(Error::Invalid(_))));
    assert!(matches!(s.trim(&Query::all("not a type"), &[], 0, 10, "t"), Err(Error::Invalid(_))));
}

#[test]
fn vacuuming_shrinks_the_file_and_the_store_goes_on() {
    let dir = std::env::temp_dir().join(format!("db-vacuum-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut s = Store::open(&path).unwrap();
    let ids: Vec<String> = (0..60).map(|i| s.create("Mail", &mail_data(i), "maild").unwrap().id).collect();
    s.trim(&Query::all("Mail"), &["html".into()], 0, 100, "osctl").unwrap();
    s.connection().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let full = s.file_bytes().unwrap();
    let expected = s.vacuumed_bytes().unwrap();
    assert!(expected * 3 < full, "{expected} of {full}");

    // Not while another connection has the file open; nothing changes.
    let other = rusqlite::Connection::open(&path).unwrap();
    other.query_row("SELECT count(*) FROM documents", [], |r| r.get::<_, i64>(0)).unwrap();
    s.create("Mail", &obj(json!({"n": 100})), "maild").unwrap();
    assert!(matches!(s.vacuum(), Err(Error::Invalid(_))));
    assert_eq!(s.query(&Query::all("Mail")).unwrap().len(), 61);
    drop(other);

    let v = s.vacuum().unwrap();
    assert!(v.bytes_after * 3 < v.bytes_before, "{v:?}");
    assert!(v.bytes_after <= expected + 64 * 1024, "{v:?} against {expected}");
    assert!(!dir.join("test.db.vacuum.tmp").exists());
    let mode: String = s.connection().pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal");
    // The store goes on: reads, writes and undo, and so does the file reopened.
    assert_eq!(s.get(&ids[3]).unwrap().data["n"], 3);
    let set = s.delete(&ids[3], "t").unwrap();
    s.undo(set, "t").unwrap();
    s.update(&ids[4], &obj(json!({"read": true})), "maild").unwrap();
    // The 60 trimmed mails have text; the one added later has none.
    assert_eq!(s.search("textword", None, 100, &[]).unwrap().len(), 60);
    drop(s);
    let s = Store::open(&path).unwrap();
    assert_eq!(s.get(&ids[4]).unwrap().data["read"], true);
    assert_eq!(s.query(&Query::all("Mail")).unwrap().len(), 61);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(matches!(Store::open_in_memory().unwrap().vacuum(), Err(Error::Invalid(_))));
}

/// Deleting a change set (history compaction drops those with no versions left)
/// checks what still refers to it through indexes, not by reading every row of
/// `changes` and `change_sets`. Without them, the Pi's compaction after trimming
/// 18,000 emails took 9 minutes, time growing with the square of the count.
#[test]
fn chat_is_never_synced() {
    let mut s = Store::open_in_memory().unwrap();
    s.set_sync_types(&["Note"]).unwrap();
    for t in protocol::chat::TYPES {
        assert!(schemas::get(t).is_some(), "{t} is a type");
        assert!(matches!(s.set_sync_types(&["Note", t]), Err(Error::Invalid(_))), "{t}");
    }
    assert_eq!(s.sync_types().unwrap(), ["Note"]);
}

#[test]
fn deleting_a_change_set_looks_up_what_refers_to_it_by_index() {
    let s = Store::open_in_memory().unwrap();
    let conn = s.connection();
    let root = |name: &str| -> i64 {
        conn.query_row("SELECT rootpage FROM sqlite_master WHERE name = ?1", [name], |r| r.get(0)).unwrap()
    };
    // The tables and indexes the delete's program opens to read, by root page.
    let mut stmt = conn.prepare("EXPLAIN DELETE FROM change_sets WHERE id = ?1").unwrap();
    let opened: Vec<i64> = stmt
        .query_map([1], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(3)?)))
        .unwrap()
        .filter_map(|r| r.ok().filter(|(op, _)| op == "OpenRead").map(|(_, page)| page))
        .collect();
    for index in ["changes_set", "change_sets_undoes", "doc_versions_set"] {
        assert!(opened.contains(&root(index)), "{index} isn't used: {opened:?}");
    }
    assert!(!opened.contains(&root("changes")), "it reads all of changes: {opened:?}");
}

// --- Sync (see `sync`) -------------------------------------------------------------

fn synced_store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.set_sync_types(&["Todo", "Project"]).unwrap();
    s
}

/// Hand everything each side has to the other, as through the sync server,
/// until neither has anything left to send.
fn exchange(a: &mut Store, b: &mut Store) {
    for _ in 0..10 {
        let (from_a, from_b) = (a.sync_outgoing(1000).unwrap(), b.sync_outgoing(1000).unwrap());
        if from_a.records.is_empty() && from_b.records.is_empty() {
            return;
        }
        for r in &from_a.records {
            b.sync_import(r, "sync:a").unwrap();
        }
        a.sync_sent(&from_a).unwrap();
        for r in &from_b.records {
            a.sync_import(r, "sync:b").unwrap();
        }
        b.sync_sent(&from_b).unwrap();
    }
    panic!("sync never settled");
}

/// Every synced document either side knows, live (its data) or not (None).
fn synced_state(stores: [&Store; 2], ids: &[String]) -> [Vec<Option<Map<String, Value>>>; 2] {
    stores.map(|s| ids.iter().map(|id| s.get(id).ok().map(|d| d.data)).collect())
}

#[test]
fn sync_carries_documents_and_merges_edits_made_apart() {
    let (mut a, mut b) = (synced_store(), synced_store());
    let todo = a.create("Todo", &obj(json!({"title": "Buy milk", "start": "inbox"})), "test").unwrap();
    exchange(&mut a, &mut b);
    let there = b.get(&todo.id).unwrap();
    assert_eq!(there.data, todo.data);
    assert_eq!(there.created, todo.created);
    // What B imported is A's already: neither has anything to send.
    assert!(a.sync_outgoing(10).unwrap().records.is_empty());
    assert!(b.sync_outgoing(10).unwrap().records.is_empty());

    // Apart: different fields both stay; text keeps what both typed.
    a.update(&todo.id, &obj(json!({"title": "Buy oat milk", "when": "2026-12-11"})), "test").unwrap();
    b.update(&todo.id, &obj(json!({"title": "Buy soy milk", "notes": "the big one"})), "test").unwrap();
    exchange(&mut a, &mut b);
    let (x, y) = (a.get(&todo.id).unwrap().data, b.get(&todo.id).unwrap().data);
    assert_eq!(x, y);
    assert_eq!(x["when"], "2026-12-11");
    assert_eq!(x["notes"], "the big one");
    // Both devices' words, in either order.
    assert!(x["title"] == "Buy oat soy milk" || x["title"] == "Buy soy oat milk", "{x:?}");
    // An import is a change set from the other device, in history.
    assert!(b.history(&todo.id).unwrap().iter().any(|v| v.origin == "sync:a"));
}

#[test]
fn sync_merges_tags_added_and_removed_apart() {
    let (mut a, mut b) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
    // One made before its type synced, and one after.
    let note = || obj(json!({"title": "Trip", "body": "", "tags": ["home", "travel"]}));
    let old = a.create("TextDocument", &note(), "test").unwrap().id;
    for s in [&mut a, &mut b] {
        s.set_sync_types(&["TextDocument"]).unwrap();
    }
    let new = a.create("TextDocument", &note(), "test").unwrap().id;
    exchange(&mut a, &mut b);
    let sorted = |s: &Store, id: &str| {
        let mut tags: Vec<String> = serde_json::from_value(s.get(id).unwrap().data["tags"].clone()).unwrap();
        tags.sort();
        tags
    };
    for id in [&old, &new] {
        a.update(id, &obj(json!({"tags": ["home", "travel", "lisbon"]})), "test").unwrap();
        b.update(id, &obj(json!({"tags": ["draft", "travel"]})), "test").unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(a.get(id).unwrap().data, b.get(id).unwrap().data);
        assert_eq!(sorted(&a, id), ["draft", "lisbon", "travel"]);

        // Both add one tag: it's there twice, for whoever shows it to show once.
        a.update(id, &obj(json!({"tags": ["same"]})), "test").unwrap();
        exchange(&mut a, &mut b);
        for s in [&mut a, &mut b] {
            s.update(id, &obj(json!({"tags": ["same", "both"]})), "test").unwrap();
        }
        exchange(&mut a, &mut b);
        assert_eq!(a.get(id).unwrap().data, b.get(id).unwrap().data);
        assert_eq!(sorted(&b, id), ["both", "both", "same"]);

        // Undoing an edit here leaves the other device's.
        a.update(id, &obj(json!({"tags": ["same"]})), "test").unwrap();
        a.update(id, &obj(json!({"tags": ["same", "mine"]})), "test").unwrap();
        let mine = a.history(id).unwrap().last().unwrap().change_set;
        exchange(&mut a, &mut b);
        b.update(id, &obj(json!({"tags": ["theirs", "same", "mine"]})), "test").unwrap();
        exchange(&mut a, &mut b);
        a.undo(mine, "test").unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(sorted(&b, id), ["same", "theirs"]);
    }
}

#[test]
fn sync_keeps_when_documents_were_changed() {
    let (mut a, mut b) = (synced_store(), synced_store());
    let title = |t: &str| obj(json!({"title": t}));
    let ids: Vec<String> =
        ["one", "two", "three"].map(|t| a.create("Todo", &title(t), "test").unwrap().id).into();
    let date = |s: &Store, id: &str, at: i64| {
        s.conn.execute("UPDATE documents SET updated = ?2 WHERE id = ?1", params![id, at]).unwrap();
    };
    for (id, at) in ids.iter().zip([3000, 1000, 2000]) {
        date(&a, id, at);
    }
    let updated = |s: &Store, id: &str| s.get(id).unwrap().updated;
    exchange(&mut a, &mut b);
    for id in &ids {
        assert_eq!(updated(&b, id), updated(&a, id));
    }

    // Edited apart: both end at the later edit's time, or just past their own.
    a.update(&ids[0], &title("earlier"), "test").unwrap();
    b.update(&ids[0], &obj(json!({"notes": "later"})), "test").unwrap();
    date(&a, &ids[0], 5000);
    date(&b, &ids[0], 6000);
    exchange(&mut a, &mut b);
    assert_eq!((updated(&a, &ids[0]), updated(&b, &ids[0])), (6000, 6001));

    // A clock that's ahead, and a device that doesn't say.
    let before = now_ms();
    a.update(&ids[1], &title("tomorrow"), "test").unwrap();
    a.update(&ids[2], &title("unsaid"), "test").unwrap();
    date(&a, &ids[1], before + 86_400_000);
    let mut out = a.sync_outgoing(10).unwrap();
    out.records.iter_mut().filter(|r| r.id == ids[2]).for_each(|r| r.updated = None);
    for r in &out.records {
        assert!(b.sync_import(r, "sync:a").unwrap());
        assert!((before..=now_ms()).contains(&updated(&b, &r.id)));
    }
}

#[test]
fn sync_keeps_unsynced_types_on_the_device() {
    let (mut a, mut b) = (synced_store(), synced_store());
    a.create("Diary", &obj(json!({"text": "hi"})), "test").unwrap();
    assert!(a.sync_outgoing(10).unwrap().records.is_empty());

    let note = a.create("Note", &obj(json!({"t": 1})), "test").unwrap();
    a.set_sync_types(&["Todo", "Note"]).unwrap();
    let out = a.sync_outgoing(10).unwrap();
    assert_eq!(out.records.len(), 1);
    // B doesn't sync notes, so it won't take one.
    assert!(matches!(b.sync_import(&out.records[0], "sync:a"), Err(Error::Invalid(_))));
    b.set_sync_types(&["Note"]).unwrap();
    assert!(b.sync_import(&out.records[0], "sync:a").unwrap());
    assert_eq!(b.get(&note.id).unwrap().data, note.data);
    // The same record again changes nothing.
    assert!(!b.sync_import(&out.records[0], "sync:a").unwrap());
}

#[test]
fn sync_carries_deletes_and_their_undo() {
    let (mut a, mut b) = (synced_store(), synced_store());
    let todo = a.create("Todo", &obj(json!({"title": "Call Bob"})), "test").unwrap();
    exchange(&mut a, &mut b);

    // Deleted on A while B edits it: deleted on both, the edit in its history.
    let deleted = a.delete(&todo.id, "test").unwrap();
    b.update(&todo.id, &obj(json!({"notes": "after lunch"})), "test").unwrap();
    exchange(&mut a, &mut b);
    assert!(matches!(a.get(&todo.id), Err(Error::NotFound(_))));
    assert!(matches!(b.get(&todo.id), Err(Error::NotFound(_))));
    assert!(b.query(&Query::all("Todo")).unwrap().is_empty());

    // Undoing the delete on A brings it back on B, with B's edit.
    a.undo(deleted, "test").unwrap();
    exchange(&mut a, &mut b);
    let back = b.get(&todo.id).unwrap().data;
    assert_eq!(back, obj(json!({"title": "Call Bob", "notes": "after lunch"})));
    assert_eq!(a.get(&todo.id).unwrap().data, back);
}

/// Turning a type on while a round is sending still sends the documents it already has.
#[test]
fn a_type_turned_on_during_a_round_goes_out_from_the_start() {
    let mut a = Store::open_in_memory().unwrap();
    a.set_sync_types(&["Todo"]).unwrap();
    a.create("Project", &obj(json!({"title": "Garden"})), "test").unwrap();
    a.create("Todo", &obj(json!({"title": "milk"})), "test").unwrap();
    let round = a.sync_outgoing(10).unwrap();
    assert_eq!(round.records.len(), 1);
    // Settings adds projects while the round's records are on their way.
    a.set_sync_types(&["Project", "Todo"]).unwrap();
    a.sync_sent(&round).unwrap();
    let types: Vec<String> = a.sync_outgoing(10).unwrap().records.into_iter().map(|r| r.doc_type).collect();
    assert_eq!(types, ["Project"], "the project goes, and the to-do doesn't go twice");
}

#[test]
fn sync_skips_documents_deleted_before_their_type_synced() {
    let mut a = Store::open_in_memory().unwrap();
    let gone = a.create("Todo", &obj(json!({"title": "old"})), "test").unwrap();
    a.delete(&gone.id, "test").unwrap();
    let kept = a.create("Todo", &obj(json!({"title": "new"})), "test").unwrap();
    a.set_sync_types(&["Todo"]).unwrap();
    let out = a.sync_outgoing(10).unwrap();
    assert_eq!(out.records.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![kept.id]);
}

#[test]
fn sync_outgoing_resumes_where_it_was_told_it_got_to() {
    let mut a = synced_store();
    let ids: Vec<String> =
        (0..5).map(|i| a.create("Todo", &obj(json!({"n": i})), "test").unwrap().id).collect();
    let first = a.sync_outgoing(2).unwrap();
    assert_eq!(first.records.len(), 2);
    // Not marked sent: asked again, the same.
    assert_eq!(a.sync_outgoing(2).unwrap().records, first.records);
    a.sync_sent(&first).unwrap();
    let rest = a.sync_outgoing(10).unwrap();
    assert_eq!(rest.records.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), ids[2..].to_vec());
}

/// Two devices make random creates, edits and deletes, syncing now and then:
/// once both have sent everything, they hold the same documents.
/// `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn sync_random_edits_on_two_devices_converge() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let (mut a, mut b) = (synced_store(), synced_store());
        let mut ids: Vec<String> = Vec::new();
        for step in 0..120 {
            let s = if rng.below(2) == 0 { &mut a } else { &mut b };
            let live: Vec<String> = ids.iter().filter(|id| s.get(id).is_ok()).cloned().collect();
            match rng.below(10) {
                0..=2 => ids.push(s.create("Todo", &random_doc(&mut rng), "test").unwrap().id),
                3..=7 if !live.is_empty() => {
                    let id = rng.pick(&live);
                    s.update(&id, &random_doc(&mut rng), "test").unwrap();
                }
                8 if !live.is_empty() => {
                    let id = rng.pick(&live);
                    s.delete(&id, "test").unwrap();
                }
                _ => {}
            }
            if step % 17 == 16 {
                exchange(&mut a, &mut b);
            }
        }
        exchange(&mut a, &mut b);
        let [x, y] = synced_state([&a, &b], &ids);
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(x[i], y[i], "seed {seed}: document {id}");
        }
        assert_eq!(
            a.count(&Query::all("Todo")).unwrap(),
            b.count(&Query::all("Todo")).unwrap(),
            "seed {seed}"
        );
    }
}

/// Found by the random test: a document made with no fields has no Loro changes,
/// but other devices still need it.
#[test]
fn sync_carries_a_document_made_empty() {
    let (mut a, mut b) = (synced_store(), synced_store());
    let empty = a.create("Todo", &Map::new(), "test").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(b.get(&empty.id).unwrap().data, Map::new());
    assert!(a.sync_outgoing(10).unwrap().records.is_empty());
}

/// Two stores that sync notes, as two devices do.
fn note_stores() -> (Store, Store) {
    let (mut a, mut b) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
    a.set_sync_types(&["TextDocument"]).unwrap();
    b.set_sync_types(&["TextDocument"]).unwrap();
    (a, b)
}

fn body(s: &Store, id: &str) -> String {
    data(s, id)["body"].as_str().unwrap().to_owned()
}

#[test]
fn first_edits_made_apart_to_a_note_merge() {
    let (mut a, mut b) = note_stores();
    let note = a.create("TextDocument", &obj(json!({"title": "Trip", "body": "one\ntwo\n"})), "t").unwrap();
    exchange(&mut a, &mut b);
    // Neither has been spliced before: typed on one, replaced whole on the other.
    a.splice(&note.id, "body", 0, 0, "zero\n", "t").unwrap();
    b.update(&note.id, &obj(json!({"body": "one\ntwo\nthree\n", "title": "Trips"})), "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(body(&a, &note.id), "zero\none\ntwo\nthree\n");
    assert_eq!(data(&a, &note.id), data(&b, &note.id));
    assert_eq!(data(&a, &note.id)["title"], "Trips");
    assert!(a.verify(&note.id).unwrap() && b.verify(&note.id).unwrap());
}

#[test]
fn a_note_field_first_written_on_two_devices_keeps_both() {
    let (mut a, mut b) = note_stores();
    let note = a.create("TextDocument", &Map::new(), "t").unwrap();
    exchange(&mut a, &mut b);
    a.splice(&note.id, "body", 0, 0, "from a.", "t").unwrap();
    b.update(&note.id, &obj(json!({"body": "from b."})), "t").unwrap();
    exchange(&mut a, &mut b);
    let both = body(&a, &note.id);
    assert_eq!(both, body(&b, &note.id));
    assert!(both.contains("from a.") && both.contains("from b."), "{both}");
    // Removed and written again: only what's new.
    a.update(&note.id, &obj(json!({"body": null})), "t").unwrap();
    a.splice(&note.id, "body", 0, 0, "again", "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!((body(&a, &note.id), body(&b, &note.id)), ("again".into(), "again".into()));
}

/// A document from before its fields were text: plain strings in Loro.
fn plain(s: &mut Store, doc_type: &str, data: Value) -> String {
    let id = s.create(doc_type, &Map::new(), "t").unwrap().id;
    let row: i64 = s.conn.query_row("SELECT doc FROM documents WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
    let doc = LoroDoc::new();
    doc.set_peer_id(s.peer).unwrap();
    loro_json::create(&doc, &obj(data.clone()), &[], &[]).unwrap();
    doc.commit();
    let tx = s.conn.transaction().unwrap();
    tx.execute(
        "UPDATE doc_state SET snapshot = ?2 WHERE doc = ?1",
        params![row, doc.export(ExportMode::Snapshot).unwrap()],
    )
    .unwrap();
    tx.execute(
        "UPDATE doc_versions SET after = ?2 WHERE doc = ?1",
        params![row, doc.oplog_frontiers().encode()],
    )
    .unwrap();
    write_views(&tx, row, doc_type, &data, true).unwrap();
    tx.execute("UPDATE documents SET updated = 5 WHERE doc = ?1", [row]).unwrap();
    tx.commit().unwrap();
    id
}

/// Two stores with the same to-do, whose fields are plain strings on both.
fn plain_todo(data: Value) -> (Store, Store, String) {
    let (mut a, mut b) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
    a.set_sync_types(&["Todo"]).unwrap();
    b.set_sync_types(&["Todo"]).unwrap();
    let id = plain(&mut a, "Todo", data);
    exchange(&mut a, &mut b);
    (a, b, id)
}

fn notes(s: &Store, id: &str) -> String {
    data(s, id)["notes"].as_str().unwrap().to_owned()
}

#[test]
fn first_edits_made_apart_to_a_synced_todo_merge() {
    let (mut a, mut b, id) = plain_todo(json!({"title": "Shop", "notes": "milk\neggs\n"}));
    a.splice(&id, "notes", 0, 0, "oats\n", "t").unwrap();
    b.update(&id, &obj(json!({"notes": "milk\neggs\nbread\n", "title": "Shopping"})), "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(notes(&a, &id), "oats\nmilk\neggs\nbread\n");
    assert_eq!(data(&a, &id), data(&b, &id));
    assert_eq!(data(&a, &id)["title"], "Shopping");
    // And again, now that it's text on both.
    a.update(&id, &obj(json!({"notes": "oats\nmilk\nbread\n"})), "t").unwrap();
    b.splice(&id, "notes", 5, 0, "tea\n", "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!((notes(&a, &id), notes(&b, &id)), ("oats\ntea\nmilk\nbread\n".into(), notes(&a, &id)));
    assert!(a.verify(&id).unwrap() && b.verify(&id).unwrap());
}

#[test]
fn a_synced_todo_edited_the_same_way_apart_repeats_nothing_it_had() {
    let (mut a, mut b, id) = plain_todo(json!({"notes": "milk"}));
    a.update(&id, &obj(json!({"notes": ""})), "t").unwrap();
    b.update(&id, &obj(json!({"notes": ""})), "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!((notes(&a, &id), notes(&b, &id)), (String::new(), String::new()));
    // A field that was empty.
    let (mut a, mut b, id) = plain_todo(json!({"notes": ""}));
    a.splice(&id, "notes", 0, 0, "tea ", "t").unwrap();
    b.splice(&id, "notes", 0, 0, "oats ", "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(notes(&a, &id), notes(&b, &id));
    assert!(["tea oats ", "oats tea "].contains(&notes(&a, &id).as_str()));
}

#[test]
fn undoing_a_todos_first_text_edit_leaves_later_ones() {
    let (mut a, mut b, id) = plain_todo(json!({"notes": "milk"}));
    a.update(&id, &obj(json!({"notes": "milk, eggs"})), "t").unwrap();
    let first = a.history(&id).unwrap().last().unwrap().change_set;
    exchange(&mut a, &mut b);
    b.splice(&id, "notes", 0, 0, "oat ", "t").unwrap();
    exchange(&mut a, &mut b);
    a.undo(first, "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!((notes(&a, &id), notes(&b, &id)), ("oat milk".into(), "oat milk".into()));
    // An update that changes nothing still writes nothing.
    let (mut a, _, id) = plain_todo(json!({"notes": "milk"}));
    a.update(&id, &obj(json!({"notes": "milk"})), "t").unwrap();
    assert!(a.sync_outgoing(10).unwrap().records.is_empty());
}

#[test]
fn a_type_that_syncs_isnt_trimmed() {
    let (mut a, _, id) = plain_todo(json!({"notes": "milk"}));
    assert!(matches!(a.trim(&Query::all("Todo"), &[], 0, 100, "t"), Err(Error::Invalid(_))));
    assert_eq!(notes(&a, &id), "milk");
    a.set_sync_types(&[]).unwrap();
    assert_eq!(a.trim(&Query::all("Todo"), &[], 0, 100, "t").unwrap().trimmed, 1);
}

#[test]
fn a_todo_trimmed_while_its_fields_were_plain_can_still_be_edited() {
    let mut s = Store::open_in_memory().unwrap();
    let id = plain(&mut s, "Todo", json!({"notes": "milk"}));
    let row: i64 = s.conn.query_row("SELECT doc FROM documents WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
    let doc = load(&s.conn, row, s.peer).unwrap();
    let trimmed = doc.export(ExportMode::shallow_snapshot(&doc.oplog_frontiers())).unwrap();
    s.conn.execute("UPDATE doc_state SET snapshot = ?2 WHERE doc = ?1", params![row, trimmed]).unwrap();
    s.splice(&id, "notes", 4, 0, ", eggs", "t").unwrap();
    s.update(&id, &obj(json!({"notes": "oat milk, eggs"})), "t").unwrap();
    assert_eq!(notes(&s, &id), "oat milk, eggs");
    assert!(s.verify(&id).unwrap());
}

/// Devices with different versions of Moxon must turn a string into the same text.
#[test]
fn a_fields_first_text_never_changes() {
    let bytes = loro_json::first_text("notes", "milk 🥛").unwrap();
    let from_first_version = "6c6f726f000000000000000000000000948e849e00046e00070007011001ebad91f70da67595010100000000000501000001000b02040100000204010200041c056e6f746573046461746110f09fa49d3a24646174613e6e6f746573001101040303000202040003030b050303010600140608004c4d0102649d7b096d696c6b20f09fa59b";
    let old: Vec<u8> = (0..from_first_version.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&from_first_version[i..i + 2], 16).unwrap())
        .collect();
    let ops = |bytes: &[u8]| {
        let doc = LoroDoc::new();
        doc.import(bytes).unwrap();
        let all = doc.export_json_updates(&Default::default(), &doc.oplog_vv()).unwrap();
        format!("{:?} {:?}", all.peers, all.changes)
    };
    assert_eq!(ops(&old), ops(&bytes));
}

#[test]
fn texts_edited_apart_merge() {
    let merge = |base, mine, theirs| merge_texts(base, mine, theirs).unwrap();
    assert_eq!(merge("milk\n", "oats\nmilk\n", "milk\neggs\n"), "oats\nmilk\neggs\n");
    assert_eq!(merge("milk eggs", "milk", "milk eggs tea"), "milk tea");
    assert_eq!(merge("", "a", ""), "a");
    assert_eq!(merge("héllo 🙂", "héllo 🙂!", "oh héllo 🙂"), "oh héllo 🙂!");
}

#[test]
fn notes_from_before_they_synced_become_text_and_merge() {
    let mut a = Store::open_in_memory().unwrap();
    let id = plain(&mut a, "TextDocument", json!({"body": "middle"}));
    a.set_sync_types(&["TextDocument"]).unwrap();
    assert_eq!((body(&a, &id), a.get(&id).unwrap().updated), ("middle".into(), 5), "it isn't an edit");
    assert!(a.verify(&id).unwrap());
    let mut b = Store::open_in_memory().unwrap();
    b.set_sync_types(&["TextDocument"]).unwrap();
    exchange(&mut a, &mut b);
    a.splice(&id, "body", 0, 0, "start ", "t").unwrap();
    b.splice(&id, "body", 6, 0, " end", "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!((body(&a, &id), body(&b, &id)), ("start middle end".into(), "start middle end".into()));
}

#[test]
fn replacing_a_whole_text_changes_only_what_differs() {
    let mut s = Store::open_in_memory().unwrap();
    let note = s.create("TextDocument", &obj(json!({"body": "héllo wörld"})), "t").unwrap();
    let set = s
        .update(&note.id, &obj(json!({"body": "héllo there wörld"})), "t")
        .map(|_| ())
        .and_then(|()| Ok(s.history(&note.id)?.last().unwrap().change_set));
    s.splice(&note.id, "body", 0, 0, "> ", "t").unwrap();
    // Undoing the replacement leaves the later edit.
    s.undo(set.unwrap(), "t").unwrap();
    assert_eq!(body(&s, &note.id), "> héllo wörld");
    // Two long texts with nothing in common still end up right.
    let (x, y): (String, String) = (
        (0..20_000).map(|i| format!("{i} ")).collect(),
        (0..20_000).rev().map(|i| format!("{i},")).collect(),
    );
    s.update(&note.id, &obj(json!({"body": x})), "t").unwrap();
    s.update(&note.id, &obj(json!({"body": y})), "t").unwrap();
    assert_eq!(body(&s, &note.id), y);
    assert!(s.verify(&note.id).unwrap());
}

#[test]
fn a_note_with_a_picture_syncs_before_the_picture_does() {
    let (mut a, mut b) = note_stores();
    let hash = sha256::hex(b"a picture");
    a.add_blob(&hash, 9).unwrap();
    let look = format!("look ![a picture](blob:{hash})");
    let note = a.create("TextDocument", &obj(json!({ "body": look })), "t").unwrap();
    assert_eq!(note.data["images"], json!([{ "$blob": hash }]));
    exchange(&mut a, &mut b);
    assert_eq!(data(&b, &note.id), data(&a, &note.id));
    // It can be edited, deleted and brought back there without the picture.
    b.splice(&note.id, "body", 4, 0, "!", "t").unwrap();
    let gone = b.delete(&note.id, "t").unwrap();
    b.undo(gone, "t").unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(body(&a, &note.id), look.replace("look", "look!"));
    // A blob nobody has mentioned is still refused.
    let other = json!({"images": [{"$blob": sha256::hex(b"another")}]});
    assert!(matches!(b.update(&note.id, &obj(other), "t"), Err(Error::Invalid(_))));
    // Once it's here it's kept for the note.
    assert!(b.blob_docs(&hash).unwrap().is_empty());
    assert_eq!(b.add_blob(&hash, 9).unwrap().refs, 1);
    assert_eq!(b.blob_docs(&hash).unwrap(), std::slice::from_ref(&note.id));
    b.splice(&note.id, "body", 5, 0, "!", "t").unwrap();
    assert_eq!(b.blob_docs(&hash).unwrap(), [note.id]);
}

/// Text typed on two devices, syncing now and then: both end with the same notes,
/// and every word typed is in them (nothing is ever deleted here).
/// `DB_FUZZ_SEEDS=n` runs more.
#[test]
fn typing_on_two_devices_loses_no_words() {
    let seeds: u64 = std::env::var("DB_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        // Half of them start as plain strings that both devices have.
        let ((mut a, mut b), start) = (note_stores(), if seed % 2 == 0 { "" } else { "first words " });
        let id = plain(&mut a, "TextDocument", json!({"body": start}));
        exchange(&mut a, &mut b);
        for step in 0..60 {
            let s = if rng.below(2) == 0 { &mut a } else { &mut b };
            let now = data(s, &id).get("body").and_then(Value::as_str).unwrap_or("").to_owned();
            // Between words, so none is typed into.
            let gaps: Vec<usize> = std::iter::once(0)
                .chain(now.chars().enumerate().filter(|(_, c)| *c == ' ').map(|(i, _)| i + 1))
                .collect();
            let at = gaps[rng.below(gaps.len() as u64) as usize];
            let word = format!("w{step}é ");
            if rng.below(3) == 0 {
                let whole: String =
                    now.chars().take(at).chain(word.chars()).chain(now.chars().skip(at)).collect();
                s.update(&id, &obj(json!({"body": whole})), "t").unwrap();
            } else {
                s.splice(&id, "body", at, 0, &word, "t").unwrap();
            }
            if rng.below(8) == 0 {
                exchange(&mut a, &mut b);
            }
        }
        exchange(&mut a, &mut b);
        let text = body(&a, &id);
        assert_eq!(text, body(&b, &id), "seed {seed}");
        for step in 0..60 {
            assert!(text.contains(&format!("w{step}é ")), "seed {seed}: w{step} is gone from {text:?}");
        }
    }
}

// ---- find: type-ahead search ----

fn find(s: &Store, text: &str) -> Vec<(String, protocol::db::Matched)> {
    let p = protocol::db::FindParams { text: text.into(), ..Default::default() };
    s.find(&p).unwrap().into_iter().map(|h| (h.title.unwrap_or_default(), h.matched)).collect()
}

#[test]
fn find_matches_prefixes_and_puts_titles_first() {
    use protocol::db::Matched::{Body, Title};
    let mut s = Store::open_in_memory().unwrap();
    s.create("Mail", &obj(json!({"subject": "Lunch", "text": "then dinner with Jo"})), "t").unwrap();
    s.create("Person", &obj(json!({"name": "Jo Dinsmore"})), "t").unwrap();
    s.create("Plan", &obj(json!({"title": "Dinner with Sam", "notes": "bring wine"})), "t").unwrap();
    // A two-letter prefix looks only at titles.
    assert_eq!(find(&s, "di"), [("Dinner with Sam".to_owned(), Title), ("Jo Dinsmore".to_owned(), Title)]);
    // Three letters look in bodies too, after the titles, without repeats.
    let hits = find(&s, "din");
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[2], ("Lunch".into(), Body));
    assert!(hits[..2].iter().all(|(_, m)| *m == Title));
    // The last word is a prefix unless the text ends in a space.
    assert_eq!(find(&s, "dinner wi"), [("Dinner with Sam".to_owned(), Title)]);
    assert_eq!(find(&s, "dinner wit").len(), 2);
    assert_eq!(find(&s, "dinner wi "), []);
    assert_eq!(find(&s, "wine"), [("Dinner with Sam".into(), Body)]);
    for syntax in ["\"", "AND", "x*", "subject:x", "(", "NEAR(a b)", "   ", "*"] {
        let p = protocol::db::FindParams { text: syntax.into(), ..Default::default() };
        assert!(s.find(&p).is_ok(), "{syntax}");
    }
}

#[test]
fn find_returns_small_hits_with_snippets_and_asked_for_fields() {
    let mut s = Store::open_in_memory().unwrap();
    let long = format!(
        "{}Shall we meet for dinner on Friday? {}",
        "Hello there. ".repeat(20),
        "More words. ".repeat(30)
    );
    let e = s
        .create(
            "Mail",
            &obj(json!({"subject": "Plans", "text": long, "html": "<p>dinner</p>", "from": {"name": "Sam"}})),
            "t",
        )
        .unwrap();
    s.create("Note", &obj(json!({"title": "Dinner ideas"})), "t").unwrap();
    let p = protocol::db::FindParams {
        text: "dinner".into(),
        types: vec!["Mail".into()],
        fields: vec!["from".into(), "missing".into()],
        ..Default::default()
    };
    let hits = s.find(&p).unwrap();
    assert_eq!(hits.len(), 1, "only Mail");
    let h = &hits[0];
    assert_eq!(
        (h.id.as_str(), h.doc_type.as_str(), h.title.as_deref()),
        (e.id.as_str(), "Mail", Some("Plans"))
    );
    let snippet = h.snippet.as_deref().unwrap();
    assert!(snippet.contains("meet for dinner on Friday"), "{snippet}");
    assert!(snippet.starts_with('…') && snippet.ends_with('…') && snippet.len() < 140, "{snippet}");
    assert_eq!(Value::Object(h.data.clone()), json!({"from": {"name": "Sam"}}));
    // A limit holds across titles and bodies.
    for i in 0..5 {
        s.create("Note", &obj(json!({"title": format!("dinner {i}"), "text": "dinner"})), "t").unwrap();
    }
    let p = protocol::db::FindParams { text: "dinner".into(), limit: Some(3), ..Default::default() };
    assert_eq!(s.find(&p).unwrap().len(), 3);
}

#[test]
fn find_leaves_out_archived_notes_unless_asked() {
    use protocol::db::Matched::{Body, Title};
    let mut s = Store::open_in_memory().unwrap();
    let put = |s: &mut Store, title: &str, body: &str| {
        s.create("TextDocument", &obj(json!({"title": title, "body": body})), "t").unwrap().id
    };
    let trip = put(&mut s, "Lisbon trip", "Tram 28");
    put(&mut s, "Lisbon food", "By tram");
    // Only a note can be archived: another type's field of the name means something else.
    s.create("Plan", &obj(json!({"title": "Lisbon plan", "archived": true})), "t").unwrap();
    assert_eq!(find(&s, "lisbon").len(), 3);
    s.update(&trip, &obj(json!({"archived": true})), "t").unwrap();
    assert_eq!(find(&s, "lisbon").len(), 2);
    assert_eq!(find(&s, "tram"), [("Lisbon food".to_owned(), Body)]);
    let all = protocol::db::FindParams { text: "lisbon trip".into(), archived: true, ..Default::default() };
    assert_eq!(s.find(&all).unwrap()[0].matched, Title);
    s.update(&trip, &obj(json!({"archived": null})), "t").unwrap();
    assert_eq!(find(&s, "tram").len(), 2);
}

#[test]
fn find_follows_updates_deletes_and_restores() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Person", &obj(json!({"name": "Dana"})), "t").unwrap();
    assert_eq!(find(&s, "da").len(), 1);
    s.update(&d.id, &obj(json!({"name": "Morgan"})), "t").unwrap();
    assert!(find(&s, "da").is_empty());
    assert_eq!(find(&s, "mo").len(), 1);
    let set = s.delete(&d.id, "t").unwrap();
    assert!(find(&s, "mo").is_empty());
    s.undo(set, "t").unwrap();
    assert_eq!(find(&s, "mo").len(), 1);
}

/// A version 9 database (before titles) migrates, and its documents' titles
/// are filled in after it opens.
#[test]
fn version_9_databases_get_titles() {
    let dir = TempDir::new("migrate-v9");
    let path = dir.0.join("v9.db");
    {
        let mut s = Store::open(&path).unwrap();
        s.create("Person", &obj(json!({"name": "Dana"})), "t").unwrap();
        s.create("Mail", &obj(json!({"title": {"odd": 1}, "subject": "Lunch \"today\"", "text": "x"})), "t")
            .unwrap();
        s.create("Note", &obj(json!({"text": "no title"})), "t").unwrap();
        s.connection()
            .execute_batch(
                "DROP TRIGGER email_rows_insert; DROP TRIGGER email_rows_update; DROP TRIGGER email_rows_delete; DROP TABLE email_rows; DROP TABLE titles; DELETE FROM meta WHERE key = 'titles_from'; PRAGMA user_version = 9;",
            )
            .unwrap();
    }
    let mut s = Store::open(&path).unwrap();
    // Found only once they're filled in, a batch at a time.
    assert!(s.titles_to_fill().unwrap());
    assert!(find(&s, "da").is_empty());
    let mut batches = 0;
    while s.fill_titles(1).unwrap() {
        batches += 1;
    }
    assert_eq!(batches, 3, "one document each, then one that finds no more");
    assert!(!s.titles_to_fill().unwrap());
    assert!(!s.fill_titles(1).unwrap(), "and done stays done");
    assert_eq!(find(&s, "da").len(), 1);
    assert_eq!(find(&s, "lun")[0].0, "Lunch \"today\"");
    let n: i64 = s.connection().query_row("SELECT count(*) FROM titles", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
}

#[test]
fn type_of_gives_a_live_documents_type_only() {
    let mut s = Store::open_in_memory().unwrap();
    let d = s.create("Person", &obj(json!({"name": "Dana"})), "t").unwrap();
    assert_eq!(s.type_of(&d.id).unwrap(), "Person");
    s.delete(&d.id, "t").unwrap();
    assert!(matches!(s.type_of(&d.id), Err(Error::NotFound(_))));
    assert!(matches!(s.type_of("nope"), Err(Error::NotFound(_))));
}

#[test]
fn sql_reads_the_views_and_nothing_else() {
    let mut s = Store::open_in_memory().unwrap();
    let audio = "a".repeat(64);
    s.add_blob(&audio, 3).unwrap();
    for (title, genre, year) in [
        ("So What", "Jazz", 1959),
        ("Take Five", "Jazz", 1959),
        ("Giant Steps", "Jazz", 1960),
        ("Help!", "Rock", 1965),
    ] {
        s.create("Track", &obj(json!({"title": title, "artist": "x", "genre": genre, "year": year, "duration": 201.6, "audio": {"$blob": audio}})), "test").unwrap();
    }
    s.create("Email", &obj(json!({"from": {"name": "Shop", "address": "s@shop.example"}, "subject": "Sale", "date": 0, "labels": ["INBOX", "CATEGORY_PROMOTIONS"], "read": false})), "test").unwrap();
    s.create("Email", &obj(json!({"from": {"address": "me@example.com"}, "subject": "Re: hi", "date": 0, "labels": ["SENT", "STARRED"]})), "test").unwrap();
    s.create("Email", &obj(json!({"from": {"address": "a@example.com"}, "subject": "Hi", "date": 0, "labels": ["INBOX"], "category": "personal"})), "test").unwrap();
    let all = ["emails", "contacts", "tracks"];

    let r = s
        .sql(
            "SELECT title, duration_seconds FROM tracks WHERE genre = 'jazz' AND year < 1960 ORDER BY title",
            &all,
            100,
        )
        .unwrap();
    assert_eq!(r.columns, ["title", "duration_seconds"]);
    assert_eq!(r.rows, [vec![json!("So What"), json!(202)], vec![json!("Take Five"), json!(202)]]);
    assert!(!r.truncated);

    let r = s
        .sql("SELECT subject, category, is_read, is_starred FROM emails ORDER BY subject", &all, 100)
        .unwrap();
    assert_eq!(
        r.rows,
        [
            vec![json!("Hi"), json!("personal"), json!(1), json!(0)],
            vec![json!("Re: hi"), json!("sent"), json!(1), json!(1)],
            vec![json!("Sale"), json!("promotions"), json!(0), json!(0)],
        ]
    );

    let id = s.sql("SELECT id FROM tracks WHERE title = 'Help!'", &all, 10).unwrap().rows[0][0].clone();
    assert_eq!(s.get(id.as_str().unwrap()).unwrap().data["title"], json!("Help!"), "ids are documents'");

    let r = s.sql("SELECT title FROM tracks", &all, 2).unwrap();
    assert_eq!(r.rows.len(), 2);
    assert!(r.truncated);

    // Only the views it's allowed, only reading, one statement.
    let refused =
        |s: &mut Store, sql: &str, allowed: &[&str]| s.sql(sql, allowed, 10).unwrap_err().to_string();
    assert!(refused(&mut s, "SELECT json FROM doc_json", &all).contains("no table doc_json"));
    assert!(refused(&mut s, "SELECT * FROM documents", &all).contains("no table documents"));
    assert!(refused(&mut s, "SELECT title FROM tracks", &["emails"]).contains("may not read tracks"));
    assert!(refused(&mut s, "DELETE FROM doc_json", &all).contains("only read"));
    assert!(refused(&mut s, "PRAGMA table_info(doc_json)", &all).contains("only read"));
    assert!(refused(&mut s, "SELECT 1; DELETE FROM doc_json", &all).contains("only read"));
    assert!(refused(&mut s, "SELECT 1; SELECT 2", &all).contains("one statement"));
    assert!(refused(&mut s, "ATTACH 'x.db' AS x", &all).contains("only read"));
    assert!(refused(&mut s, "SELECT * FROM pragma_table_info('doc_json')", &all).contains("no table"));
    assert!(
        refused(&mut s, "WITH x AS (SELECT json FROM doc_json) SELECT * FROM x", &all)
            .contains("no table doc_json")
    );
    let forever = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";
    let w = s.sql_within(forever, &all, 10, std::time::Duration::from_millis(50)).unwrap_err().to_string();
    assert!(w.contains("took longer"), "{w}");
    // Still fine afterwards: the hooks are gone.
    assert_eq!(s.query(&Query::all("Track")).unwrap().len(), 4);
}

/// A query can call a part of itself what a view is called, or count rows without
/// naming a column: neither gets it past the views.
#[test]
fn sql_cannot_pass_itself_off_as_a_view() {
    let mut s = Store::open_in_memory().unwrap();
    s.create("Diary", &obj(json!({"text": "secret"})), "test").unwrap();
    let mut run = |sql: &str| s.sql(sql, &["tracks"], 10).map(|r| r.rows).map_err(|e| e.to_string());
    for sql in [
        "WITH tracks AS (SELECT json FROM doc_json) SELECT * FROM tracks",
        "WITH Tracks AS (SELECT json FROM doc_json) SELECT * FROM tracks",
        "WITH tracks AS MATERIALIZED (SELECT json FROM doc_json) SELECT * FROM tracks",
        "WITH RECURSIVE tracks(j) AS (SELECT json FROM doc_json UNION SELECT j FROM tracks) SELECT * FROM tracks",
        "WITH tracks AS (SELECT subject FROM emails) SELECT * FROM tracks",
        "WITH tracks AS (SELECT name, sql FROM sqlite_master) SELECT * FROM tracks",
        "WITH tracks AS (SELECT name, sql FROM sqlite_temp_master) SELECT * FROM tracks",
        "SELECT * FROM (SELECT json FROM doc_json) AS tracks",
        "SELECT count(*) FROM doc_json",
        "SELECT count(*) FROM DOC_JSON",
        "SELECT count(*) FROM sqlite_temp_schema",
        "SELECT count(*) FROM pragma_table_list",
        "WITH x AS (SELECT count(*) FROM doc_json) SELECT * FROM x",
        "SELECT count(*) FROM emails",
        "EXPLAIN QUERY PLAN SELECT * FROM tracks",
    ] {
        let said = run(sql).expect_err(sql);
        assert!(!said.contains("secret") && !said.contains("tracks_"), "{sql}: {said}");
    }
    assert!(run("SELECT count(*) FROM emails").unwrap_err().contains("may not read emails"));
    // Names of its own are still fine, and so is counting what it may read.
    assert_eq!(run("WITH x AS (SELECT 1 AS n) SELECT n FROM x").unwrap(), [[json!(1)]]);
    assert_eq!(run("WITH x AS (SELECT 1 AS n) SELECT count(*) FROM x").unwrap(), [[json!(1)]]);
    assert_eq!(run("SELECT count(*) FROM Tracks").unwrap(), [[json!(0)]]);
}

#[test]
fn sql_has_a_view_of_each_kind_in_the_library() {
    let mut s = Store::open_in_memory().unwrap();
    let blob = "a".repeat(64);
    s.add_blob(&blob, 3).unwrap();
    let blob = json!({"$blob": blob});
    let mut add = |t: &str, v: Value| s.create(t, &obj(v), "test").unwrap().id;
    let photo = add(
        "Image",
        json!({"blob": blob, "type": "image/png", "caption": "The pier", "width": 40, "taken": 0, "location": {"lat": 1.5, "lon": -2}}),
    );
    add("Album", json!({"name": "Coast", "photos": [{"$link": photo}]}));
    add(
        "Document",
        json!({"blob": blob, "type": "application/pdf", "title": "Lease", "pages": 12, "tags": ["home", "2026"]}),
    );
    add("Video", json!({"video": blob, "type": "video/mp4", "title": "Waves", "duration": 61.4}));
    add("Playlist", json!({"name": "Empty", "tracks": []}));
    add("Todo", json!({"title": "Pack", "when": "2026-12-24"}));
    add("TextDocument", json!({"title": "Trip", "body": "Boots"}));
    let every: Vec<&str> = crate::sql::VIEWS.iter().map(|v| v.0).collect();
    let mut one = |sql: &str| s.sql(sql, &every, 10).unwrap().rows.remove(0);
    let found = one("SELECT id, width, latitude, longitude FROM photos WHERE caption = 'the pier'");
    assert_eq!(found, [json!(photo), json!(40), json!(1.5), json!(-2)]);
    assert_eq!(one("SELECT name, photo_count FROM albums"), [json!("Coast"), json!(1)]);
    assert_eq!(one("SELECT title, pages, tags FROM pdfs"), [json!("Lease"), json!(12), json!("home, 2026")]);
    assert_eq!(one("SELECT title, duration_seconds FROM videos"), [json!("Waves"), json!(61)]);
    assert_eq!(one("SELECT name, track_count FROM playlists"), [json!("Empty"), json!(0)]);
    assert_eq!(
        one("SELECT title, day, completed FROM todos"),
        [json!("Pack"), json!("2026-12-24"), json!(null)]
    );
    assert_eq!(one("SELECT title, body FROM notes"), [json!("Trip"), json!("Boots")]);
}

/// The `emails` view reads email_rows, which triggers keep in step with every
/// write, so a question over all mail reads a small indexed table, not each
/// email's JSON.
#[test]
fn email_rows_follow_every_change() {
    let mut s = Store::open_in_memory().unwrap();
    let all = ["emails"];
    let unread = |s: &mut Store| {
        s.sql("SELECT count(*) FROM emails WHERE is_read = 0", &all, 10).unwrap().rows[0][0].clone()
    };
    let a = s.create("Email", &obj(json!({"from": {"address": "a@x.example"}, "subject": "One", "date": 0, "labels": ["INBOX"], "read": false})), "t").unwrap();
    let b = s.create("Email", &obj(json!({"from": {"address": "b@x.example"}, "subject": "Two", "date": 0, "labels": ["INBOX"], "read": false})), "t").unwrap();
    s.create("Note", &obj(json!({"read": false})), "t").unwrap();
    assert_eq!(unread(&mut s), json!(2));
    s.update(&a.id, &obj(json!({"read": true})), "t").unwrap();
    assert_eq!(unread(&mut s), json!(1));
    let set = s.delete(&b.id, "t").unwrap();
    assert_eq!(unread(&mut s), json!(0));
    s.undo(set, "t").unwrap();
    assert_eq!(unread(&mut s), json!(1), "undoing the delete brings it back");
    s.update(&b.id, &obj(json!({"category": "updates", "labels": ["INBOX", "STARRED"]})), "t").unwrap();
    let r = s
        .sql("SELECT subject, is_starred, category FROM emails WHERE category = 'UPDATES'", &all, 10)
        .unwrap();
    assert_eq!(r.rows, vec![vec![json!("Two"), json!(1), json!("updates")]]);
    // Counting unread mail reads only the index.
    let plan: Vec<String> = s
        .connection()
        .prepare("EXPLAIN QUERY PLAN SELECT count(*) FROM email_rows WHERE is_read = 0")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(plan.iter().any(|p| p.contains("COVERING INDEX email_rows_read")), "{plan:?}");
}

/// A store on disk in a folder of its own, checkpointed in the background.
fn checkpointed(name: &str, limits: checkpoint::Limits) -> (std::path::PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("db-checkpoint-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut s = Store::open(&path).unwrap();
    s.checkpoint_in_background(limits).unwrap();
    (path, s)
}

/// (pages in the log, pages of it in the database file)
fn wal_frames(s: &Store) -> (i64, i64) {
    s.connection().query_row("PRAGMA wal_checkpoint(NOOP)", [], |r| Ok((r.get(1)?, r.get(2)?))).unwrap()
}

fn wal_bytes(path: &std::path::Path) -> u64 {
    std::fs::metadata(path.with_extension("db-wal")).map_or(0, |m| m.len())
}

/// Wait for `done`, up to 20 s.
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn millis(n: u64) -> std::time::Duration {
    std::time::Duration::from_millis(n)
}

#[test]
fn a_quiet_store_is_checkpointed_and_its_grown_log_emptied() {
    let limits = checkpoint::Limits { pages: 100, settle: millis(50), quiet: millis(200) };
    let (path, mut s) = checkpointed("quiet", limits);
    s.create("Note", &obj(json!({"n": 0})), "t").unwrap();
    // One big commit, past the size a quiet log is left at.
    s.connection().execute_batch("CREATE TABLE filler AS SELECT randomblob(5000000) AS bytes").unwrap();
    assert!(wal_frames(&s).0 > 800, "{:?}", wal_frames(&s));
    eventually("the log was emptied", || wal_bytes(&path) == 0);
    // Too little to bother with stays in the log.
    s.create("Note", &obj(json!({"n": 1})), "t").unwrap();
    std::thread::sleep(millis(400));
    let (held, copied) = wal_frames(&s);
    assert!(held > 0 && copied == 0, "{held} {copied}");
    assert_eq!(s.count(&Query::all("Note")).unwrap(), 2);
    // The checkpoint thread may have a file open there yet.
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_log_gone_wild_is_checkpointed_inside_a_commit_and_that_is_counted() {
    let limits = checkpoint::Limits { pages: 2, settle: millis(60_000), quiet: millis(60_000) };
    let (path, s) = checkpointed("wild", limits);
    s.connection().execute_batch("CREATE TABLE filler (bytes BLOB)").unwrap();
    // A reader in the middle of a read, so the thread can't catch the log up.
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT count(*) FROM filler").unwrap();
    spent::take();
    // 40 KB a commit, past 16 times the 2 pages.
    for _ in 0..8 {
        s.connection().execute("INSERT INTO filler VALUES (randomblob(40000))", []).unwrap();
    }
    let spent = spent::take();
    assert!(!spent.checkpoints.is_zero(), "{spent}");
    assert!(spent.log_pages >= 32, "{spent}");
    reader.execute_batch("COMMIT").unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn steady_writes_wait_for_the_thread_and_the_log_starts_over_without_a_checkpoint_in_a_commit() {
    // A thread that would look only a minute after a commit: it acts when asked.
    let limits = checkpoint::Limits { pages: 100, settle: millis(60_000), quiet: millis(60_000) };
    let (path, s) = checkpointed("steady", limits);
    s.connection().execute_batch("CREATE TABLE filler (bytes BLOB)").unwrap();
    let first = wal_restarts(&path);
    spent::take();
    let mut most = 0;
    // 40 KB a commit, with never a pause: 4,000 pages in all, and commits wait from 400.
    for _ in 0..400 {
        s.connection().execute("INSERT INTO filler VALUES (randomblob(40000))", []).unwrap();
        most = most.max(wal_bytes(&path));
    }
    let spent = spent::take();
    assert!(
        wal_restarts(&path) >= first + 3,
        "the log kept starting over: {} times",
        wal_restarts(&path) - first
    );
    assert!(spent.checkpoints.is_zero(), "no commit copied the log itself: {spent}");
    assert!(!spent.held_back.is_zero(), "commits waited for the thread: {spent}");
    assert!(most < 1600 * 4096, "short of where commits checkpoint: {most}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_reader_that_holds_the_log_does_not_keep_commits_waiting() {
    let limits = checkpoint::Limits { pages: 10, settle: millis(60_000), quiet: millis(60_000) };
    let (path, s) = checkpointed("pinned", limits);
    s.connection().execute_batch("CREATE TABLE filler (bytes BLOB)").unwrap();
    // A reader in the middle of a read: the log from here on can't be copied past it.
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT count(*) FROM filler").unwrap();
    let started = std::time::Instant::now();
    spent::take();
    // 100 commits past where they wait (40 pages). Waiting a nap for each would be over 4 s.
    for _ in 0..104 {
        s.connection().execute("INSERT INTO filler VALUES (randomblob(4000))", []).unwrap();
    }
    assert!(started.elapsed() < millis(2_000), "{:?}: {}", started.elapsed(), spent::take());
    reader.execute_batch("COMMIT").unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// How many times the log has started over from its beginning: the checkpoint
/// sequence number in its header.
fn wal_restarts(path: &std::path::Path) -> u32 {
    let log = std::fs::read(path.with_extension("db-wal")).unwrap();
    u32::from_be_bytes(log[12..16].try_into().unwrap())
}

#[test]
fn the_log_stays_bounded_while_writes_never_pause() {
    let limits = checkpoint::Limits { pages: 100, settle: millis(5), quiet: millis(60_000) };
    let (path, s) = checkpointed("busy", limits);
    s.connection().execute_batch("CREATE TABLE filler (bytes BLOB)").unwrap();
    let first = wal_restarts(&path);
    let mut most = 0;
    // 40 KB a commit. How far the log grows in between is up to the disk: it grows for
    // as long as a checkpoint waits for the disk. That it starts over isn't.
    eventually("the log keeps starting over", || {
        for _ in 0..50 {
            s.connection().execute("INSERT INTO filler VALUES (randomblob(40000))", []).unwrap();
            std::thread::sleep(std::time::Duration::from_micros(500)); // the rest of a real write
            most = most.max(wal_bytes(&path));
        }
        wal_restarts(&path) >= first + 3
    });
    assert!(most > 100 * 4096, "and was left alone at first: {most}");
    // The checkpoint thread may have a file open there yet.
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Vacuuming needs the file to itself, and the store's new connection must leave
/// checkpoints to the thread as the old one did.
#[test]
fn vacuuming_works_between_background_checkpoints_and_they_go_on_after() {
    let limits = checkpoint::Limits { pages: 1, settle: millis(1), quiet: millis(1) };
    let (path, mut s) = checkpointed("vacuum", limits);
    for round in 0..10 {
        for n in 0..5 {
            s.create("Note", &obj(json!({"n": n, "round": round})), "t").unwrap();
        }
        s.vacuum().unwrap();
        s.create("Note", &obj(json!({"round": round})), "t").unwrap();
        eventually("checkpointed after vacuuming", || {
            wal_bytes(&path) == 0 || {
                let (held, copied) = wal_frames(&s);
                held == copied
            }
        });
    }
    assert_eq!(s.count(&Query::all("Note")).unwrap(), 60);
    // The checkpoint thread may have a file open there yet.
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_reader_reads_one_moment_of_the_database_and_cannot_write() {
    let dir = std::env::temp_dir().join(format!("db-reader-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut store = Store::open(&path).unwrap();
    let data = |n: i64| json!({ "n": n }).as_object().unwrap().clone();
    let id = store.create("Note", &data(1), "t").unwrap().id;

    let mut reader = Store::open_reader(&path).unwrap();
    let n = |r: &Store| r.get(&id).unwrap().data["n"].clone();
    reader.begin_read().unwrap();
    assert_eq!(n(&reader), 1);
    store.update(&id, &data(2), "t").unwrap();
    assert_eq!(n(&reader), 1, "as it was when the reads began");
    reader.end_read().unwrap();
    reader.begin_read().unwrap();
    assert_eq!(n(&reader), 2);
    let made = store.history(&id).unwrap()[0].change_set;
    assert_eq!(reader.at(&id, made).unwrap()["n"], 1);
    // The SQL views are there, though making them writes.
    assert_eq!(reader.sql("SELECT count(*) FROM emails", &["emails"], 1).unwrap().rows.len(), 1);
    reader.end_read().unwrap();
    assert!(reader.update(&id, &data(3), "t").is_err());
    assert_eq!(n(&store), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Write documents with their bodies apart from now on, as a moved database does.
fn split_bodies(s: &Store) {
    s.connection().execute("INSERT INTO meta (key, value) VALUES ('bodies_split', 1)", []).unwrap();
    s.connection().pragma_update(None, "user_version", bodies::VERSION).unwrap();
}

fn bodies_kept_apart(s: &Store) -> i64 {
    s.connection().query_row("SELECT count(*) FROM bodies", [], |r| r.get(0)).unwrap()
}

#[test]
fn an_emails_page_tree_is_held_whole_through_updates_and_undo() {
    use loro::{LoroValue, ValueOrContainer};
    let mut s = Store::open_in_memory().unwrap();
    let tree = json!({"tag": "div", "children": [{"tag": "p", "children": ["Pears"]}, {"tag": "img"}]});
    let data = obj(json!({
        "from": {"address": "a@example.com"}, "date": 1, "subject": "Fruit", "read": false,
        "text": "Pears", "htmlTree": tree,
    }));
    let mail = s.create("Email", &data, "t").unwrap();
    let whole = |s: &Store| {
        let held = loro_json::data(&s.loro(&mail.id).unwrap()).get("htmlTree");
        matches!(held, Some(ValueOrContainer::Value(LoroValue::Map(_))))
    };
    assert!(whole(&s), "one plain value, not a container for every node");
    assert_eq!(s.get(&mail.id).unwrap().data, data);
    // Only the type's body fields: `from` is an object too, and still merges.
    let from = loro_json::data(&s.loro(&mail.id).unwrap()).get("from");
    assert!(matches!(from, Some(ValueOrContainer::Container(_))));

    let read = s.update(&mail.id, &obj(json!({"read": true})), "t").unwrap();
    let cut = s.update(&mail.id, &obj(json!({"htmlTree": {"children": null, "tag": "span"}})), "t").unwrap();
    assert!(whole(&s));
    assert_eq!(cut.data["htmlTree"], json!({"tag": "span"}));
    assert_eq!(s.get(&mail.id).unwrap().data, loro_json::read(&s.loro(&mail.id).unwrap()));

    let set = s.newest_change_set().unwrap();
    s.undo(set, "t").unwrap();
    assert!(whole(&s));
    let back = s.get(&mail.id).unwrap().data;
    assert_eq!(back["htmlTree"], tree);
    assert_eq!(back["read"], json!(true), "the change before it stays");
    assert_eq!(read.data["htmlTree"], tree);
}

#[test]
fn documents_answer_the_same_with_bodies_apart_together_or_some_of_each() {
    let mail = |n: i64, body: Value| {
        let mut data = obj(json!({
            "from": {"address": "a@example.com"}, "date": n, "subject": format!("Message {n}"), "read": n % 2 == 0,
        }));
        data.extend(obj(body));
        data
    };
    let tree = json!({"tag": "p", "title": null, "children": ["Pears", {"n": 1.5, "on": true}]});
    let make = |at: usize| {
        let mut s = Store::open_in_memory().unwrap();
        let mut made = Vec::new();
        let docs = [
            mail(1, json!({"text": "We have apples", "htmlTree": tree})),
            mail(2, json!({"text": "Café \"quoted\" \\ \u{1F34E} plums"})),
            mail(3, json!({})),
            mail(4, json!({"html": "<b>old</b>", "text": ""})),
            mail(5, json!({"text": "Zebra", "htmlTree": {"text": "nested"}})),
        ];
        for (i, data) in docs.iter().enumerate() {
            if i == at {
                split_bodies(&s);
            }
            made.push(s.create("Email", data, "t").unwrap().id);
        }
        // A type without x-bodies may have a field of the same name.
        made.push(s.create("Memo", &obj(json!({"text": "apples too", "date": 9})), "t").unwrap().id);
        s.update(&made[1], &obj(json!({"subject": "Changed"})), "t").unwrap();
        s.update(&made[4], &obj(json!({"text": "Yak apples", "htmlTree": null})), "t").unwrap();
        let gone = s.delete(&made[0], "t").unwrap();
        s.undo(gone, "t").unwrap();
        (s, made)
    };
    let answers = |s: &mut Store, made: &[String]| -> Vec<String> {
        // Ids differ from store to store: say which one instead.
        let name =
            |text: String| made.iter().enumerate().fold(text, |t, (i, id)| t.replace(id, &format!("#{i}")));
        let mut out = Vec::new();
        for id in made {
            out.push(format!("{:?}", s.get(id).unwrap().data));
            assert!(s.verify(id).unwrap());
        }
        let filters = [
            json!({}),
            json!({"text": "Zebra"}),
            json!({"text": {"$gte": "Y"}}),
            json!({"text": {"$ne": ""}}),
            json!({"text": {"$in": ["", "We have apples"]}}),
            json!({"text": {"$exists": false}}),
            json!({"htmlTree": {"$exists": true}}),
            json!({"htmlTree.tag": "p"}),
            json!({"htmlTree.title": null}),
            json!({"htmlTree.children": {"$contains": "Pears"}}),
            json!({"htmlTree.children.1.n": {"$gt": 1}}),
            json!({"$not": {"html": "<b>old</b>"}, "read": false}),
        ];
        let fields: [&[&str]; 4] =
            [&[], &["subject", "text"], &["htmlTree", "nothing"], &["text", "odd.name"]];
        for (f, only) in filters.iter().flat_map(|f| fields.iter().map(move |o| (f, o))) {
            for order in ["date", "$created", "text"] {
                let q = Query {
                    order_by: vec![OrderBy(order.into(), Direction::Desc)],
                    fields: only.iter().map(|f| f.to_string()).collect(),
                    ..query("Email", f.clone())
                };
                let docs: Vec<_> = s.query(&q).unwrap().into_iter().map(|d| (d.id, d.data)).collect();
                out.push(name(format!("{f} {only:?} {order}: {} {docs:?}", s.count(&q).unwrap())));
                for id in made.iter().take(5) {
                    out.push(format!("{}", s.matches(id, &q.filter).unwrap()));
                }
            }
        }
        for only in fields {
            let only: Vec<String> = only.iter().map(|f| f.to_string()).collect();
            let mut hits = s.search("apples", None, 10, &only).unwrap();
            hits.extend(
                s.find(&protocol::db::FindParams { text: "plum".into(), fields: only, ..Default::default() })
                    .unwrap(),
            );
            let mut hits: Vec<String> = hits
                .iter()
                .map(|h| name(format!("{} {:?} {:?} {:?}", h.id, h.title, h.snippet, h.data)))
                .collect();
            hits.sort(); // equal ranks
            out.push(format!("{hits:?}"));
        }
        out
    };
    let (mut together, made) = make(usize::MAX);
    let expected = answers(&mut together, &made);
    assert_eq!(bodies_kept_apart(&together), 0);
    assert!(
        expected.iter().any(|a| a.contains("Yak apples"))
            && expected.iter().any(|a| a.contains("café") || a.contains("Café"))
    );
    for (at, apart) in [(0, 4), (2, 4), (4, 3)] {
        let (mut s, made) = make(at);
        assert_eq!(bodies_kept_apart(&s), apart, "from document {at}");
        let left: i64 = s
            .connection()
            .query_row(
                "SELECT count(*) FROM doc_json WHERE json LIKE '%apples%' AND type = 'Email'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "written bodies aren't in the JSON copy too");
        for (got, want) in answers(&mut s, &made).iter().zip(&expected) {
            assert_eq!(got, want, "from document {at}");
        }
    }
}

#[test]
fn bodies_go_with_their_document_and_count_as_its_bytes() {
    let mut s = Store::open_in_memory().unwrap();
    split_bodies(&s);
    let text = "word ".repeat(20_000);
    let id =
        s.create("Email", &obj(json!({"from": {"address": "a"}, "date": 1, "text": text})), "t").unwrap().id;
    assert_eq!(bodies_kept_apart(&s), 1);
    let packed: i64 =
        s.connection().query_row("SELECT length(fields) FROM bodies", [], |r| r.get(0)).unwrap();
    let rest: i64 = s
        .connection()
        .query_row(
            "SELECT octet_length(json) + length(snapshot) FROM doc_json JOIN doc_state USING (doc)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(s.usage(Some("Email")).unwrap()["Email"].bytes, (packed + rest) as u64);
    let gone = s.delete(&id, "t").unwrap();
    assert_eq!(bodies_kept_apart(&s), 0, "only live documents have them");
    s.undo(gone, "t").unwrap();
    assert_eq!(s.get(&id).unwrap().data["text"], json!(text));
}

#[test]
fn a_database_with_bodies_apart_opens_and_a_newer_one_does_not() {
    let dir = std::env::temp_dir().join(format!("db-bodies-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let email = obj(json!({"from": {"address": "a"}, "date": 1, "text": "hello"}));
    let mut s = Store::open(&path).unwrap();
    let id = s.create("Email", &email, "t").unwrap().id;
    // An older build opens version 11, and this one leaves it at that.
    assert_eq!(schema_version(s.connection()).unwrap(), 11);
    // It has no bodies table there: a tool can still read the file.
    s.connection().execute_batch("DROP TABLE bodies").unwrap();
    let reader = Store::open_reader(&path).unwrap();
    assert_eq!(reader.get(&id).unwrap().data, email);
    drop(reader);
    drop(s);

    let mut s = Store::open(&path).unwrap();
    split_bodies(&s);
    let apart = s.create("Email", &email, "t").unwrap().id;
    drop(s);
    let s = Store::open(&path).unwrap();
    assert_eq!((bodies_kept_apart(&s), schema_version(s.connection()).unwrap()), (1, 12));
    let reader = Store::open_reader(&path).unwrap();
    for id in [&id, &apart] {
        assert_eq!(s.get(id).unwrap().data, email);
        assert_eq!(reader.get(id).unwrap().data, email);
    }
    s.connection().pragma_update(None, "user_version", 13).unwrap();
    drop((s, reader));
    assert!(matches!(Store::open(&path), Err(Error::Invalid(_))));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn stored_bodies_that_make_no_sense_are_an_error_not_a_crash() {
    let s = Store::open_in_memory().unwrap();
    for bytes in ["x''", "x'01'", "x'ffffffff00'", "x'0a00000001020304'"] {
        let sql = format!("SELECT unpack_bodies({bytes})");
        assert!(s.connection().query_row(&sql, [], |r| r.get::<_, String>(0)).is_err(), "{bytes}");
    }
}

/// Every row of the tables a move changes, and the version.
fn stored(s: &Store) -> (i64, Vec<(i64, String, String)>, i64) {
    let rows = s
        .connection()
        .prepare("SELECT doc, type, json FROM doc_json ORDER BY doc")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    (schema_version(s.connection()).unwrap(), rows, bodies_kept_apart(s))
}

fn emails(s: &mut Store, n: usize) -> Vec<String> {
    let node =
        json!({"tag": "td", "title": null, "width": 1.5, "children": ["Caf\u{e9} \"x\"\n", null, [], {}]});
    (0..n)
        .map(|i| {
            let mut data = obj(json!({"from": {"address": "a"}, "date": i, "subject": format!("S{i}")}));
            if i % 5 != 0 {
                data.insert("text".into(), json!(format!("words {i} ").repeat(300)));
            }
            if i % 3 != 0 {
                data.insert("htmlTree".into(), json!({"children": vec![node.clone(); 60]}));
            }
            if i % 7 == 0 {
                s.create("Memo", &obj(json!({"text": "not an email"})), "t").unwrap();
            }
            s.create("Email", &data, "t").unwrap().id
        })
        .collect()
}

#[test]
fn moving_bodies_out_and_back_leaves_the_database_exactly_as_it_was() {
    let dir = std::env::temp_dir().join(format!("db-bodies-move-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    let mut s = Store::open(&path).unwrap();
    let ids = emails(&mut s, 40);
    let was = stored(&s);
    let docs: Vec<Doc> = ids.iter().map(|id| s.get(id).unwrap()).collect();
    let set = s.newest_change_set().unwrap();
    let same = |s: &Store| {
        for (id, doc) in ids.iter().zip(&docs) {
            assert_eq!(&s.get(id).unwrap(), doc);
        }
    };
    assert!(!s.move_bodies().unwrap(), "nothing to do before it's asked");
    assert_eq!(s.keep_bodies_apart(false).unwrap(), bodies::Layout { apart: false, left: None });
    assert_eq!(stored(&s), was);

    assert_eq!(s.keep_bodies_apart(true).unwrap(), bodies::Layout { apart: true, left: Some(40) });
    assert!(s.move_bodies().unwrap() && s.move_bodies().unwrap());
    let part = s.bodies_layout().unwrap().left.unwrap();
    assert!(part > 0 && part < 40, "a few at a time: {part}");
    same(&s);
    assert!(matches!(s.vacuum(), Err(Error::Invalid(_))), "not half-way");
    // It goes on after a restart, from where it was; asked again, it doesn't start over.
    drop(s);
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.keep_bodies_apart(true).unwrap().left, Some(part));
    while s.move_bodies().unwrap() {
        same(&s);
    }
    assert_eq!(s.bodies_layout().unwrap(), bodies::Layout { apart: true, left: None });
    let moved = stored(&s);
    assert_eq!((moved.0, moved.2), (12, ids.len() as i64 - 3), "all but the ones with no body");
    assert!(
        moved
            .1
            .iter()
            .all(|(_, t, json)| t != "Email" || (!json.contains("words") && !json.contains("htmlTree")))
    );

    s.keep_bodies_apart(false).unwrap();
    assert!(s.move_bodies().unwrap());
    same(&s);
    while s.move_bodies().unwrap() {}
    assert_eq!(stored(&s), was, "byte for byte, and an older build opens it again");
    assert_eq!(s.newest_change_set().unwrap(), set, "history knows nothing of it");
    let settings: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM meta WHERE key LIKE 'bodies%'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(settings, 0);
    drop(s);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_move_can_turn_round_and_documents_can_change_meanwhile() {
    let mut s = Store::open_in_memory().unwrap();
    let ids = emails(&mut s, 30);
    s.keep_bodies_apart(true).unwrap();
    s.move_bodies().unwrap();
    s.update(&ids[0], &obj(json!({"text": "moved, then changed"})), "t").unwrap();
    s.update(&ids[29], &obj(json!({"text": "changed, then moved"})), "t").unwrap();
    s.delete(&ids[28], "t").unwrap();
    s.keep_bodies_apart(false).unwrap();
    s.move_bodies().unwrap();
    s.keep_bodies_apart(true).unwrap();
    while s.move_bodies().unwrap() {}
    for id in ids.iter().filter(|id| **id != ids[28]) {
        assert!(s.verify(id).unwrap());
    }
    assert_eq!(s.get(&ids[0]).unwrap().data["text"], "moved, then changed");
    assert_eq!(s.query(&query("Email", json!({"text": "changed, then moved"}))).unwrap().len(), 1);
    s.keep_bodies_apart(false).unwrap();
    while s.move_bodies().unwrap() {}
    assert_eq!(bodies_kept_apart(&s), 0);
    assert!(ids.iter().filter(|id| **id != ids[28]).all(|id| s.verify(id).unwrap()));
}

#[test]
fn a_vacuumed_database_gives_pages_back_by_itself_from_then_on() {
    let dir = std::env::temp_dir().join(format!("db-release-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db");
    // What a power cut would leave.
    std::fs::write(dir.join("test.db.vacuum.tmp"), "unfinished").unwrap();
    let mut s = Store::open(&path).unwrap();
    assert!(!dir.join("test.db.vacuum.tmp").exists());
    let ids = emails(&mut s, 60);
    let pages =
        |s: &Store, p: &str| s.connection().pragma_query_value(None, p, |r| r.get::<_, i64>(0)).unwrap();
    let fill = |s: &Store| {
        s.connection()
            .execute_batch(
                "CREATE TABLE junk (b BLOB); INSERT INTO junk VALUES (zeroblob(30000000)); DROP TABLE junk;",
            )
            .unwrap()
    };
    fill(&s);
    assert!(!s.release_pages(100).unwrap(), "not before it's vacuumed");
    s.vacuum().unwrap();
    assert_eq!(pages(&s, "freelist_count"), 0);
    assert!(!s.release_pages(100).unwrap(), "nothing free");

    fill(&s);
    let (was, free) = (pages(&s, "page_count"), pages(&s, "freelist_count"));
    assert!(free > 7000, "{free}");
    assert!(s.release_pages(1000).unwrap());
    assert_eq!(pages(&s, "freelist_count"), free - 1000);
    // A page that kept track of those goes with them.
    assert!((was - 1002..=was - 1000).contains(&pages(&s, "page_count")));
    while s.release_pages(1000).unwrap() {}
    assert_eq!(pages(&s, "freelist_count"), 4096, "some are kept for new documents");
    assert!(ids.iter().all(|id| s.verify(id).unwrap()));
    let whole: String = s.connection().query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(whole, "ok");
    drop(s);
    std::fs::remove_dir_all(&dir).unwrap();
}
