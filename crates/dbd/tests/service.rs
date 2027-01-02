//! dbd on a real broker: clients create, read, change, query, search and delete
//! documents over the bus, and each change is recorded under the caller's identity.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bus_client::{CallError, Client};
use protocol::db::{Doc, DocsResult, LoadResult, SERVICE, code};
use serde_json::{Value, json};
use tokio::net::UnixListener;

struct Setup {
    dir: PathBuf,
    socket: PathBuf,
    db: PathBuf,
}

impl Setup {
    async fn start(name: &str) -> Setup {
        Setup::start_with(name, |db| db::Store::open(db).unwrap()).await
    }

    /// Serve the store `open` makes of the database file it's given.
    async fn start_with(name: &str, open: impl FnOnce(&std::path::Path) -> db::Store) -> Setup {
        let dir = std::env::temp_dir().join(format!("dbd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        let db = dir.join("test.db");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let service = Client::connect(&socket).await.unwrap();
        service.claim(SERVICE).await.unwrap();
        let config = dbd::Config::beside(&db);
        tokio::spawn(dbd::serve(service, open(&db), config));
        Setup { dir, socket, db }
    }

    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait for erased documents to have left the restore points and their file the disk,
/// which comes after the answer.
async fn gone(path: &std::path::Path) {
    for _ in 0..500 {
        if !path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} is still there", path.display());
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(SERVICE, method, params).await
}

fn doc(v: Value) -> Doc {
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn documents_round_trip_over_the_bus() {
    let s = Setup::start("crud").await;
    let c = s.client().await;
    let created =
        doc(call(&c, "create", json!({"type": "Note", "data": {"title": "hi", "n": 1}})).await.unwrap());
    assert_eq!(created.doc_type, "Note");
    assert_eq!(doc(call(&c, "get", json!({"id": created.id})).await.unwrap()), created);

    let updated = doc(call(&c, "update", json!({"id": created.id, "patch": {"n": 2}})).await.unwrap());
    assert_eq!(Value::Object(updated.data), json!({"title": "hi", "n": 2}));

    let found: DocsResult = serde_json::from_value(
        call(&c, "query", json!({"type": "Note", "where": {"n": {"$gte": 2}}})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(found.docs.len(), 1);
    let search = json!({"text": "hi", "type": "Note", "fields": ["n"]});
    let hits: protocol::db::SearchResult =
        serde_json::from_value(call(&c, "search", search).await.unwrap()).unwrap();
    let hit = &hits.docs[0];
    assert_eq!((&hit.id, hit.title.as_deref()), (&created.id, Some("hi")));
    assert_eq!(Value::Object(hit.data.clone()), json!({"n": 2}), "only the fields asked for");

    let deleted = call(&c, "delete", json!({"id": created.id})).await.unwrap();
    let gone = call(&c, "get", json!({"id": created.id})).await.unwrap_err();
    assert_eq!(gone.code(), code::NOT_FOUND);
    // The delete's change set undoes it.
    call(&c, "undo", json!({"change_set": deleted["change_set"]})).await.unwrap();
    assert_eq!(call(&c, "get", json!({"id": created.id})).await.unwrap()["id"], json!(created.id));
}

#[tokio::test]
async fn bad_requests_get_error_codes() {
    let s = Setup::start("errors").await;
    let c = s.client().await;
    for (method, params) in [
        ("create", json!({"type": "not a type"})),
        ("create", json!({"data": {}})),
        ("query", json!({"type": "Note", "where": {"a": {"$regex": "x"}}})),
        ("update", json!({"id": "x"})),
        ("drop", json!({})),
    ] {
        let e = call(&c, method, params.clone()).await.unwrap_err();
        assert_eq!(e.code(), "bad_request", "{method} {params}");
    }
    assert_eq!(
        call(&c, "update", json!({"id": "nope", "patch": {}})).await.unwrap_err().code(),
        code::NOT_FOUND
    );
}

/// A schema index the database was too big to build as it opened: dbd serves
/// queries on the field straight away, without it, and builds it in the background.
#[tokio::test]
async fn missing_indexes_are_built_after_serving_starts() {
    let rank = db::schemas::Index::for_field("rank", &["Item"]).unwrap();
    let mut wanted = db::schemas::wanted().unwrap();
    wanted.push(rank.clone());
    let s = Setup::start_with("late-index", |path| {
        let mut store = db::Store::open(path).unwrap();
        for n in 0..500 {
            store.create("Item", &json!({"rank": n % 50}).as_object().unwrap().clone(), "t").unwrap();
        }
        drop(store);
        // As if the file were too big to build it while opening.
        let store = db::Store::open_with(path, &wanted, 0).unwrap();
        assert_eq!(store.missing_indexes(), std::slice::from_ref(&rank));
        store
    })
    .await;
    let c = s.client().await;
    let found: DocsResult = serde_json::from_value(
        call(&c, "query", json!({"type": "Item", "where": {"rank": 7}})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(found.docs.len(), 10);
    // The builder made it: opening the file again finds nothing missing.
    let mut built = false;
    for _ in 0..100 {
        if db::Store::open_with(&s.db, &wanted, 0).unwrap().missing_indexes().is_empty() {
            built = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(built, "the index was never built");
    call(&c, "create", json!({"type": "Item", "data": {"rank": 7}})).await.unwrap();
}

/// The origin comes from the broker's stamp, so a service is recorded by its name.
#[tokio::test]
async fn changes_are_recorded_under_the_callers_identity() {
    let s = Setup::start("origin").await;
    let c = s.client().await;
    c.claim("notes-sync").await.unwrap();
    call(&c, "create", json!({"type": "Note", "data": {}})).await.unwrap();
    // Read the change log from a second connection to the same file (WAL).
    assert_eq!(recorded_origins(&s.db), ["notes-sync"]);
}

/// The origins recorded so far, read through a second `Store` on the same file.
fn recorded_origins(path: &std::path::Path) -> Vec<String> {
    let store = db::Store::open(path).unwrap();
    let mut stmt = store.connection().prepare("SELECT origin FROM change_sets ORDER BY id").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

#[tokio::test]
async fn history_and_undo_over_the_bus() {
    let s = Setup::start("undo").await;
    let c = s.client().await;
    let d = doc(call(&c, "create", json!({"type": "Note", "data": {"title": "a"}})).await.unwrap());
    call(&c, "update", json!({"id": d.id, "patch": {"title": "b"}})).await.unwrap();
    let history: protocol::db::HistoryResult =
        serde_json::from_value(call(&c, "history", json!({"id": d.id})).await.unwrap()).unwrap();
    assert_eq!(history.versions.len(), 2);
    let edit = history.versions[1].change_set;
    let old =
        call(&c, "at", json!({"id": d.id, "change_set": history.versions[0].change_set})).await.unwrap();
    assert_eq!(old, json!({"data": {"title": "a"}}));

    let undo = call(&c, "undo", json!({"change_set": edit})).await.unwrap();
    assert!(undo["change_set"].as_i64().unwrap() > edit);
    assert_eq!(doc(call(&c, "get", json!({"id": d.id})).await.unwrap()).data["title"], "a");
    let changes = call(&c, "changes", json!({"limit": 1})).await.unwrap();
    assert_eq!(changes["change_sets"][0]["undoes"], edit);
    assert_eq!(call(&c, "changes", Value::Null).await.unwrap()["change_sets"].as_array().unwrap().len(), 3);
    assert_eq!(call(&c, "undo", json!({"change_set": 999})).await.unwrap_err().code(), "bad_request");
}

#[tokio::test]
async fn many_clients_at_once() {
    let s = Setup::start("many").await;
    let mut tasks = Vec::new();
    for i in 0..8 {
        let c = s.client().await;
        tasks.push(tokio::spawn(async move {
            for j in 0..25 {
                call(&c, "create", json!({"type": "Item", "data": {"client": i, "n": j}})).await.unwrap();
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let c = s.client().await;
    let all: DocsResult =
        serde_json::from_value(call(&c, "query", json!({"type": "Item", "limit": 1000})).await.unwrap())
            .unwrap();
    assert_eq!(all.docs.len(), 200);
    let one: DocsResult = serde_json::from_value(
        call(&c, "query", json!({"type": "Item", "where": {"client": 3}})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(one.docs.len(), 25);
}

/// The next part of a live query, within a few seconds.
async fn next_part(stream: &mut bus_client::Stream) -> protocol::db::WatchEvent {
    let part = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("a part within 5 s")
        .expect("the stream is open")
        .expect("not an error");
    serde_json::from_value(part).unwrap()
}

#[tokio::test]
async fn live_queries_over_the_bus() {
    use protocol::db::WatchEvent;
    let s = Setup::start("watch").await;
    let c = s.client().await;
    let first = doc(call(&c, "create", json!({"type": "Task", "data": {"n": 5}})).await.unwrap());
    let query = json!({"type": "Task", "where": {"done": {"$ne": true}}, "orderBy": [["n", "asc"]]});
    let mut live = c.request_stream(SERVICE, "watch", query.clone()).await.unwrap();
    let WatchEvent::Initial { docs, .. } = next_part(&mut live).await else { panic!("not the initial part") };
    let mut list = docs;
    assert_eq!(list, std::slice::from_ref(&first));

    // Another client's writes show up; a burst of them arrives in fewer parts.
    // Sent together: one after another, each could take longer than a batch.
    let writer = std::sync::Arc::new(s.client().await);
    let mut burst = tokio::task::JoinSet::new();
    for n in 0..20 {
        let writer = writer.clone();
        burst.spawn(async move {
            call(&writer, "create", json!({"type": "Task", "data": {"n": n}})).await.unwrap();
        });
    }
    burst.join_all().await;
    call(&writer, "update", json!({"id": first.id, "patch": {"done": true}})).await.unwrap();
    // Changes to other types don't wake this query.
    call(&writer, "create", json!({"type": "Note", "data": {}})).await.unwrap();
    let mut parts = 0;
    while list.len() != 20 || list.iter().any(|d| d.id == first.id) {
        let WatchEvent::Diff { added, changed, removed, order, .. } = next_part(&mut live).await else {
            panic!()
        };
        parts += 1;
        list.retain(|d| !removed.contains(&d.id));
        for d in changed {
            let slot = list.iter_mut().find(|x| x.id == d.id).unwrap();
            *slot = d;
        }
        list.extend(added);
        if let Some(order) = order {
            list.sort_by_key(|d| order.iter().position(|id| *id == d.id).unwrap());
        }
    }
    assert!(parts < 21, "{parts} parts for 21 writes");
    let fresh: DocsResult = serde_json::from_value(call(&c, "query", query).await.unwrap()).unwrap();
    assert_eq!(list, fresh.docs);

    // Bad queries and unstreamed watches are refused.
    let mut bad = c
        .request_stream(SERVICE, "watch", json!({"type": "Task", "where": {"a": {"$regex": 1}}}))
        .await
        .unwrap();
    assert_eq!(bad.next().await.unwrap().unwrap_err().code(), "bad_request");
    assert!(bad.next().await.is_none());
    assert_eq!(call(&c, "watch", json!({"type": "Task"})).await.unwrap_err().code(), "bad_request");

    // Dropping the stream stops the live query; the service carries on.
    drop(live);
    call(&writer, "create", json!({"type": "Task", "data": {"n": 99}})).await.unwrap();
    assert_eq!(doc(call(&c, "get", json!({"id": first.id})).await.unwrap()).data["done"], true);
}

/// A lone write shows up without waiting for others ([`dbd::BATCH`]); a burst comes in
/// a few parts, the last of them with its last write.
#[tokio::test]
async fn a_lone_write_shows_at_once_and_a_burst_in_few_parts() {
    use protocol::db::WatchEvent;
    let s = Setup::start("lone-write").await;
    let (c, writer) = (s.client().await, s.client().await);
    let one = doc(call(&writer, "create", json!({"type": "Task", "data": {"n": 0}})).await.unwrap());
    let mut live = c.request_stream(SERVICE, "watch", json!({"type": "Task"})).await.unwrap();
    next_part(&mut live).await;
    let n_of = |event: WatchEvent| {
        let WatchEvent::Diff { changed, .. } = event else { panic!("not a diff") };
        changed.last().expect("a change").data["n"].as_u64().unwrap()
    };

    // The quickest of them, so a busy machine doesn't matter: waiting would hold up all.
    let mut quickest = std::time::Duration::MAX;
    for n in 1..=20 {
        tokio::time::sleep(dbd::BATCH * 2).await;
        let sent = Instant::now();
        let patch = json!({"id": one.id, "patch": {"n": n}});
        let (_, part) = tokio::join!(call(&writer, "update", patch), next_part(&mut live));
        quickest = quickest.min(sent.elapsed());
        assert_eq!(n_of(part), n);
    }
    assert!(quickest < dbd::BATCH, "{quickest:?}");

    tokio::time::sleep(dbd::BATCH * 2).await;
    let started = Instant::now();
    for n in 21..=70 {
        call(&writer, "update", json!({"id": one.id, "patch": {"n": n}})).await.unwrap();
    }
    let mut parts = 1;
    while n_of(next_part(&mut live).await) != 70 {
        parts += 1;
    }
    let most = started.elapsed().as_millis() / dbd::BATCH.as_millis() + 2;
    assert!(parts <= most, "{parts} parts, at most {most} expected");
}

/// A live query whose result is bigger than a bus message used to end with
/// `limit_exceeded` before its first part (the Mail app on a real mailbox: 10,000
/// threads are about 6 MB). It now comes in parts, all but the last marked `more`.
#[tokio::test]
async fn a_live_query_bigger_than_a_bus_message_comes_in_parts() {
    use protocol::db::WatchEvent;
    let s = Setup::start("bigwatch").await;
    let c = s.client().await;
    // About 5 MB in all, over the bus's 4 MB.
    let text = "x".repeat(100_000);
    let mut made = Vec::new();
    for n in 0..50 {
        made.push(doc(call(&c, "create", json!({"type": "Note", "data": {"n": n, "text": text}}))
            .await
            .unwrap()));
    }
    let mut live = c
        .request_stream(SERVICE, "watch", json!({"type": "Note", "orderBy": [["n", "asc"]], "limit": 1000}))
        .await
        .unwrap();
    let WatchEvent::Initial { docs, more: true, .. } = next_part(&mut live).await else {
        panic!("the first part should say more follows")
    };
    let mut list = docs;
    let mut parts = 1;
    loop {
        let WatchEvent::Diff { added, changed, removed, order, more, .. } = next_part(&mut live).await else {
            panic!("the rest should be diffs")
        };
        assert!(changed.is_empty() && removed.is_empty() && order.is_none());
        list.extend(added);
        parts += 1;
        if !more {
            break;
        }
    }
    assert!(parts >= 5, "{parts} parts");
    assert_eq!(list, made);

    // It goes on following changes.
    let last = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 99}})).await.unwrap());
    let WatchEvent::Diff { added, more: false, .. } = next_part(&mut live).await else { panic!() };
    assert_eq!(added, vec![last]);
}

/// A query whose answer is over what a bus message holds is refused with how to ask
/// for less, as it was once all of it had been read and parsed, and dbd goes on.
#[tokio::test]
async fn a_query_bigger_than_a_bus_message_says_to_ask_for_less() {
    let s = Setup::start("bigquery").await;
    let c = s.client().await;
    let text = "x".repeat(100_000);
    for n in 0..50 {
        call(&c, "create", json!({"type": "Note", "data": {"n": n, "text": text}})).await.unwrap();
    }
    let all = json!({"type": "Note", "limit": 1000});
    let e = call(&c, "query", all.clone()).await.unwrap_err();
    assert_eq!(e.code(), "limit_exceeded");
    assert!(e.to_string().contains("`fields`"), "{e}");
    let mut some = all.clone();
    some["fields"] = json!(["n"]);
    let found: DocsResult = serde_json::from_value(call(&c, "query", some).await.unwrap()).unwrap();
    assert_eq!(found.docs.len(), 50);
    // Up to the limit, it's answered whole.
    let mut found = Vec::new();
    for offset in [0, 40] {
        let page = json!({"type": "Note", "limit": 40, "offset": offset});
        let page: DocsResult = serde_json::from_value(call(&c, "query", page).await.unwrap()).unwrap();
        found.extend(page.docs);
    }
    assert_eq!(found.len(), 50);
    assert!(found.iter().all(|d| d.data["text"] == text));
}

/// A file with `text` in it, unlinked, as a descriptor.
fn file_with(dir: &std::path::Path, text: &[u8]) -> std::os::fd::OwnedFd {
    use std::io::{Seek, Write};
    let path = dir.join(format!("upload-{}", uuid_like()));
    let mut f =
        std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&path).unwrap();
    f.write_all(text).unwrap();
    f.rewind().unwrap();
    std::fs::remove_file(&path).unwrap();
    f.into()
}

fn uuid_like() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

#[tokio::test]
async fn blobs_go_in_and_out_as_descriptors() {
    use protocol::db::BlobInfo;
    use std::io::Read;
    let s = Setup::start("blobs").await;
    let c = s.client().await;
    let bytes = b"song bytes ".repeat(10_000);
    let put = c
        .request_with(SERVICE, "put_blob", Value::Null, vec![file_with(&s.dir, &bytes)], None)
        .await
        .unwrap();
    let info: BlobInfo = serde_json::from_value(put.result).unwrap();
    assert_eq!((info.size, info.refs), (bytes.len() as u64, 0));
    assert_eq!(info.hash.len(), 64);
    // The blob is on disk under its hash.
    assert!(s.dir.join("blobs").join(&info.hash[..2]).join(&info.hash[2..]).is_file());

    call(&c, "create", json!({"type": "Track", "data": {"title": "t", "audio": {"$blob": info.hash}}}))
        .await
        .unwrap();
    let got =
        c.request_with(SERVICE, "get_blob", json!({"hash": info.hash}), Vec::new(), None).await.unwrap();
    assert_eq!(got.result["refs"], 1);
    let [fd] = <[_; 1]>::try_from(got.fds).unwrap();
    let mut back = Vec::new();
    std::fs::File::from(fd).read_to_end(&mut back).unwrap();
    assert_eq!(back, bytes);

    // No descriptor, two descriptors, an unknown hash, a bad hash, and an
    // unrecorded blob in a document are all refused.
    assert_eq!(call(&c, "put_blob", Value::Null).await.unwrap_err().code(), "bad_request");
    let two = vec![file_with(&s.dir, b"a"), file_with(&s.dir, b"b")];
    assert_eq!(
        c.request_with(SERVICE, "put_blob", Value::Null, two, None).await.unwrap_err().code(),
        "bad_request"
    );
    let zeros = "0".repeat(64);
    assert_eq!(call(&c, "get_blob", json!({"hash": zeros})).await.unwrap_err().code(), code::NOT_FOUND);
    assert_eq!(call(&c, "blob_info", json!({"hash": "nope"})).await.unwrap_err().code(), code::NOT_FOUND);
    assert_eq!(call(&c, "get_blob", json!({"hash": "../../etc"})).await.unwrap_err().code(), code::NOT_FOUND);
    let missing = json!({"type": "Note", "data": {"f": {"$blob": zeros}}});
    assert_eq!(call(&c, "create", missing).await.unwrap_err().code(), "bad_request");
}

#[tokio::test]
async fn links_diffs_and_schemas_over_the_bus() {
    use protocol::db::{DiffResult, LinksResult, SchemasResult};
    let s = Setup::start("links").await;
    let c = s.client().await;
    let a = doc(call(&c, "create", json!({"type": "Contact", "data": {"name": "Ada"}})).await.unwrap());
    let b =
        doc(call(&c, "create", json!({"type": "Note", "data": {"about": {"$link": a.id}}})).await.unwrap());
    let links: LinksResult =
        serde_json::from_value(call(&c, "links", json!({"id": a.id})).await.unwrap()).unwrap();
    assert_eq!((links.incoming[0].id.as_str(), links.incoming[0].path.as_str()), (b.id.as_str(), "about"));
    let found: DocsResult = serde_json::from_value(
        call(&c, "query", json!({"type": "Note", "where": {"$linksTo": a.id}})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(found.docs[0].id, b.id);

    call(&c, "update", json!({"id": a.id, "patch": {"organization": "AE"}})).await.unwrap();
    let h: protocol::db::HistoryResult =
        serde_json::from_value(call(&c, "history", json!({"id": a.id})).await.unwrap()).unwrap();
    let diff: DiffResult = serde_json::from_value(
        call(
            &c,
            "diff",
            json!({"id": a.id, "from": h.versions[0].change_set, "to": h.versions[1].change_set}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].path, "organization");

    let schemas: SchemasResult =
        serde_json::from_value(call(&c, "schemas", Value::Null).await.unwrap()).unwrap();
    assert!(schemas.schemas.contains_key("Email"));
    let e = call(&c, "create", json!({"type": "Contact", "data": {}})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    assert!(e.to_string().contains("name is required"), "{e}");
}

#[tokio::test]
async fn pinning_and_compacting_over_the_bus() {
    let s = Setup::start("compact").await;
    let c = s.client().await;
    let d = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 1}})).await.unwrap());
    let history = call(&c, "history", json!({"id": d.id})).await.unwrap();
    let created = history["versions"][0]["change_set"].as_i64().unwrap();
    assert_eq!(history["versions"][0]["pinned"], false);
    call(&c, "pin", json!({"id": d.id, "change_set": created})).await.unwrap();
    assert_eq!(call(&c, "history", json!({"id": d.id})).await.unwrap()["versions"][0]["pinned"], true);
    let err = call(&c, "pin", json!({"id": d.id, "change_set": 999})).await.unwrap_err();
    assert_eq!(err.code(), code::NOT_FOUND);
    // Everything here is new, so compaction keeps it all.
    let done = call(&c, "compact", Value::Null).await.unwrap();
    assert_eq!(done, json!({"versions": 0, "change_sets": 0, "blobs": 0, "blob_bytes": 0}));
}

#[tokio::test]
async fn compacting_keeps_the_desktop_backgrounds_pictures_however_the_settings_name_them() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let old = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
        - 2 * DAY_MS;
    let mut hashes = Vec::new();
    let open = |db: &std::path::Path| {
        let mut store = db::Store::open(db).unwrap();
        let blobs = db::Blobs::new(db.with_file_name("blobs")).unwrap();
        for bytes in ["day", "night", "photo", "unused"] {
            let (hash, size) = blobs.write(&mut bytes.as_bytes(), 1000).unwrap();
            store.add_blob(&hash, size).unwrap();
            let sql = "UPDATE blobs SET created = ?2 WHERE hash = ?1";
            store.connection().execute(sql, rusqlite::params![hash, old]).unwrap();
            hashes.push(hash);
        }
        store
    };
    let s = Setup::start_with("backgrounds", open).await;
    let [day, night, photo, unused] = hashes.try_into().unwrap();
    let c = s.client().await;
    let set = async |key: &str, value: Value| {
        let data = json!({"key": key, "value": value});
        doc(call(&c, "create", json!({"type": "Setting", "data": data})).await.unwrap()).id
    };
    // As older settings have them: bare hashes, in either case, and one whose blob
    // is gone already. And one map as a reference.
    let gone = "ab".repeat(32);
    let maps = set("desktop.globe_maps", json!({"day": day.to_uppercase(), "night": {"$blob": night}})).await;
    let background =
        set("desktop.background", json!({"kind": "photo", "blob": photo, "day": gone, "fit": "cover"})).await;
    let other = set("other", json!({"blob": unused})).await;

    for _ in 0..2 {
        call(&c, "compact", Value::Null).await.unwrap();
        for hash in [&day, &night, &photo] {
            assert!(call(&c, "blob_info", json!({"hash": hash})).await.is_ok(), "{hash} was kept");
        }
        assert!(call(&c, "blob_info", json!({"hash": unused})).await.is_err(), "nothing used it");
        let value =
            async |id: &str| doc(call(&c, "get", json!({"id": id})).await.unwrap()).data["value"].clone();
        assert_eq!(value(&maps).await, json!({"day": {"$blob": day}, "night": {"$blob": night}}));
        assert_eq!(
            value(&background).await,
            json!({"kind": "photo", "blob": {"$blob": photo}, "day": gone, "fit": "cover"})
        );
        assert_eq!(value(&other).await, json!({"blob": unused}), "only the background's settings");
    }
}

#[tokio::test]
async fn compacting_erases_mail_and_clips_deleted_over_a_week_ago() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // More than one batch of old deleted mail, one label deleted a day ago, and a
    // note as old as the mail.
    let mut labels = Vec::new();
    let (mut fresh, mut note, mut clip) = (String::new(), String::new(), String::new());
    let open = |db: &std::path::Path| {
        let mut store = db::Store::open(db).unwrap();
        let mut make = |doc_type: &str, data: Value, deleted: i64| {
            let id = store.create(doc_type, data.as_object().unwrap(), "t").unwrap().id;
            store.delete(&id, "t").unwrap();
            let sql = "UPDATE documents SET deleted = ?2 WHERE id = ?1";
            store.connection().execute(sql, rusqlite::params![id, deleted]).unwrap();
            id
        };
        for n in 0..dbd::PURGE_BATCH + 5 {
            let data = json!({"gmailId": format!("L{n}"), "name": format!("Label {n}"), "kind": "user"});
            labels.push(make("Label", data, now - 8 * DAY_MS));
        }
        fresh = make("Label", json!({"gmailId": "F", "name": "Fresh", "kind": "user"}), now - DAY_MS);
        // Not last: the newest row always stays.
        clip = make("Clip", json!({"text": "copied"}), now - 8 * DAY_MS);
        note = make("Note", json!({"text": "mine"}), now - 8 * DAY_MS);
        store
    };
    let s = Setup::start_with("purge", open).await;
    let c = s.client().await;
    call(&c, "compact", Value::Null).await.unwrap();
    for id in labels.iter().chain([&clip]) {
        let err = call(&c, "history", json!({"id": id})).await.unwrap_err();
        assert_eq!(err.code(), code::NOT_FOUND);
    }
    for id in [&fresh, &note] {
        assert!(call(&c, "history", json!({"id": id})).await.is_ok(), "can still be brought back");
    }
}

#[tokio::test]
async fn going_back_to_a_restore_point_over_the_bus() {
    let s = Setup::start("points").await;
    let c = s.client().await;
    let note = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 1}})).await.unwrap());
    let first =
        call(&c, "take_restore_point", Value::Null).await.unwrap()["taken"]["taken"].as_i64().unwrap();
    assert_eq!(call(&c, "take_restore_point", Value::Null).await.unwrap(), json!({}), "nothing changed");
    let chat = json!({"type": "ChatAccount", "data": {"service": "imessage", "user": "Mac"}});
    call(&c, "create", chat).await.unwrap();
    assert_eq!(call(&c, "take_restore_point", Value::Null).await.unwrap(), json!({}), "chat isn't in them");

    call(&c, "update", json!({"id": note.id, "patch": {"n": 2}})).await.unwrap();
    let mut live = c.request_stream(SERVICE, "watch", json!({"type": "Note"})).await.unwrap();
    next_part(&mut live).await;
    let done = call(&c, "go_back", json!({"taken": first})).await.unwrap();
    assert_eq!((&done["changed"], &done["brought_back"], &done["same"]), (&json!(1), &json!(0), &json!(0)));
    next_part(&mut live).await;
    let data = doc(call(&c, "get", json!({"id": note.id})).await.unwrap()).data;
    assert_eq!(data["n"], 1);
    // What was there before has a point of its own, and the way back is an undo.
    let list = call(&c, "restore_points", Value::Null).await.unwrap();
    assert_eq!(list["points"].as_array().unwrap().len(), 2);
    assert_eq!(list["points"][1]["taken"], first);
    call(&c, "undo", json!({"change_set": done["change_set"]})).await.unwrap();
    assert_eq!(doc(call(&c, "get", json!({"id": note.id})).await.unwrap()).data["n"], 2);
    let err = call(&c, "go_back", json!({"taken": 5})).await.unwrap_err();
    assert_eq!(err.code(), code::NOT_FOUND);
}

#[tokio::test]
async fn erasing_frees_the_files_and_live_queries_drop_the_documents() {
    let s = Setup::start("erase").await;
    let c = s.client().await;
    let file = file_with(&s.dir, b"a long song");
    let put = c.request_with(SERVICE, "put_blob", Value::Null, vec![file], None).await.unwrap();
    let hash = put.result["hash"].as_str().unwrap().to_owned();
    let path = s.dir.join("blobs").join(&hash[..2]).join(&hash[2..]);
    let song = json!({"type": "Song", "data": {"audio": {"$blob": hash}}});
    let song = doc(call(&c, "create", song).await.unwrap()).id;
    call(&c, "take_restore_point", Value::Null).await.unwrap();
    let mut live = c.request_stream(SERVICE, "watch", json!({"type": "Song"})).await.unwrap();
    next_part(&mut live).await;

    let would = call(&c, "erase", json!({"ids": [song], "dry_run": true})).await.unwrap();
    assert_eq!((&would["blobs"], &would["blob_bytes"]), (&json!(1), &json!(11)));
    assert!(path.exists() && call(&c, "get", json!({"id": song})).await.is_ok());

    assert_eq!(call(&c, "erase", json!({"ids": [song]})).await.unwrap(), would);
    gone(&path).await;
    let protocol::db::WatchEvent::Diff { removed, .. } = next_part(&mut live).await else {
        panic!("not a diff")
    };
    assert_eq!(removed, std::slice::from_ref(&song));
    let points = call(&c, "restore_points", Value::Null).await.unwrap();
    assert_eq!(points["points"][0]["docs"], 0, "the restore point forgot it");
    let e = call(&c, "erase", json!({"ids": [song]})).await.unwrap_err();
    assert_eq!(e.code(), code::NOT_FOUND);
    let many = vec!["x"; protocol::db::MAX_ERASE + 1];
    assert_eq!(call(&c, "erase", json!({"ids": many})).await.unwrap_err().code(), "bad_request");
}

#[tokio::test]
async fn without_restore_points_none_are_taken() {
    let s = Setup::start_with("nopoints", |db| db::Store::open(db).unwrap()).await;
    // A second dbd on its own bus, configured like `--no-restore-points`.
    let socket = s.dir.join("bus2.sock");
    let own = s.dir.join("own");
    std::fs::create_dir_all(&own).unwrap();
    let db = own.join("other.db");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let service = Client::connect(&socket).await.unwrap();
    service.claim(SERVICE).await.unwrap();
    let config = dbd::Config { points: None, ..dbd::Config::beside(&db) };
    tokio::spawn(dbd::serve(service, db::Store::open(&db).unwrap(), config));
    let c = Client::connect(&socket).await.unwrap();

    call(&c, "create", json!({"type": "Note", "data": {"n": 1}})).await.unwrap();
    assert!(call(&c, "take_restore_point", Value::Null).await.is_err());
    assert!(call(&c, "restore_points", Value::Null).await.is_err());
    assert!(!own.join("points").exists(), "no points folder is made");
}

#[tokio::test]
async fn trimming_and_vacuuming_over_the_bus() {
    let s = Setup::start("trim").await;
    let c = s.client().await;
    let body = "<p class=\"x\">bulky</p>".repeat(4000);
    let mut ids = Vec::new();
    for n in 0..5 {
        let data = json!({"n": n, "text": "small", "html": body});
        ids.push(doc(call(&c, "create", json!({"type": "Mail", "data": data})).await.unwrap()).id);
    }
    // Two at a time, going on from where the last call got to.
    let (mut after, mut trimmed, mut freed) = (Value::Null, 0, 0);
    loop {
        let params = json!({"type": "Mail", "where": {"n": {"$lt": 3}}, "unset": ["html"], "limit": 2, "after": after});
        let t = call(&c, "trim", params).await.unwrap();
        trimmed += t["trimmed"].as_u64().unwrap();
        freed += t["bytes_before"].as_u64().unwrap() - t["bytes_after"].as_u64().unwrap();
        after = t["next"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(trimmed, 3);
    assert!(freed > 3 * 20_000, "{freed}");
    let got = doc(call(&c, "get", json!({"id": ids[0]})).await.unwrap());
    assert_eq!(Value::Object(got.data), json!({"n": 0, "text": "small"}));
    assert!(doc(call(&c, "get", json!({"id": ids[4]})).await.unwrap()).data.contains_key("html"));
    let history = call(&c, "history", json!({"id": ids[0]})).await.unwrap();
    assert_eq!(history["versions"].as_array().unwrap().len(), 1);
    let bad = call(&c, "trim", json!({"type": "Mail", "unset": [""]})).await.unwrap_err();
    assert_eq!(bad.code(), "bad_request");

    let v = call(&c, "vacuum", Value::Null).await.unwrap();
    let (before, after) = (v["bytes_before"].as_u64().unwrap(), v["bytes_after"].as_u64().unwrap());
    assert!(after < before, "{v}");
    assert_eq!(after, std::fs::metadata(&s.db).unwrap().len() + wal_len(&s.db));
    // dbd goes on, on the new file.
    let more = doc(call(&c, "create", json!({"type": "Mail", "data": {"n": 9}})).await.unwrap());
    assert_eq!(doc(call(&c, "get", json!({"id": more.id})).await.unwrap()).data["n"], 9);
    assert_eq!(doc(call(&c, "get", json!({"id": ids[4]})).await.unwrap()).data["text"], "small");
}

fn wal_len(db: &std::path::Path) -> u64 {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    std::fs::metadata(std::path::PathBuf::from(wal)).map(|m| m.len()).unwrap_or(0)
}

/// Sync's methods carry one dbd's changes to another: what backupd does through
/// the backup server, here hand to hand.
#[tokio::test]
async fn sync_methods_carry_changes_between_two_dbds() {
    let (a, b) = (Setup::start("sync-a").await, Setup::start("sync-b").await);
    let (ca, cb) = (a.client().await, b.client().await);
    for c in [&ca, &cb] {
        call(c, "set_sync_types", json!({"types": ["Todo"]})).await.unwrap();
        assert_eq!(call(c, "sync_types", Value::Null).await.unwrap(), json!({"types": ["Todo"]}));
    }
    let todo =
        doc(call(&ca, "create", json!({"type": "Todo", "data": {"title": "Buy milk"}})).await.unwrap());
    call(&ca, "create", json!({"type": "Note", "data": {"title": "stays"}})).await.unwrap();

    // Hand A's outgoing to B, then tell A it went.
    let send = |from: Client, to: Client| async move {
        let out = call(&from, "sync_outgoing", json!({"limit": 100, "max_bytes": 1 << 20})).await.unwrap();
        let records = out["records"].clone();
        let n = records.as_array().unwrap().len();
        let got = call(&to, "sync_import", json!({"records": records, "origin": "sync"})).await.unwrap();
        let ids: Vec<Value> = records.as_array().unwrap().iter().map(|r| r["id"].clone()).collect();
        call(&from, "sync_sent", json!({"ids": ids, "versions": out["versions"], "through": out["through"]}))
            .await
            .unwrap();
        (n, got)
    };
    let (n, got) = send(ca.clone(), cb.clone()).await;
    assert_eq!(n, 1, "only the to-do goes");
    assert_eq!(got, json!({"changed": 1, "unchanged": 0, "ignored": 0, "skipped": []}));
    assert_eq!(doc(call(&cb, "get", json!({"id": todo.id})).await.unwrap()), todo);
    // Marked sent: nothing more to go.
    assert_eq!(send(ca.clone(), cb.clone()).await.0, 0);

    // An edit on B comes back to A, recorded as sync's.
    call(&cb, "update", json!({"id": todo.id, "patch": {"done": true}})).await.unwrap();
    let (n, got) = send(cb.clone(), ca.clone()).await;
    assert_eq!((n, got["changed"].clone()), (1, json!(1)));
    let back = doc(call(&ca, "get", json!({"id": todo.id})).await.unwrap());
    assert_eq!(Value::Object(back.data), json!({"title": "Buy milk", "done": true}));
    let history = call(&ca, "history", json!({"id": todo.id})).await.unwrap();
    assert_eq!(history["versions"][1]["origin"], "sync", "{history}");

    // A type B doesn't sync is left alone; damaged bytes are skipped, with why.
    let foreign = json!([
        {"id": "0193a0a0-0000-7000-8000-000000000001", "type": "Note", "created": 0, "bytes": "00"},
        {"id": "0193a0a0-0000-7000-8000-000000000002", "type": "Todo", "created": 0, "bytes": "zz"},
    ]);
    let got = call(&cb, "sync_import", json!({"records": foreign, "origin": "sync"})).await.unwrap();
    assert_eq!((got["ignored"].clone(), got["skipped"].as_array().unwrap().len()), (json!(1), 1));
    let bad = call(&ca, "sync_sent", json!({"ids": ["x"], "versions": [], "through": 0})).await.unwrap_err();
    assert_eq!(bad.code(), "bad_request");
}

/// A device lets go of a file as it hears that another erased its document.
#[tokio::test]
async fn erasing_everywhere_frees_the_file_on_the_other_device() {
    let (a, b) = (Setup::start("everywhere-a").await, Setup::start("everywhere-b").await);
    let (ca, cb) = (a.client().await, b.client().await);
    let mut hash = String::new();
    for (s, c) in [(&a, &ca), (&b, &cb)] {
        call(c, "set_sync_types", json!({"types": ["Film"]})).await.unwrap();
        let file = file_with(&s.dir, b"a long film");
        let put = c.request_with(SERVICE, "put_blob", Value::Null, vec![file], None).await.unwrap();
        hash = put.result["hash"].as_str().unwrap().to_owned();
    }
    let path = |s: &Setup| s.dir.join("blobs").join(&hash[..2]).join(&hash[2..]);
    let film = json!({"type": "Film", "data": {"video": {"$blob": hash}}});
    let film = doc(call(&ca, "create", film).await.unwrap()).id;
    let send = async || {
        let out = call(&ca, "sync_outgoing", json!({"limit": 100, "max_bytes": 1 << 20})).await.unwrap();
        let p = json!({"records": out["records"], "origin": "sync"});
        assert_eq!(call(&cb, "sync_import", p).await.unwrap()["changed"], 1);
        let p = json!({"ids": [film], "versions": out["versions"], "through": out["through"]});
        call(&ca, "sync_sent", p).await.unwrap();
    };
    send().await;
    call(&cb, "take_restore_point", Value::Null).await.unwrap();
    let mut live = cb.request_stream(SERVICE, "watch", json!({"type": "Film"})).await.unwrap();
    next_part(&mut live).await;
    assert!(path(&a).exists() && path(&b).exists());

    let done = call(&ca, "erase", json!({"ids": [film], "everywhere": true})).await.unwrap();
    assert_eq!((&done["synced"], &done["blob_bytes"]), (&json!(1), &json!(11)));
    gone(&path(&a)).await;
    assert!(path(&b).exists());
    send().await;
    gone(&path(&b)).await;
    let protocol::db::WatchEvent::Diff { removed, .. } = next_part(&mut live).await else {
        panic!("not a diff")
    };
    assert_eq!(removed, std::slice::from_ref(&film));
    let points = call(&cb, "restore_points", Value::Null).await.unwrap();
    assert_eq!(points["points"][0]["docs"], 0, "the restore point forgot it");
}

/// Counts until dbd gives up on it, a few seconds later.
const SLOW_READ: &str =
    "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n";

#[tokio::test]
async fn a_slow_read_holds_up_neither_reads_nor_writes() {
    let s = Setup::start("slow-read").await;
    let c = s.client().await;
    let note = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 0}})).await.unwrap());
    let slow = call(&c, "sql", json!({"sql": SLOW_READ}));
    let quick = async {
        for n in 1..20 {
            call(&c, "update", json!({"id": note.id, "patch": {"n": n}})).await.unwrap();
            assert_eq!(doc(call(&c, "get", json!({"id": note.id})).await.unwrap()).data["n"], n);
            let found = call(&c, "query", json!({"type": "Note", "where": {"n": n}})).await.unwrap();
            assert_eq!(found["docs"].as_array().unwrap().len(), 1);
        }
    };
    tokio::select! {
        biased;
        r = slow => panic!("the slow read ended first: {r:?}"),
        () = quick => {}
    }
}

#[tokio::test]
async fn a_read_sees_the_writes_sent_before_it_answered_or_not() {
    let s = Setup::start("read-after").await;
    let c = s.client().await;
    let note = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 0}})).await.unwrap());
    for n in 1..100 {
        // Both are sent before either is answered, in this order.
        let (written, read) = tokio::join!(
            biased;
            call(&c, "update", json!({"id": note.id, "patch": {"n": n}})),
            call(&c, "get", json!({"id": note.id})),
        );
        written.unwrap();
        assert_eq!(doc(read.unwrap()).data["n"], n);
    }
}

#[tokio::test]
async fn vacuuming_waits_for_reads_and_they_go_on_after() {
    let s = Setup::start("vacuum-reads").await;
    let c = s.client().await;
    let note = doc(call(&c, "create", json!({"type": "Note", "data": {"n": 0}})).await.unwrap());
    for n in 1..5 {
        // Every reader has a connection open, and may be reading.
        let get = || call(&c, "get", json!({"id": note.id}));
        let (.., vacuumed) =
            tokio::join!(get(), call(&c, "types", json!({})), get(), get(), call(&c, "vacuum", json!({})));
        vacuumed.unwrap();
        call(&c, "update", json!({"id": note.id, "patch": {"n": n}})).await.unwrap();
        assert_eq!(doc(get().await.unwrap()).data["n"], n, "not the file from before");
        assert_eq!(call(&c, "types", json!({})).await.unwrap(), json!({"types": {"Note": 1}}));
    }
}

#[tokio::test]
async fn bodies_move_in_the_background_and_back_and_the_file_can_be_compacted_after() {
    let s = Setup::start("bodies").await;
    let c = s.client().await;
    let mut ids = Vec::new();
    for n in 0..30 {
        let data = json!({"from": {"address": "a@example.com"}, "date": n, "text": format!("words {n} ").repeat(500)});
        ids.push(doc(call(&c, "create", json!({"type": "Email", "data": data})).await.unwrap()).id);
    }
    assert_eq!(call(&c, "bodies", json!({})).await.unwrap(), json!({"apart": false}));
    for apart in [true, false, true] {
        let now = call(&c, "bodies", json!({"apart": apart})).await.unwrap();
        assert_eq!(now["apart"], apart);
        while call(&c, "bodies", json!({})).await.unwrap().get("left").is_some() {
            let got = doc(call(&c, "get", json!({"id": ids[29]})).await.unwrap());
            assert!(got.data["text"].as_str().unwrap().starts_with("words 29"));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(call(&c, "bodies", json!({})).await.unwrap(), json!({"apart": apart}));
    }
    call(&c, "vacuum", Value::Null).await.unwrap();
    let found =
        call(&c, "query", json!({"type": "Email", "where": {"date": {"$lt": 3}}, "fields": ["text"]}));
    assert_eq!(found.await.unwrap()["docs"].as_array().unwrap().len(), 3);
    assert!(call(&c, "bodies", json!({"apart": "yes"})).await.is_err());
}

/// `load` counts what's done, and is answered while a write holds up those behind it.
#[tokio::test]
async fn load_says_what_dbd_does_even_while_its_stuck() {
    let s = Setup::start("load").await;
    let c = s.client().await;
    let load = async || -> LoadResult {
        let asked = c.request_timeout(SERVICE, "load", Value::Null, Duration::from_secs(1)).await;
        serde_json::from_value(asked.expect("answered at once")).unwrap()
    };
    let note = |n: i32| json!({"type": "Note", "data": {"n": n}});
    let before = load().await;
    for n in 0..3 {
        call(&c, "create", note(n)).await.unwrap();
    }
    for _ in 0..5 {
        call(&c, "query", json!({"type": "Note"})).await.unwrap();
    }
    let after = load().await;
    assert_eq!((after.writes - before.writes, after.reads - before.reads), (3, 5));
    assert!(after.store_busy_ms > before.store_busy_ms && after.readers_busy_ms > before.readers_busy_ms);
    assert!(after.store_busy_ms - before.store_busy_ms <= after.up_ms - before.up_ms);

    // Another connection takes the write lock, so the store's thread waits for it.
    let other = rusqlite::Connection::open(&s.db).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let held: Vec<_> = (0..3)
        .map(|n| {
            let (c, note) = (c.clone(), note(n));
            tokio::spawn(async move { call(&c, "create", note).await })
        })
        .collect();
    let began = Instant::now();
    let mut stuck = load().await;
    while stuck.waiting < 2 && began.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(5)).await;
        stuck = load().await;
    }
    assert_eq!(stuck.waiting, 2, "behind the one that's stuck");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let later = load().await;
    assert!(later.store_busy_ms - stuck.store_busy_ms >= 90.0, "what it's in the middle of counts");
    other.execute_batch("ROLLBACK").unwrap();
    for h in held {
        h.await.unwrap().unwrap();
    }
}
