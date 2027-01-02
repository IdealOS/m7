//! Apps get only what they may: the documents they created and what their grants
//! cover, followed live from the table permd publishes.

use std::path::PathBuf;
use std::time::Duration;

use bus_client::{CallError, Client, Incoming};
use busd::testing::TestBus;
use protocol::bus::code::PERMISSION_DENIED;
use protocol::db::{Doc, DocsResult, SERVICE, WatchEvent};
use protocol::perm::{self, Access, Grant, GrantsResult, Rule};
use serde_json::{Value, json};
use tokio::sync::watch;

struct Setup {
    dir: PathBuf,
    bus: TestBus,
    /// The grant table the stand-in permd serves and publishes.
    table: watch::Sender<GrantsResult>,
}

impl Setup {
    async fn start(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("dbd-access-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let (table, mut changes) = watch::channel(GrantsResult::default());
        // A stand-in permd: answers `grants`, publishes each change.
        let perm = bus.system().await;
        perm.claim(perm::SERVICE).await.unwrap();
        let mut requests = perm.take_requests().unwrap();
        let current = changes.clone();
        let answers = perm.clone();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = requests.next().await {
                let t = serde_json::to_value(&*current.borrow()).unwrap();
                let _ = answers.respond(id, Ok(t)).await;
            }
        });
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let t = serde_json::to_value(&*changes.borrow_and_update()).unwrap();
                perm.publish(perm::GRANTS_TOPIC, t).await.unwrap();
            }
        });
        let service = bus.system().await;
        service.claim(SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::spawn(dbd::serve(service, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        // dbd is serving once it answers.
        bus.system().await.request(SERVICE, "schemas", Value::Null).await.unwrap();
        Setup { dir, bus, table }
    }

    /// Replace the grants, and give dbd a moment to take them.
    async fn grant(&self, grants: &[(&str, Rule)]) {
        self.table.send_modify(|t| {
            t.version += 1;
            t.grants = grants
                .iter()
                .enumerate()
                .map(|(i, (app, rule))| Grant {
                    id: i as i64 + 1,
                    app: app.to_string(),
                    rule: rule.clone(),
                    granted: 0,
                    by: "test".into(),
                })
                .collect();
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(SERVICE, method, params).await
}

fn denied(r: Result<Value, CallError>) -> bool {
    matches!(&r, Err(e) if e.code() == PERMISSION_DENIED)
}

async fn query(c: &Client, q: Value) -> Vec<String> {
    let found: DocsResult = serde_json::from_value(call(c, "query", q).await.unwrap()).unwrap();
    found.docs.into_iter().map(|d| d.id).collect()
}

async fn create(c: &Client, doc_type: &str, data: Value) -> Result<Doc, CallError> {
    call(c, "create", json!({"type": doc_type, "data": data}))
        .await
        .map(|v| serde_json::from_value(v).unwrap())
}

#[tokio::test]
async fn an_app_without_grants_gets_permission_denied() {
    let s = Setup::start("none").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.nosy").await;
    let note = create(&tool, "Note", json!({"title": "private"})).await.unwrap();

    assert!(denied(create(&app, "Note", json!({})).await.map(|_| Value::Null)));
    assert!(denied(call(&app, "get", json!({"id": note.id})).await));
    assert!(denied(call(&app, "update", json!({"id": note.id, "patch": {"x": 1}})).await));
    assert!(denied(call(&app, "delete", json!({"id": note.id})).await));
    assert!(denied(call(&app, "history", json!({"id": note.id})).await));
    assert!(denied(
        call(&app, "splice", json!({"id": note.id, "path": "title", "at": 0, "delete": 0, "insert": "x"}))
            .await
    ));
    assert!(denied(call(&app, "restore_points", Value::Null).await));
    assert!(call(&app, "compact", Value::Null).await.is_err(), "only the system compacts");
    assert!(denied(call(&app, "trim", json!({"type": "Note"})).await), "trims");
    assert!(denied(call(&app, "vacuum", Value::Null).await), "or vacuums");
    assert!(denied(call(&app, "bodies", json!({"apart": true})).await), "or moves bodies");
    assert_eq!(call(&app, "sync_types", Value::Null).await.unwrap(), json!({"types": []}), "of its types");
    for m in ["sync_outgoing", "sync_sent", "sync_import", "set_sync_types"] {
        assert!(denied(call(&app, m, json!({})).await), "nor syncs: {m}");
    }
    assert!(denied(call(&app, "pin", json!({"id": note.id, "change_set": 1})).await));
    assert!(query(&app, json!({"type": "Note"})).await.is_empty(), "queries see nothing");
    let hits: protocol::db::SearchResult =
        serde_json::from_value(call(&app, "search", json!({"text": "private"})).await.unwrap()).unwrap();
    assert!(hits.docs.is_empty(), "nor does search");
    let found = call(&app, "find", json!({"text": "priv"})).await.unwrap();
    assert_eq!(found["hits"], json!([]), "nor find");
    let found = call(&tool, "find", json!({"text": "priv"})).await.unwrap();
    assert_eq!(found["hits"][0]["id"], json!(note.id), "which the system's find sees");
    // An app can't pretend to be another.
    assert!(denied(call(&app, "get", json!({"id": note.id, "as": "org.example.other"})).await));
    assert_eq!(call(&app, "schemas", Value::Null).await.map(|_| ()), Ok(()));
}

#[tokio::test]
async fn grants_cover_types_and_filters_and_apps_own_what_they_create() {
    let s = Setup::start("grants").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.frame").await;
    let family = create(&tool, "Photo", json!({"album": "Family"})).await.unwrap();
    let work = create(&tool, "Photo", json!({"album": "Work"})).await.unwrap();
    let read_family = Rule::Data(perm::DataRule {
        doc_type: "Photo".into(),
        access: vec![Access::Read, Access::Create],
        filter: json!({"album": "Family"}).as_object().unwrap().clone(),
    });
    s.grant(&[("org.example.frame", read_family)]).await;

    assert_eq!(query(&app, json!({"type": "Photo"})).await, std::slice::from_ref(&family.id));
    assert!(call(&app, "get", json!({"id": family.id})).await.is_ok());
    assert!(denied(call(&app, "get", json!({"id": work.id})).await));
    assert!(
        denied(call(&app, "update", json!({"id": family.id, "patch": {"x": 1}})).await),
        "read isn't write"
    );
    // It may create only what its filter covers, and owns what it creates.
    assert!(denied(create(&app, "Photo", json!({"album": "Work"})).await.map(|_| Value::Null)));
    let mine = create(&app, "Photo", json!({"album": "Family", "by": "me"})).await.unwrap();
    call(&app, "update", json!({"id": mine.id, "patch": {"album": "Holiday"}})).await.unwrap();
    // It may pin versions of what it may change, and only those.
    let first =
        call(&app, "history", json!({"id": mine.id})).await.unwrap()["versions"][0]["change_set"].clone();
    call(&app, "pin", json!({"id": mine.id, "change_set": first})).await.unwrap();
    assert_eq!(call(&app, "history", json!({"id": mine.id})).await.unwrap()["versions"][0]["pinned"], true);
    assert!(
        denied(call(&app, "pin", json!({"id": family.id, "change_set": first})).await),
        "read isn't write"
    );
    assert_eq!(query(&app, json!({"type": "Photo", "orderBy": [["by", "asc"]]})).await.len(), 2);
    // Another app sees none of it.
    let other = s.bus.app("org.example.other").await;
    assert!(query(&other, json!({"type": "Photo"})).await.is_empty());
    // Its own change sets, and only those, are listed and undoable.
    let sets = call(&app, "changes", json!({})).await.unwrap();
    assert!(sets["change_sets"].as_array().unwrap().iter().all(|c| c["origin"] == "org.example.frame"));
    let tools_first =
        call(&tool, "history", json!({"id": work.id})).await.unwrap()["versions"][0]["change_set"].clone();
    assert!(denied(call(&app, "undo", json!({"change_set": tools_first})).await));
}

#[tokio::test]
async fn revoking_takes_effect_at_once_even_for_live_queries() {
    let s = Setup::start("revoke").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.notes").await;
    let note = create(&tool, "Note", json!({"title": "shared"})).await.unwrap();
    s.grant(&[("org.example.notes", Rule::data("Note", &[Access::Read]))]).await;

    let mut live = app.request_stream(SERVICE, "watch", json!({"type": "Note"})).await.unwrap();
    let first: WatchEvent = serde_json::from_value(live.next().await.unwrap().unwrap()).unwrap();
    assert!(matches!(&first, WatchEvent::Initial { docs, .. } if docs.len() == 1), "{first:?}");

    s.grant(&[]).await;
    assert!(denied(call(&app, "get", json!({"id": note.id})).await));
    let part = tokio::time::timeout(Duration::from_secs(2), live.next()).await.unwrap().unwrap().unwrap();
    let diff: WatchEvent = serde_json::from_value(part).unwrap();
    assert!(
        matches!(&diff, WatchEvent::Diff { removed, .. } if removed == std::slice::from_ref(&note.id)),
        "{diff:?}"
    );

    // Granting it back brings it back.
    s.grant(&[("org.example.notes", Rule::data("Note", &[Access::Read]))]).await;
    let part = tokio::time::timeout(Duration::from_secs(2), live.next()).await.unwrap().unwrap().unwrap();
    let diff: WatchEvent = serde_json::from_value(part).unwrap();
    assert!(matches!(&diff, WatchEvent::Diff { added, .. } if added.len() == 1), "{diff:?}");
}

#[tokio::test]
async fn services_acting_for_an_app_get_only_what_it_may() {
    let s = Setup::start("as").await;
    let tool = s.bus.system().await;
    let compositor = s.bus.system().await;
    let note = create(&tool, "Note", json!({"body": "hello"})).await.unwrap();
    let splice =
        |app: &str| json!({"id": note.id, "path": "body", "at": 5, "delete": 0, "insert": "!", "as": app});
    assert!(denied(call(&compositor, "splice", splice("org.example.app")).await));
    s.grant(&[("org.example.app", Rule::data("Note", &[Access::Write]))]).await;
    call(&compositor, "splice", splice("org.example.app")).await.unwrap();
    let history = call(&tool, "history", json!({"id": note.id})).await.unwrap();
    assert_eq!(history["versions"][1]["origin"], "org.example.app", "recorded as the app");
    let e = call(&compositor, "get", json!({"id": note.id, "as": "not an app"})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
}

#[tokio::test]
async fn blobs_are_readable_through_a_readable_document() {
    use std::io::Write;
    let s = Setup::start("blobs").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.viewer").await;
    let path = s.dir.join("blob");
    std::fs::File::create(&path).unwrap().write_all(b"picture").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let put = tool.request_with(SERVICE, "put_blob", Value::Null, vec![file.into()], None).await.unwrap();
    let hash = put.result["hash"].as_str().unwrap().to_owned();
    create(&tool, "Image", json!({"blob": {"$blob": hash}})).await.unwrap();
    let get = |c: Client| {
        let hash = hash.clone();
        async move {
            c.request_with(SERVICE, "get_blob", json!({"hash": hash}), Vec::new(), None)
                .await
                .map(|r| r.result)
        }
    };
    assert!(denied(get(app.clone()).await));
    assert!(denied(call(&app, "blob_info", json!({"hash": hash})).await));
    s.grant(&[("org.example.viewer", Rule::data("Image", &[Access::Read]))]).await;
    assert!(get(app.clone()).await.is_ok());
}

#[tokio::test]
async fn only_system_services_create_many_at_once() {
    let s = Setup::start("create_all").await;
    s.grant(&[("org.example.music", Rule::data("Song", &[Access::Read, Access::Write]))]).await;
    let songs = |n: usize| json!({"type": "Song", "docs": vec![json!({"title": "one"}); n]});
    let app = s.bus.app("org.example.music").await;
    assert!(denied(call(&app, "create_all", songs(1)).await));
    let tool = s.bus.system().await;
    let made = call(&tool, "create_all", songs(2)).await.unwrap();
    assert_eq!(made["docs"].as_array().unwrap().len(), 2);
    assert!(call(&tool, "create_all", songs(protocol::db::MAX_CREATE + 1)).await.is_err());
}

#[tokio::test]
async fn an_app_erases_only_what_it_may_delete() {
    let s = Setup::start("erase").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.music").await;
    let erase = |ids: Vec<&String>| call(&app, "erase", json!({"ids": ids}));
    let song = create(&tool, "Song", json!({"title": "one"})).await.unwrap().id;
    let mine = create(&tool, "Song", json!({"title": "two", "mood": "mine"})).await.unwrap().id;
    assert!(denied(erase(vec![&song]).await));
    assert!(denied(call(&app, "erase", json!({"ids": [song], "dry_run": true})).await), "nor ask its size");
    s.grant(&[("org.example.music", Rule::data("Song", &[Access::Read]))]).await;
    assert!(denied(erase(vec![&song]).await), "reading isn't enough");

    let mut some = Rule::data("Song", &[Access::Write]);
    let Rule::Data(rule) = &mut some else { panic!("a data rule") };
    rule.filter = json!({"mood": "mine"}).as_object().unwrap().clone();
    s.grant(&[("org.example.music", some)]).await;
    assert!(denied(erase(vec![&mine, &song]).await), "all of them or none");
    assert!(call(&tool, "get", json!({"id": mine})).await.is_ok());
    assert_eq!(erase(vec![&mine]).await.unwrap()["docs"], 1);
    // Whether a deleted one matched the filter, nobody can say.
    call(&tool, "delete", json!({"id": song})).await.unwrap();
    assert!(denied(erase(vec![&song]).await));

    s.grant(&[("org.example.music", Rule::data("Song", &[Access::Write, Access::Create]))]).await;
    assert_eq!(erase(vec![&song]).await.unwrap()["docs"], 1);
    let own = create(&app, "Song", json!({"title": "three"})).await.unwrap().id;
    call(&app, "delete", json!({"id": own})).await.unwrap();
    s.grant(&[]).await;
    assert_eq!(erase(vec![&own]).await.unwrap()["docs"], 1, "one it made, deleted already");
    let e = call(&tool, "erase", json!({"ids": [own], "view_as": "org.example.music"})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
}

#[tokio::test]
async fn an_app_lists_and_brings_back_deleted_documents_of_a_type_it_may_change() {
    let s = Setup::start("deleted").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.notes").await;
    let gone = |c: Client, p: Value| async move { call(&c, "deleted", p).await };
    let note = create(&tool, "Note", json!({"title": "a", "mood": "mine"})).await.unwrap().id;
    let song = create(&tool, "Song", json!({"title": "b"})).await.unwrap().id;
    for id in [&note, &song] {
        call(&tool, "delete", json!({"id": id})).await.unwrap();
    }
    let notes = json!({"type": "Note", "system": true});
    let set = gone(tool.clone(), notes.clone()).await.unwrap()["docs"][0]["change_set"].clone();
    let then = json!({"id": note, "change_set": set});

    // Reading them isn't enough, nor is changing some of them.
    let mut some = Rule::data("Note", &[Access::Read, Access::Write]);
    let Rule::Data(rule) = &mut some else { panic!("a data rule") };
    rule.filter = json!({"mood": "mine"}).as_object().unwrap().clone();
    for rule in [Rule::data("Note", &[Access::Read, Access::Create]), some] {
        s.grant(&[("org.example.notes", rule)]).await;
        assert!(denied(gone(app.clone(), notes.clone()).await));
        assert!(denied(call(&app, "at", then.clone()).await));
        assert!(denied(call(&app, "put_back", then.clone()).await));
    }

    s.grant(&[("org.example.notes", Rule::data("Note", &[Access::Read, Access::Write]))]).await;
    let mine = gone(app.clone(), notes.clone()).await.unwrap();
    assert_eq!(mine["docs"].as_array().unwrap().len(), 1);
    assert_eq!(mine["docs"][0]["id"], json!(note));
    assert_eq!(call(&app, "at", then.clone()).await.unwrap()["data"]["title"], "a");
    // Only of that type.
    assert!(denied(gone(app.clone(), json!({"type": "Song", "system": true})).await));
    assert!(denied(gone(app.clone(), json!({"system": true})).await));
    let other = json!({"id": song, "change_set": set});
    assert!(denied(call(&app, "at", other.clone()).await));
    assert!(denied(call(&app, "put_back", other).await));

    call(&app, "put_back", then).await.unwrap();
    assert_eq!(call(&app, "get", json!({"id": note})).await.unwrap()["data"]["title"], "a");
    assert_eq!(gone(app.clone(), notes).await.unwrap()["docs"], json!([]));
}

#[tokio::test]
async fn an_app_erases_everywhere_only_what_it_may_delete() {
    let s = Setup::start("erase-everywhere").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.videos").await;
    call(&tool, "set_sync_types", json!({"types": ["Film", "Note"]})).await.unwrap();
    let film = create(&tool, "Film", json!({"title": "imported"})).await.unwrap().id;
    let all = json!({"ids": [film], "everywhere": true});
    s.grant(&[("org.example.videos", Rule::data("Film", &[Access::Read]))]).await;
    assert_eq!(call(&app, "sync_types", Value::Null).await.unwrap(), json!({"types": ["Film"]}));
    assert!(denied(call(&app, "erase", all.clone()).await), "reading isn't enough");
    s.grant(&[("org.example.videos", Rule::data("Film", &[Access::Read, Access::Write]))]).await;
    let e = call(&app, "erase", json!({"ids": [film]})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request", "it has to say it means everywhere");
    assert_eq!(call(&app, "erase", all).await.unwrap()["synced"], 1);
    assert!(query(&app, json!({"type": "Film"})).await.is_empty());
}

#[tokio::test]
async fn an_app_erases_a_pdf_and_its_words_go_though_it_may_only_read_those() {
    use std::io::Write;
    let s = Setup::start("erase-pdf").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.reader").await;
    let path = s.dir.join("lease.pdf");
    std::fs::File::create(&path).unwrap().write_all(b"%PDF a lease").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let put = tool.request_with(SERVICE, "put_blob", Value::Null, vec![file.into()], None).await.unwrap();
    let data = json!({"type": "application/pdf", "blob": {"$blob": put.result["hash"]}});
    let pdf = create(&tool, "Document", data).await.unwrap().id;
    let page = json!({"document": {"$link": pdf}, "page": 1, "text": "the landlord agrees"});
    create(&tool, "DocumentText", page).await.unwrap();
    s.grant(&[
        ("org.example.reader", Rule::data("Document", &[Access::Read, Access::Write])),
        ("org.example.reader", Rule::data("DocumentText", &[Access::Read])),
    ])
    .await;
    let found = async || {
        let hits = call(&app, "search", json!({"text": "landlord"})).await.unwrap();
        hits["docs"].as_array().unwrap().len()
    };
    assert_eq!(found().await, 1);

    let deleted = call(&app, "delete", json!({"id": pdf})).await.unwrap();
    assert_eq!(found().await, 0);
    call(&app, "undo", json!({"change_set": deleted["change_set"]})).await.unwrap();
    assert_eq!(found().await, 1);

    call(&app, "erase", json!({"ids": [pdf]})).await.unwrap();
    assert!(query(&tool, json!({"type": "DocumentText"})).await.is_empty());
}

#[tokio::test]
async fn an_app_undoes_its_delete_of_a_document_it_didnt_make() {
    let s = Setup::start("undo-delete").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.videos").await;
    let video = create(&tool, "Film", json!({"title": "imported"})).await.unwrap();
    s.grant(&[("org.example.videos", Rule::data("Film", &[Access::Read, Access::Write]))]).await;
    let deleted = call(&app, "delete", json!({"id": video.id})).await.unwrap();
    assert!(query(&app, json!({"type": "Film"})).await.is_empty());
    // Not once it may no longer change them.
    s.grant(&[("org.example.videos", Rule::data("Film", &[Access::Read]))]).await;
    assert!(denied(call(&app, "undo", deleted.clone()).await));
    s.grant(&[("org.example.videos", Rule::data("Film", &[Access::Read, Access::Write]))]).await;
    call(&app, "undo", deleted).await.unwrap();
    assert_eq!(query(&app, json!({"type": "Film"})).await, [video.id]);
}

#[tokio::test]
async fn putting_back_a_version_cant_take_a_document_out_of_an_apps_reach() {
    let s = Setup::start("put-back-guard").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.notes").await;
    let mut some = Rule::data("Note", &[Access::Read, Access::Write]);
    let Rule::Data(rule) = &mut some else { panic!("a data rule") };
    rule.filter = json!({"mood": "mine"}).as_object().unwrap().clone();
    s.grant(&[("org.example.notes", some)]).await;
    let note = create(&tool, "Note", json!({"title": "a", "mood": "theirs"})).await.unwrap().id;
    let first =
        call(&tool, "history", json!({"id": note})).await.unwrap()["versions"][0]["change_set"].clone();
    call(&tool, "update", json!({"id": note, "patch": {"mood": "mine"}})).await.unwrap();
    assert!(denied(call(&app, "put_back", json!({"id": note, "change_set": first})).await));
    assert_eq!(call(&app, "get", json!({"id": note})).await.unwrap()["data"]["mood"], "mine");
}

#[tokio::test]
async fn cached_blobs_are_readable_through_their_document_and_cleared_by_settings() {
    use std::io::Write;
    let s = Setup::start("cache").await;
    let tool = s.bus.system().await;
    let feeds = s.bus.app("org.example.feeds").await;
    let settings = s.bus.app("org.example.settings").await;
    let path = s.dir.join("picture");
    std::fs::File::create(&path).unwrap().write_all(b"a picture from the web").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let put = tool.request_with(SERVICE, "put_blob", Value::Null, vec![file.into()], None).await.unwrap();
    let hash = put.result["hash"].as_str().unwrap().to_owned();
    let feed = create(&tool, "Feed", json!({"url": "https://x.example/rss"})).await.unwrap();
    let item = create(
        &tool,
        "FeedItem",
        json!({"feed": {"$link": feed.id}, "key": "1", "htmlImages": {"https://x.example/a.png": hash}}),
    )
    .await
    .unwrap();
    // Only a system service may cache, and only a stored blob.
    let cache = json!({"hash": hash, "doc": item.id, "expires": i64::MAX});
    assert!(call(&feeds, "cache_blob", cache.clone()).await.is_err());
    call(&tool, "cache_blob", cache).await.unwrap();
    let get = |c: Client| {
        let hash = hash.clone();
        async move { c.request_with(SERVICE, "get_blob", json!({"hash": hash}), Vec::new(), None).await }
    };
    assert!(get(feeds.clone()).await.is_err());
    s.grant(&[
        ("org.example.feeds", Rule::data("FeedItem", &[Access::Read])),
        ("org.example.settings", Rule::capability(perm::capability::STORAGE)),
    ])
    .await;
    assert!(get(feeds.clone()).await.is_ok(), "through the item it's for");
    // Settings sees the cache and clears it; then it's gone for everyone.
    assert!(denied(call(&feeds, "cache_usage", Value::Null).await));
    let usage = call(&settings, "cache_usage", Value::Null).await.unwrap();
    assert_eq!(usage, json!({"blobs": 1, "bytes": 22}));
    assert_eq!(call(&settings, "clear_cache", Value::Null).await.unwrap(), json!({"blobs": 1, "bytes": 22}));
    assert_eq!(call(&settings, "cache_usage", Value::Null).await.unwrap(), json!({"blobs": 0, "bytes": 0}));
    let missing = call(&feeds, "missing_blobs", json!({"hashes": [hash]})).await.unwrap();
    assert_eq!(missing["missing"], json!([hash]));
    assert!(get(feeds).await.is_err());
}

#[tokio::test]
async fn an_app_reads_the_blobs_its_own_app_document_lists_and_no_others() {
    use std::io::Write;
    let s = Setup::start("assets").await;
    let tool = s.bus.system().await;
    let put = |bytes: &'static [u8], name: &str| {
        let path = s.dir.join(name);
        std::fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let tool = tool.clone();
        async move {
            let put =
                tool.request_with(SERVICE, "put_blob", Value::Null, vec![file.into()], None).await.unwrap();
            put.result["hash"].as_str().unwrap().to_owned()
        }
    };
    let card = put(b"ace of spades", "card").await;
    let other = put(b"someone else's picture", "other").await;
    create(
        &tool,
        "App",
        json!({"id": "org.example.cards", "name": "Cards", "assets": {"ace.png": {"$blob": card}}}),
    )
    .await
    .unwrap();
    create(
        &tool,
        "App",
        json!({"id": "org.example.other", "name": "Other", "assets": {"x.png": {"$blob": other}}}),
    )
    .await
    .unwrap();
    let get = |c: Client, hash: String| async move {
        c.request_with(SERVICE, "get_blob", json!({"hash": hash}), Vec::new(), None).await.map(|r| r.result)
    };
    let cards = s.bus.app("org.example.cards").await;
    assert!(get(cards.clone(), card.clone()).await.is_ok(), "its own asset");
    assert!(call(&cards, "blob_info", json!({"hash": card})).await.is_ok());
    assert!(denied(get(cards.clone(), other.clone()).await), "not another app's");
    let seen = query(&cards, json!({"type": "App"})).await;
    assert_eq!(seen.len(), 1, "it reads its own App document (which lists them), not the other");
}

#[tokio::test]
async fn types_counts_only_what_an_app_may_read_and_stats_need_storage() {
    let s = Setup::start("types").await;
    let tool = s.bus.system().await;
    for t in ["Note", "Note", "Photo"] {
        create(&tool, t, json!({})).await.unwrap();
    }
    let all = tool.request(SERVICE, "types", Value::Null).await.unwrap();
    assert_eq!(all["types"], json!({"Note": 2, "Photo": 1}));

    let browser = s.bus.app("org.example.browser").await;
    assert_eq!(browser.request(SERVICE, "types", Value::Null).await.unwrap()["types"], json!({}));
    s.grant(&[("org.example.browser", Rule::data("*", &[Access::Read]))]).await;
    assert_eq!(
        browser.request(SERVICE, "types", Value::Null).await.unwrap()["types"],
        json!({"Note": 2, "Photo": 1})
    );
    assert_eq!(query(&browser, json!({"type": "Photo"})).await.len(), 1, "* reads every type");
    assert!(denied(create(&browser, "Note", json!({})).await.map(|_| Value::Null)), "but writes none");

    assert!(denied(browser.request(SERVICE, "stats", Value::Null).await));
    assert!(denied(browser.request(SERVICE, "restore_points", Value::Null).await));
    s.grant(&[("org.example.browser", Rule::capability("storage"))]).await;
    let stats = browser.request(SERVICE, "stats", Value::Null).await.unwrap();
    assert_eq!((stats["docs"].as_u64(), stats["types"].as_u64()), (Some(3), Some(2)));
    assert!(stats["db_bytes"].as_u64().unwrap() > 0);
    browser.request(SERVICE, "take_restore_point", Value::Null).await.unwrap();
    let points = browser.request(SERVICE, "restore_points", Value::Null).await.unwrap();
    assert_eq!(points["points"].as_array().unwrap().len(), 1, "the one it took");
    assert!(denied(browser.request(SERVICE, "go_back", json!({"taken": 1})).await), "never goes back");
    assert!(denied(browser.request(SERVICE, "load", Value::Null).await), "sysmond tells apps");
}

#[tokio::test]
async fn view_as_reads_what_an_app_sees_and_nothing_more_for_inspect_data_holders() {
    let s = Setup::start("view-as").await;
    let tool = s.bus.system().await;
    let notes = s.bus.app("org.example.notes").await;
    let inspector = s.bus.app("org.example.inspector").await;
    let nosy = s.bus.app("org.example.nosy").await;
    let inspect = || ("org.example.inspector", Rule::capability(perm::capability::INSPECT_DATA));
    let read_family = Rule::Data(perm::DataRule {
        doc_type: "Photo".into(),
        access: vec![Access::Read],
        filter: json!({"album": "Family"}).as_object().unwrap().clone(),
    });
    s.grant(&[
        ("org.example.notes", Rule::data("Note", &[Access::Create])),
        ("org.example.notes", read_family.clone()),
        inspect(),
    ])
    .await;
    let own = create(&notes, "Note", json!({"title": "mine"})).await.unwrap();
    let family = create(&tool, "Photo", json!({"album": "Family"})).await.unwrap();
    let work = create(&tool, "Photo", json!({"album": "Work"})).await.unwrap();
    let as_notes = |mut p: Value| {
        p["view_as"] = json!("org.example.notes");
        p
    };

    // Exactly what notes sees: what it made, and what its grant covers.
    assert_eq!(query(&inspector, as_notes(json!({"type": "Note"}))).await, std::slice::from_ref(&own.id));
    assert_eq!(query(&inspector, as_notes(json!({"type": "Photo"}))).await, std::slice::from_ref(&family.id));
    let types = call(&inspector, "types", as_notes(json!({}))).await.unwrap();
    assert_eq!(types["types"], json!({"Note": 1, "Photo": 1}));
    assert!(call(&inspector, "get", as_notes(json!({"id": family.id}))).await.is_ok());
    assert!(denied(call(&inspector, "get", as_notes(json!({"id": work.id}))).await), "outside notes' grant");
    assert!(call(&inspector, "history", as_notes(json!({"id": own.id}))).await.is_ok());
    // Created by it, with the filter dbd already has.
    let made =
        query(&inspector, as_notes(json!({"type": "Note", "where": {"$createdBy": "org.example.notes"}})));
    assert_eq!(made.await, std::slice::from_ref(&own.id));
    // Its own view is unchanged: the inspector can't read notes' document itself.
    assert!(denied(call(&inspector, "get", json!({"id": own.id})).await));

    // Only reading: nothing changes, and nothing is done as notes.
    for (method, params) in [
        ("update", json!({"id": own.id, "patch": {"x": 1}})),
        ("delete", json!({"id": own.id})),
        ("create", json!({"type": "Note", "data": {}})),
        ("changes", json!({})),
        ("get_blob", json!({"hash": "0".repeat(64)})),
    ] {
        let e = call(&inspector, method, as_notes(params)).await.unwrap_err();
        assert_eq!(e.code(), "bad_request", "{method}: {e}");
    }
    let history = call(&tool, "history", json!({"id": own.id})).await.unwrap();
    assert_eq!(history["versions"].as_array().unwrap().len(), 1, "unchanged");

    // Without inspect_data, no; and view_as doesn't mix with `as` or take a non-id.
    assert!(denied(call(&nosy, "query", as_notes(json!({"type": "Note"}))).await));
    let both = json!({"type": "Note", "as": "org.example.notes", "view_as": "org.example.notes"});
    assert_eq!(call(&tool, "query", both).await.unwrap_err().code(), "bad_request");
    let bad = json!({"type": "Note", "view_as": "nope"});
    assert_eq!(call(&tool, "query", bad).await.unwrap_err().code(), "bad_request");
    // A tool may look as any app.
    assert_eq!(query(&tool, as_notes(json!({"type": "Note"}))).await, std::slice::from_ref(&own.id));
}

#[tokio::test]
async fn a_view_as_live_query_follows_the_app_and_ends_without_inspect_data() {
    let s = Setup::start("view-as-watch").await;
    let tool = s.bus.system().await;
    let inspector = s.bus.app("org.example.inspector").await;
    let inspect = ("org.example.inspector", Rule::capability(perm::capability::INSPECT_DATA));
    let read_notes = ("org.example.notes", Rule::data("Note", &[Access::Read]));
    s.grant(&[inspect.clone(), read_notes.clone()]).await;
    let note = create(&tool, "Note", json!({"title": "a"})).await.unwrap();

    let q = json!({"type": "Note", "view_as": "org.example.notes"});
    let mut live = inspector.request_stream(SERVICE, "watch", q).await.unwrap();
    let first: WatchEvent = serde_json::from_value(live.next().await.unwrap().unwrap()).unwrap();
    assert!(matches!(&first, WatchEvent::Initial { docs, .. } if docs.len() == 1), "{first:?}");

    // notes loses its grant: the view follows it.
    s.grant(std::slice::from_ref(&inspect)).await;
    let part = tokio::time::timeout(Duration::from_secs(2), live.next()).await.unwrap().unwrap().unwrap();
    let diff: WatchEvent = serde_json::from_value(part).unwrap();
    assert!(
        matches!(&diff, WatchEvent::Diff { removed, .. } if removed == std::slice::from_ref(&note.id)),
        "{diff:?}"
    );

    // The inspector loses inspect_data: the live query ends.
    s.grant(&[read_notes]).await;
    let end = tokio::time::timeout(Duration::from_secs(2), live.next()).await.unwrap();
    assert!(matches!(&end, Some(Err(e)) if e.code() == PERMISSION_DENIED), "{end:?}");

    // And a new one is refused.
    let q = json!({"type": "Note", "view_as": "org.example.notes"});
    let mut again = inspector.request_stream(SERVICE, "watch", q).await.unwrap();
    assert!(matches!(again.next().await, Some(Err(e)) if e.code() == PERMISSION_DENIED));
}

#[tokio::test]
async fn sql_reads_only_views_of_types_an_app_reads_all_of() {
    let s = Setup::start("sql").await;
    let tool = s.bus.system().await;
    let app = s.bus.app("org.example.asker").await;
    let mail = json!({"from": {"address": "a@example.com"}, "subject": "Hi", "date": 0, "labels": ["INBOX"]});
    create(&tool, "Email", mail).await.unwrap();
    let sql = |q: &str| json!({"sql": q});

    // Without a grant it reads none.
    assert!(call(&app, "sql", sql("SELECT subject FROM emails")).await.is_err());
    // A grant with a filter isn't enough: the view isn't filtered.
    let some = Rule::Data(perm::DataRule {
        doc_type: "Email".into(),
        access: vec![Access::Read],
        filter: serde_json::from_value(json!({"subject": "Hi"})).unwrap(),
    });
    s.grant(&[("org.example.asker", some)]).await;
    assert!(call(&app, "sql", sql("SELECT subject FROM emails")).await.is_err());
    // All of them is.
    s.grant(&[("org.example.asker", Rule::data("Email", &[Access::Read]))]).await;
    let found = call(&app, "sql", sql("SELECT subject FROM emails")).await.unwrap();
    assert_eq!(found, json!({"columns": ["subject"], "rows": [["Hi"]], "truncated": false}));
    assert!(call(&app, "sql", sql("SELECT title FROM tracks")).await.is_err(), "only those types");
    // A service reads them all.
    assert!(call(&tool, "sql", sql("SELECT count(*) FROM tracks")).await.is_ok());
}

/// What Draw made as `org.idealos.draw` is still its own as `org.moxon-os.draw`, and
/// not the other way round.
#[tokio::test]
async fn a_renamed_app_keeps_what_it_made_under_its_old_id() {
    let s = Setup::start("renamed").await;
    let [was, is, other] = ["org.idealos.draw", "org.moxon-os.draw", "org.moxon-os.mail"];
    let make = || {
        Rule::Data(perm::DataRule {
            doc_type: "Note".into(),
            access: vec![Access::Create],
            filter: Default::default(),
        })
    };
    s.grant(&[(was, make()), (is, make())]).await;
    let (old, new, mail) = (s.bus.app(was).await, s.bus.app(is).await, s.bus.app(other).await);
    let before = create(&old, "Note", json!({"title": "before"})).await.unwrap();
    let after = create(&new, "Note", json!({"title": "after"})).await.unwrap();

    let all = json!({"type": "Note"});
    let (mut both, mut seen) = (vec![before.id.clone(), after.id.clone()], query(&new, all.clone()).await);
    both.sort();
    seen.sort();
    assert_eq!(seen, both);
    assert_eq!(
        query(&old, all.clone()).await,
        std::slice::from_ref(&before.id),
        "an old id gets nothing new"
    );
    assert!(denied(call(&old, "get", json!({"id": after.id})).await));
    assert!(query(&mail, all).await.is_empty());

    call(&old, "update", json!({"id": before.id, "patch": {"title": "changed"}})).await.unwrap();
    let sets = call(&new, "changes", json!({})).await.unwrap();
    assert_eq!(sets["change_sets"].as_array().unwrap().len(), 3, "its own, by either id");
    let set = json!({"change_set": sets["change_sets"][0]["id"]});
    assert!(denied(call(&mail, "undo", set.clone()).await));
    call(&new, "undo", set).await.unwrap();
    assert_eq!(call(&new, "get", json!({"id": before.id})).await.unwrap()["data"]["title"], "before");
}

#[tokio::test]
async fn the_history_capability_sees_and_undoes_what_every_app_did() {
    let s = Setup::start("history").await;
    let history = ("org.example.history", Rule::capability(perm::capability::HISTORY));
    let notes = ("org.example.notes", Rule::data("Note", &[Access::Create]));
    s.grant(&[history, notes]).await;
    let app = s.bus.app("org.example.history").await;
    let maker = s.bus.app("org.example.notes").await;

    let note = create(&maker, "Note", json!({"title": "a"})).await.unwrap();
    call(&maker, "update", json!({"id": note.id, "patch": {"title": "b"}})).await.unwrap();
    call(&maker, "delete", json!({"id": note.id})).await.unwrap();

    let page = call(&app, "timeline", json!({})).await.unwrap();
    let sets: Vec<i64> =
        page["entries"].as_array().unwrap().iter().map(|e| e["id"].as_i64().unwrap()).collect();
    assert_eq!(sets.len(), 3);
    assert_eq!(page["entries"][0]["docs"][0]["title"], "b");
    // A deleted document's versions are there to look at, and it comes back.
    let diff = call(&app, "diff", json!({"id": note.id, "from": sets[2], "to": sets[1]})).await.unwrap();
    assert_eq!(diff["changes"][0]["path"], "title");
    let gone = call(&app, "deleted", json!({})).await.unwrap();
    assert_eq!(gone["docs"][0]["id"], json!(note.id));
    call(&app, "put_back", json!({"id": note.id, "change_set": sets[2]})).await.unwrap();
    let now = call(&maker, "get", json!({"id": note.id})).await.unwrap();
    assert_eq!(now["data"]["title"], "a");
    // It may undo what it didn't make; but nothing lets it write as it likes.
    call(&maker, "update", json!({"id": note.id, "patch": {"title": "c"}})).await.unwrap();
    let edit = call(&app, "timeline", json!({"limit": 1})).await.unwrap()["entries"][0]["id"].clone();
    call(&app, "undo_edits", json!({"id": note.id, "from": edit, "to": edit})).await.unwrap();
    assert!(denied(call(&app, "update", json!({"id": note.id, "patch": {"title": "x"}})).await));

    for method in ["timeline", "deleted", "undo_edits"] {
        let p = json!({"id": note.id, "change_set": sets[2], "from": edit, "to": edit});
        assert!(denied(call(&maker, method, p).await), "{method} without the capability");
    }
}
