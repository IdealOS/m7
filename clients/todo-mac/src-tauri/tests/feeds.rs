//! The device's feeds against a real backup server: they're read, marked, subscribed to
//! and unsubscribed from here, and the device has it all.

mod common;

use common::{BackupServer, Device, TempDir, joined, obj, temp};
use serde_json::{Value, json};
use todo_mac::core::Core;
use todo_mac::feeds::Marks;

const TYPES: [&str; 3] = ["Todo", "Feed", "FeedItem"];
const READ: Marks = Marks { read: Some(true), starred: None };

fn add(pi: &mut Device, doc_type: &str, data: Value) -> String {
    pi.store.create(doc_type, &obj(data), "feedd").unwrap().id
}

fn item(feed: &str, n: i64) -> Value {
    let node = json!({"kind": {"Text": format!("Crossing {n}")}, "style": 0});
    json!({
        "feed": {"$link": feed}, "key": format!("k{n}"), "title": format!("Item {n}"), "date": n,
        "summary": "é".repeat(1000), "htmlTree": {"version": 1, "nodes": [node]},
    })
}

/// A vault whose device has a feed of three items.
fn with_feed(dir: &TempDir, server: &BackupServer) -> (Device, Core, String, Vec<String>) {
    let (mut pi, mac) = joined(dir, server, &TYPES);
    let feed = add(&mut pi, "Feed", json!({"url": "https://tram.example/feed", "title": "Tram Notes"}));
    let items = (1..=3).map(|n| add(&mut pi, "FeedItem", item(&feed, n))).collect();
    pi.sync();
    mac.sync().unwrap();
    (pi, mac, feed, items)
}

#[test]
fn the_devices_feeds_are_listed_and_an_article_comes_when_its_opened() {
    let dir = temp("feeds-list");
    let server = BackupServer::start(dir.0.join("server"));
    let (_pi, mac, feed, items) = with_feed(&dir, &server);
    let got = mac.feeds().unwrap();
    assert_eq!(got.feeds.len(), 1);
    assert_eq!(got.feeds[0].id, feed);
    let titles: Vec<_> = got.items.iter().map(|d| d.data["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Item 3", "Item 2", "Item 1"]);
    assert!(got.items.iter().all(|d| !d.data.contains_key("htmlTree")));
    assert_eq!(got.items[0].data["summary"].as_str().unwrap().chars().count(), 240);

    let article = mac.article(&items[0]).unwrap().unwrap();
    assert_eq!(article["nodes"][0]["kind"]["Text"], "Crossing 1");
    assert!(mac.article(&feed).is_err());
    // They aren't the library's.
    assert!(mac.library_doc(&items[0]).unwrap().is_none());
}

#[test]
fn what_is_read_here_is_read_on_the_device() {
    let dir = temp("feeds-read");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac, feed, items) = with_feed(&dir, &server);
    pi.store.delete(&items[2], "feedd").unwrap();
    // One the device has dropped by the time it's marked isn't a problem.
    mac.mark_items(&[items[0].clone(), "0193a0a0-0000-7000-8000-000000000000".into()], READ).unwrap();
    mac.mark_items(&items[1..2], Marks { read: None, starred: Some(true) }).unwrap();
    // Marked again as it is: nothing to send.
    let sent = mac.sync().unwrap().sent;
    assert_eq!(sent, 2);
    mac.mark_items(&items[..1], READ).unwrap();
    assert_eq!(mac.sync().unwrap().sent, 0);

    pi.sync();
    let one = pi.store.get(&items[0]).unwrap();
    assert_eq!(one.data["read"], true);
    assert!(one.data.contains_key("htmlTree"));
    assert_eq!(pi.store.get(&items[1]).unwrap().data["starred"], true);

    // Only items, and only those marks.
    assert!(mac.mark_items(&[feed], READ).is_err());
    assert!(mac.update(&items[0], &obj(json!({"title": "Mine"}))).is_err());
    assert!(mac.delete(&items[0]).is_err());
}

#[test]
fn the_device_gets_new_subscriptions_and_loses_old_ones() {
    let dir = temp("feeds-subscribe");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac, feed, items) = with_feed(&dir, &server);
    for bad in ["", "https://", "file:///etc/hosts", "https://a b.example/", "tram.example"] {
        assert!(mac.subscribe(bad).is_err(), "{bad:?}");
    }
    let new = mac.subscribe("https://ferry.example/rss").unwrap();
    assert!(mac.unsubscribe(&items[0]).is_err());
    mac.unsubscribe(&feed).unwrap();
    mac.unsubscribe(&feed).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&new.id).unwrap().data["url"], "https://ferry.example/rss");
    assert!(pi.store.get(&feed).is_err());
}

/// How long the list takes with many long articles: `cargo test --test feeds -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn many_items_are_listed_soon() {
    let dir = temp("feeds-many");
    let mac = common::open_mac(&dir, Box::new(todo_mac::core::MemorySecrets::default())).unwrap();
    let mut store = db::Store::open(&dir.0.join("mac/todo.db")).unwrap();
    let feed = store.create("Feed", &obj(json!({"url": "https://tram.example/"})), "t").unwrap().id;
    let nodes: Vec<Value> = (0..200)
        .map(|n| json!({"kind": {"Text": format!("{n} {}", "the tram crossed the river ".repeat(5))}, "style": 0}))
        .collect();
    for n in 0..1000 {
        let mut data = item(&feed, n);
        data["htmlTree"]["nodes"] = json!(nodes);
        store.create("FeedItem", &obj(data), "t").unwrap();
    }
    let from = std::time::Instant::now();
    assert_eq!(mac.feeds().unwrap().items.len(), 1000);
    println!("1000 items: {:?}", from.elapsed());
    let ids: Vec<String> = mac.feeds().unwrap().items.into_iter().take(100).map(|d| d.id).collect();
    let from = std::time::Instant::now();
    mac.mark_items(&ids, READ).unwrap();
    println!("100 marked: {:?}", from.elapsed());
}
