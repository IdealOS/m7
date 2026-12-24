//! maild on a real broker and db, with the pretend account: it syncs at once,
//! and when an app changes mail or a contact by changing documents (as the Mail
//! and Contacts apps do, needing only the database), maild notices and tells
//! Google.

use std::sync::Arc;
use std::time::Duration;

use busd::testing::TestBus;
use protocol::db::{Doc, DocsResult};
use protocol::mail::{MailState, MailStatus};
use serde_json::{Value, json};

/// Ask again until `check` holds (maild works in the background), for 10 s at most.
async fn eventually<F: AsyncFn() -> bool>(what: &str, check: F) {
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn maild_follows_the_documents_apps_change() {
    let dir = std::env::temp_dir().join(format!("maild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;

    let db_conn = bus.system().await;
    db_conn.claim("db").await.unwrap();
    let db_path = dir.join("db.sqlite");
    let store = db::Store::open(&db_path).unwrap();
    tokio::spawn(dbd::serve(db_conn, store, dbd::Config::beside(&db_path)));

    // HTML bodies are read by the real worker, sandboxed.
    maild::html::set_worker(env!("CARGO_BIN_EXE_html-worker").into());
    let fake = Arc::new(maild::fake::Fake::sample());
    let mail = bus.system().await;
    mail.claim("mail").await.unwrap();
    let local = tokio::task::LocalSet::new();
    let source = maild::Source::Fake(fake.clone());
    local.spawn_local(async move { maild::serve(mail, source).await });

    local
        .run_until(async {
            // Stands in for the Mail app, whose own reads and writes go by the
            // grants permd (not running here) hands out.
            let app = bus.system().await;
            let docs = |q: Value| {
                let app = &app;
                async move {
                    let r: DocsResult = serde_json::from_value(app.request("db", "query", q).await.unwrap()).unwrap();
                    r.docs
                }
            };
            let threads = |filter: Value| docs(json!({"type": "Thread", "where": filter, "orderBy": [["date", "desc"]]}));

            // The first sync, said in the account's document and on watch.
            let mut watch = app.request_stream("mail", "watch", Value::Null).await.unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(Ok(part)) = watch.next().await {
                    if serde_json::from_value::<MailStatus>(part).unwrap().state == MailState::Idle {
                        return;
                    }
                }
            })
            .await
            .expect("synced in time");
            let account = docs(json!({"type": "MailAccount"})).await.remove(0);
            assert_eq!(account.data["address"], "you@example.com");
            assert!(account.data.get("syncing").is_none() && account.data.get("error").is_none());
            assert_eq!(threads(json!({"labels": {"$contains": "INBOX"}})).await.len(), 8);

            // An HTML email keeps its text, and its HTML as a tree to show.
            let news = docs(json!({"type": "Email", "where": {"subject": "Winter timetable"}})).await.remove(0);
            assert!(news.data["text"].as_str().unwrap().starts_with("Winter timetable"));
            let tree: simplehtml::Doc = serde_json::from_value(news.data["htmlTree"].clone()).expect("a tree");
            tree.validate(&simplehtml::Limits::default()).unwrap();
            assert!(tree.nodes.iter().any(|n| matches!(&n.kind, simplehtml::Kind::Text(t) if t.contains("Winter timetable"))));
            // Its logo, an inline part it shows by cid:, is a blob.
            let logo = news.data["htmlImages"]["logo@tram"]["$blob"].as_str().expect("the logo, as a blob");
            let blob = app.request_with("db", "get_blob", json!({"hash": logo}), Vec::new(), None).await.unwrap();
            // Read from the start with pread, so it works without /proc (macOS).
            let file = std::fs::File::from(blob.fds[0].try_clone().unwrap());
            let mut bytes = vec![0; file.metadata().unwrap().len() as usize];
            std::os::unix::fs::FileExt::read_exact_at(&file, &mut bytes, 0).unwrap();
            assert!(bytes.starts_with(b"\x89PNG"), "the logo's bytes");
            // A plain one has none.
            let lunch = docs(json!({"type": "Email", "where": {"subject": "Lunch on Friday?"}})).await;
            assert!(lunch.iter().all(|e| e.data.get("htmlTree").is_none()), "{lunch:?}");

            // Archive the newest thread by changing its emails' labels.
            let first = threads(json!({"labels": {"$contains": "INBOX"}})).await.remove(0);
            let emails: Vec<Doc> = docs(json!({"type": "Email", "where": {"threadId": first.data["threadId"]}})).await;
            for e in &emails {
                let labels: Vec<Value> = e.data["labels"].as_array().unwrap().iter().filter(|l| *l != "INBOX").cloned().collect();
                let patch = json!({"id": e.id, "patch": {"labels": labels, "pending": true}});
                app.request("db", "update", patch).await.unwrap();
            }
            eventually("the archive reaches Gmail", async || {
                fake.messages().iter().filter(|m| m.thread_id == first.data["threadId"]).all(|m| !m.labels.contains(&"INBOX".into()))
            })
            .await;
            eventually("the thread leaves the inbox", async || threads(json!({"labels": {"$contains": "INBOX"}})).await.len() == 7).await;

            // Send something new to yourself by making an outbox email.
            let outbox = json!({"type": "Email", "data": {
                "outbox": true, "from": {"address": "you@example.com"}, "to": [{"address": "you@example.com"}],
                "subject": "Note to self", "text": "Milk", "date": 1, "threadId": "outbox-1", "labels": ["SENT"]
            }});
            let made: Doc = serde_json::from_value(app.request("db", "create", outbox).await.unwrap()).unwrap();
            eventually("it's sent and comes back", async || {
                let d = docs(json!({"type": "Email", "where": {"$id": made.id}})).await;
                d.first().is_some_and(|d| d.data.get("gmailId").is_some() && d.data.get("outbox").is_none())
            })
            .await;
            // Its thread is written after it, replacing the outbox's own (only SENT).
            eventually("its thread follows", async || {
                let notes = threads(json!({"subject": "Note to self"})).await;
                notes.first().is_some_and(|t| t.data["labels"] == json!(["INBOX", "SENT", "UNREAD"]))
            })
            .await;
            assert!(fake.messages().iter().any(|m| m.subject == "Note to self"));

            // Contacts came with the first sync; an app's edit reaches Google.
            let contacts = docs(json!({"type": "Contact", "orderBy": [["name", "asc"]]})).await;
            let names: Vec<&str> = contacts.iter().map(|c| c.data["name"].as_str().unwrap()).collect();
            assert_eq!(names, ["Priya Natarajan", "Rosa Mendes", "Sam Okafor"]);
            let account = docs(json!({"type": "MailAccount"})).await.remove(0);
            assert_eq!(account.data["contacts"]["count"], 3);
            let sam = &contacts[2];
            let patch = json!({"id": sam.id, "patch": {"title": "Director", "pending": true}});
            app.request("db", "update", patch).await.unwrap();
            eventually("the edit reaches Google", async || {
                fake.contacts().iter().any(|p| p["organizations"][0]["title"] == "Director")
            })
            .await;
            eventually("and is no longer pending", async || {
                let d = docs(json!({"type": "Contact", "where": {"$id": sam.id.clone()}})).await;
                d.first().is_some_and(|d| d.data.get("pending").is_none())
            })
            .await;

            // Calendars came with the first sync too, past db's schemas: the
            // ones shown in Google Calendar, and their events around today.
            let cals = docs(json!({"type": "Calendar", "orderBy": [["name", "asc"]]})).await;
            let names: Vec<&str> = cals.iter().map(|c| c.data["name"].as_str().unwrap()).collect();
            assert_eq!(names, ["Family", "you@example.com"]);
            let lunch = docs(json!({"type": "Event", "where": {"title": "Lunch with Rosa"}})).await.remove(0);
            assert_eq!(lunch.data["calendar"], "you@example.com");
            assert_eq!(lunch.data["location"], "Café Lisboa, Rua Augusta 1");
            let events = docs(json!({"type": "Event", "limit": 1000})).await;
            let account = docs(json!({"type": "MailAccount"})).await.remove(0);
            assert_eq!(account.data["calendar"]["count"], events.len());
            assert!(account.data["calendar"].get("error").is_none());
            assert!(events.iter().all(|e| e.data["title"] != "A holiday"), "a calendar not shown isn't kept");

            // Its own methods are for tools: no more changing mail through it.
            let e = app.request("mail", "send", json!({})).await.unwrap_err();
            assert_eq!(e.code(), "bad_request");
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn calendars_and_contacts_come_before_the_first_mail() {
    // A new account's first mail takes Gmail's quota for minutes; here the
    // quota's gone from the start, so that sync never ends. Calendars and
    // contacts don't wait for it.
    let dir = std::env::temp_dir().join(format!("maild-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let db_conn = bus.system().await;
    db_conn.claim("db").await.unwrap();
    let db_path = dir.join("db.sqlite");
    let store = db::Store::open(&db_path).unwrap();
    tokio::spawn(dbd::serve(db_conn, store, dbd::Config::beside(&db_path)));

    maild::html::set_worker(env!("CARGO_BIN_EXE_html-worker").into());
    let fake = Arc::new(maild::fake::Fake::sample());
    fake.limit_fetches(Some(0));
    let mail = bus.system().await;
    mail.claim("mail").await.unwrap();
    let local = tokio::task::LocalSet::new();
    let source = maild::Source::Fake(fake.clone());
    local.spawn_local(async move { maild::serve(mail, source).await });

    local
        .run_until(async {
            let app = bus.system().await;
            let docs = |q: Value| {
                let app = &app;
                async move {
                    let r: DocsResult =
                        serde_json::from_value(app.request("db", "query", q).await.unwrap()).unwrap();
                    r.docs
                }
            };
            eventually("calendars and events", async || {
                !docs(json!({"type": "Calendar"})).await.is_empty()
                    && !docs(json!({"type": "Event"})).await.is_empty()
            })
            .await;
            eventually("contacts", async || !docs(json!({"type": "Contact"})).await.is_empty()).await;
            assert!(docs(json!({"type": "Email"})).await.is_empty(), "no mail yet: its quota's gone");
            assert_eq!(fake.fetched(), 0);
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// The CSS tally keeps counts and nothing else: each new HTML email, read by
/// the real worker, counts once towards the features it uses, by names from
/// maild's own lists; what a sender writes (words hidden in made-up
/// properties, values, functions and elements) is only "other", and no
/// subject, sender, text or message id is kept.
#[tokio::test]
async fn the_css_tally_keeps_only_counts() {
    let dir = std::env::temp_dir().join(format!("maild-tally-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let db_conn = bus.system().await;
    db_conn.claim("db").await.unwrap();
    let db_path = dir.join("db.sqlite");
    let store = db::Store::open(&db_path).unwrap();
    tokio::spawn(dbd::serve(db_conn, store, dbd::Config::beside(&db_path)));

    maild::html::set_worker(env!("CARGO_BIN_EXE_html-worker").into());
    let fake = Arc::new(maild::fake::Fake::sample());
    let secret = "hunter2meetatnoon";
    let page = |n: u32| {
        format!(
            "<html><head><style>.a{{box-shadow:0 1px 2px #000;{secret}-x{n}:1;width:fit-content({n}px)}}\
             .b{{color:{secret};width:{secret}(3)}}</style></head><body>\
             <div class=a><p class=b>Private words: {secret}</p></div><{secret}>x</{secret}></body></html>"
        )
    };
    for n in 0..2 {
        fake.deliver_html_at(
            "Secret Sender <spy@example.org>",
            &format!("Subject {secret} {n}"),
            &page(n),
            1_000 + n as i64,
            &["INBOX"],
        );
    }
    let mail = bus.system().await;
    mail.claim("mail").await.unwrap();
    let local = tokio::task::LocalSet::new();
    let source = maild::Source::Fake(fake.clone());
    local.spawn_local(async move { maild::serve(mail, source).await });

    local
        .run_until(async {
            let app = bus.system().await;
            let docs = |q: Value| {
                let app = &app;
                async move {
                    let r: DocsResult =
                        serde_json::from_value(app.request("db", "query", q).await.unwrap()).unwrap();
                    r.docs
                }
            };
            let html_emails = || async {
                docs(json!({"type": "Email"}))
                    .await
                    .iter()
                    .filter(|d| d.data.contains_key("htmlTree"))
                    .count() as u64
            };
            // Every email with an HTML tree counted (the sample's own one too).
            eventually("the tally", async || {
                let t = docs(json!({"type": "MailCssTally"})).await;
                let n = html_emails().await;
                n >= 3 && t.first().and_then(|d| d.data.get("emails")).and_then(Value::as_u64) == Some(n)
            })
            .await;
            let tally = docs(json!({"type": "MailCssTally"})).await;
            assert_eq!(tally.len(), 1, "one document");
            let data = &tally[0].data;
            let mut keys: Vec<&str> = data.keys().map(String::as_str).collect();
            keys.sort();
            assert_eq!(keys, ["emails", "features", "since"], "counts and when they began, nothing else");
            let features = data["features"].as_object().unwrap();
            assert!(features.values().all(|v| v.as_u64().is_some()), "only counts: {features:?}");
            assert_eq!(features.get("property `box-shadow`"), Some(&json!(2)));
            assert_eq!(features.get("value `width: fit-content()`"), Some(&json!(2)));
            for (name, _) in features {
                let known = ["property `", "value `", "element `"].iter().any(|p| name.starts_with(p))
                    || name.contains("(other)");
                assert!(known, "a feature by a name of maild's: {name}");
            }
            // Nothing of the emails' own: not the words they hid, nor who
            // sent them, nor their subjects, nor their ids.
            let text = serde_json::to_string(&tally[0]).unwrap();
            for word in [secret, "hunter", "spy@example.org", "Secret Sender", "Subject", "Private words"] {
                assert!(!text.contains(word), "{word} in {text}");
            }
            for e in docs(json!({"type": "Email"})).await {
                let gmail_id = e.data["gmailId"].as_str().unwrap();
                assert!(!text.contains(gmail_id), "a message id in {text}");
                assert!(!text.contains(&e.id), "an email's document id in {text}");
            }
            // Counted once each: a sync again doesn't count them again.
            let before = data["emails"].as_u64().unwrap();
            app.request("mail", "sync", Value::Null).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            let again = docs(json!({"type": "MailCssTally"})).await;
            assert_eq!(again[0].data["emails"].as_u64(), Some(before));
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// session starts every service at once, so maild may be up before dbd. It
/// waits for dbd rather than failing its first sync: meanwhile its status is
/// never an error or signed out (which `osctl mail status` showed as "no
/// account"), and once dbd is up it syncs.
#[tokio::test]
async fn maild_started_before_db_waits_for_it() {
    let dir = std::env::temp_dir().join(format!("maild-before-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;

    maild::html::set_worker(env!("CARGO_BIN_EXE_html-worker").into());
    let fake = Arc::new(maild::fake::Fake::sample());
    let mail = bus.system().await;
    mail.claim("mail").await.unwrap();
    let local = tokio::task::LocalSet::new();
    let source = maild::Source::Fake(fake.clone());
    local.spawn_local(async move { maild::serve(mail, source).await });

    local
        .run_until(async {
            let tool = bus.system().await;
            let status = || async {
                let v = tool.request("mail", "status", json!({})).await.unwrap();
                serde_json::from_value::<MailStatus>(v).unwrap()
            };
            // A second with no dbd: long past maild's first try.
            for _ in 0..50 {
                let s = status().await;
                assert!(
                    !matches!(s.state, MailState::Error | MailState::SignedOut),
                    "with no dbd yet, maild said {s:?}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(fake.fetched(), 0, "nothing synced without dbd");

            let db_conn = bus.system().await;
            db_conn.claim("db").await.unwrap();
            let db_path = dir.join("db.sqlite");
            let store = db::Store::open(&db_path).unwrap();
            tokio::spawn(dbd::serve(db_conn, store, dbd::Config::beside(&db_path)));

            eventually("a sync once dbd is up", async || {
                let s = status().await;
                assert_ne!(s.state, MailState::Error, "{s:?}");
                s.state == MailState::Idle && s.account.is_some()
            })
            .await;
            let emails: protocol::db::DocsResult = serde_json::from_value(
                tool.request("db", "query", json!({"type": "Email", "limit": 1})).await.unwrap(),
            )
            .unwrap();
            assert!(!emails.docs.is_empty(), "the mail's there");
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}
