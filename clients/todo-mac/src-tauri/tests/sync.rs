//! The app's core against a real backup server: it joins the vault a Moxon
//! device set up, and to-dos and notes go both ways, as they do between the Pi and this Mac.

mod common;

use backupd::offsite::set_up;
use common::{BackupServer, Device, FAST_KDF, joined, obj, open_mac, temp};
use protocol::db::Query;
use serde_json::{Value, json};
use todo_mac::core::{Core, MemorySecrets, Secrets, Splice, Spliced, TYPES, VAULT_SECRET};

/// What the tests here do on the device.
trait Pi {
    fn todos(&self) -> Vec<protocol::db::Doc>;
    fn splice(&mut self, id: &str, at: usize, delete: usize, insert: &str);
    fn body(&self, id: &str) -> Value;
}

impl Pi for Device {
    fn todos(&self) -> Vec<protocol::db::Doc> {
        self.store.query(&Query::all("Todo")).unwrap()
    }

    /// Edit note `id`'s body, as the Editor does.
    fn splice(&mut self, id: &str, at: usize, delete: usize, insert: &str) {
        self.store.splice(id, "body", at, delete, insert, "test").unwrap();
    }

    fn body(&self, id: &str) -> Value {
        self.store.get(id).unwrap().data["body"].clone()
    }
}

/// Edit note `id` on the Mac, where its `field` is `base`.
fn splice(
    mac: &Core,
    (id, field): (&str, &str),
    base: &str,
    (at, delete): (usize, usize),
    insert: &str,
) -> Result<Spliced, String> {
    let [id, field, base, insert] = [id, field, base, insert].map(String::from);
    mac.splice(&Splice { id, field, base, at, delete, insert })
}

fn mac_body(mac: &Core) -> Value {
    mac.notes().unwrap()[0].data["body"].clone()
}

#[test]
fn the_mac_joins_the_devices_vault_and_todos_go_both_ways() {
    let dir = temp("both-ways");
    let server = BackupServer::start(dir.0.join("server"));
    let vault = server.vault();

    // The device sets up the vault, and shows its recovery code.
    let (keys, code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let mut store = db::Store::open(&dir.0.join("pi.db")).unwrap();
    store.set_sync_types(&["Todo"]).unwrap();
    let mut pi = Device { store, keys, cursor: 0 };
    pi.store.create("Todo", &obj(json!({"title": "From the Pi", "order": 1})), "test").unwrap();
    pi.sync();

    // The Mac: not joined, so it can't sync; a wrong code doesn't join.
    let mac = open_mac(&dir, Box::new(MemorySecrets::default())).unwrap();
    assert!(!mac.status().joined);
    assert!(mac.sync().is_err());
    assert!(mac.join(&server.url, &server.invite(&vault), "not a recovery code", "mac").is_err());
    assert!(!mac.status().joined);

    // Joined, it gets the device's to-do.
    let status = mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").unwrap();
    assert!(status.joined);
    let last = mac.sync().unwrap();
    assert_eq!(last.received, 1);
    let docs = mac.docs().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].data["title"], "From the Pi");

    // A to-do made on the Mac reaches the device; the device completes it; the Mac sees it.
    let made = mac.create("Todo", &obj(json!({"title": "From the Mac", "order": 2}))).unwrap();
    assert_eq!(mac.sync().unwrap().sent, 1);
    pi.sync();
    assert!(pi.todos().iter().any(|d| d.id == made.id && d.data["title"] == "From the Mac"));
    pi.store.update(&made.id, &obj(json!({"completed": 1_765_000_000_000i64})), "test").unwrap();
    pi.sync();
    mac.sync().unwrap();
    let back = mac.docs().unwrap().into_iter().find(|d| d.id == made.id).unwrap();
    assert_eq!(back.data["completed"], 1_765_000_000_000i64);

    // Deleted on the Mac, it's gone from the device.
    mac.delete(&made.id).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert!(pi.todos().iter().all(|d| d.id != made.id));

    // Joining again is refused.
    assert!(mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").is_err());
}

#[test]
fn it_keeps_only_todo_documents_and_refuses_damaged_keys() {
    let dir = temp("types");
    let secrets = MemorySecrets::default();
    let mac = open_mac(&dir, Box::new(MemorySecrets::default())).unwrap();
    assert!(mac.create("Email", &obj(json!({"subject": "no"}))).is_err());
    let p = mac.create("Project", &obj(json!({"title": "House", "order": 1}))).unwrap();
    mac.update(&p.id, &obj(json!({"title": "Home"}))).unwrap();
    assert_eq!(mac.docs().unwrap()[0].data["title"], "Home");
    drop(mac);

    // Keys in the Keychain are damaged: it says so rather than starting unjoined.
    secrets.save(VAULT_SECRET, "{\"not\": \"keys\"}").unwrap();
    assert!(open_mac(&dir, Box::new(secrets)).is_err());
}

#[test]
fn a_todos_notes_edited_on_both_sides_keep_both_edits() {
    let dir = temp("todo-notes");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["Todo"]);
    let id = pi.store.create("Todo", &obj(json!({"title": "Shop", "notes": "milk\n"})), "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();
    let notes = |mac: &Core| mac.docs().unwrap()[0].data["notes"].clone();

    // Apart.
    pi.store.splice(&id, "notes", 0, 0, "oats\n", "test").unwrap();
    mac.update(&id, &obj(json!({"notes": "milk\neggs\n"}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    mac.sync().unwrap();
    assert_eq!(notes(&mac), "oats\nmilk\neggs\n");
    assert_eq!(pi.todos()[0].data["notes"], notes(&mac));

    // The Pi's edit arrives while the field is being typed in on the Mac.
    pi.store.splice(&id, "notes", 0, 5, "", "test").unwrap();
    pi.sync();
    mac.sync().unwrap();
    let base = [("notes".to_owned(), "oats\nmilk\neggs\n".to_owned())].into();
    let typed = obj(json!({"notes": "oats\nmilk\neggs\ntea\n"}));
    assert_eq!(mac.update_typed(&id, &typed, &base).unwrap().data["notes"], "milk\neggs\ntea\n");
}

#[test]
fn a_note_edited_on_both_sides_while_apart_keeps_both_edits() {
    let dir = temp("notes");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["Todo", "TextDocument"]);
    let note = obj(json!({"title": "Trip", "body": "Pack 🧦 socks\nBook a train"}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();
    assert_eq!(mac_body(&mac), "Pack 🧦 socks\nBook a train");

    // Apart: the Mac adds after the emoji (one character, two UTF-16 units), and
    // the device changes the last line.
    let done = splice(&mac, (&id, "body"), "Pack 🧦 socks\nBook a train", (7, 0), "warm ").unwrap();
    assert!(done.applied);
    assert_eq!(done.doc.data["body"], "Pack 🧦 warm socks\nBook a train");
    pi.splice(&id, 20, 5, "ferry");
    assert_eq!(pi.body(&id), "Pack 🧦 socks\nBook a ferry");
    splice(&mac, (&id, "title"), "Trip", (4, 0), " north").unwrap();

    mac.sync().unwrap();
    pi.sync();
    mac.sync().unwrap();
    let both = "Pack 🧦 warm socks\nBook a ferry";
    assert_eq!(pi.body(&id), both);
    assert_eq!(mac_body(&mac), both);
    assert_eq!(pi.store.get(&id).unwrap().data["title"], "Trip north");

    // Deleted on the Mac, it's gone from the device.
    mac.delete(&id).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert!(pi.store.query(&Query::all("TextDocument")).unwrap().is_empty());
}

#[test]
fn a_note_is_archived_deleted_and_brought_back_on_every_device() {
    let dir = temp("archive");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let note = obj(json!({"title": "Trip", "body": "Pack socks"}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();
    mac.update(&id, &obj(json!({"archived": true}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&id).unwrap().data["archived"], true);

    // Deleted on the Mac, and brought back there.
    mac.delete(&id).unwrap();
    assert_eq!(mac.deleted_notes().unwrap()[0].title.as_deref(), Some("Trip"));
    mac.sync().unwrap();
    pi.sync();
    assert!(pi.store.get(&id).is_err());
    assert_eq!(mac.bring_back(&id).unwrap().data["body"], "Pack socks");
    assert!(mac.deleted_notes().unwrap().is_empty());
    assert!(mac.bring_back(&id).is_err(), "it isn't deleted");
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&id).unwrap().data["archived"], true);

    // Deleted on the device, and brought back on the Mac.
    pi.store.delete(&id, "test").unwrap();
    pi.sync();
    mac.sync().unwrap();
    assert!(mac.notes().unwrap().is_empty());
    mac.bring_back(&id).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.body(&id), "Pack socks");
}

#[test]
fn a_link_added_or_removed_on_the_mac_is_in_the_notes_list_on_the_device() {
    let dir = temp("links");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let other = pi.store.create("TextDocument", &obj(json!({"title": "Plan"})), "test").unwrap().id;
    let made = mac.create("TextDocument", &obj(json!({"title": "Trip", "body": "See "}))).unwrap();
    let link = format!("[the plan](doc:{other})");
    splice(&mac, (&made.id, "body"), "See ", (4, 0), &link).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&made.id).unwrap().data["links"], json!([{ "$link": other }]));
    assert_eq!(pi.store.links(&other).unwrap().1[0].id, made.id, "the plan shows a backlink");

    splice(&mac, (&made.id, "body"), &format!("See {link}"), (4, link.len()), "").unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&made.id).unwrap().data["links"], json!([]));
    assert!(pi.store.links(&other).unwrap().1.is_empty());
}

#[test]
fn a_splice_made_to_text_that_has_changed_since_does_nothing() {
    let dir = temp("stale");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let made = mac.create("TextDocument", &obj(json!({"title": "", "body": "one two"}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    pi.splice(&made.id, 0, 0, "zero ");
    pi.sync();
    mac.sync().unwrap();

    let stale = splice(&mac, (&made.id, "body"), "one two", (7, 0), " three").unwrap();
    assert!(!stale.applied);
    assert_eq!(stale.doc.data["body"], "zero one two");
    assert_eq!(mac_body(&mac), "zero one two");
    assert!(splice(&mac, (&made.id, "body"), "zero one two", (12, 0), " three").unwrap().applied);
    assert_eq!(mac_body(&mac), "zero one two three");
}

#[test]
fn an_app_from_before_notes_gets_the_notes_sent_earlier() {
    let dir = temp("upgrade");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["Todo", "TextDocument"]);
    let sync_json = dir.0.join("mac/sync.json");
    let note = obj(json!({"title": "Old note", "body": "from before"}));
    pi.store.create("TextDocument", &note, "test").unwrap();
    pi.store.create("Todo", &obj(json!({"title": "A to-do", "order": 1})), "test").unwrap();
    pi.sync();

    // The app from before notes, all caught up: its cursor is past the note, and its
    // file doesn't say which types it synced.
    std::fs::write(&sync_json, json!({"cursor": pi.cursor}).to_string()).unwrap();
    mac.sync().unwrap();
    assert_eq!(mac.notes().unwrap().len(), 1);
    assert_eq!(mac_body(&mac), "from before");
    assert_eq!(mac.docs().unwrap().len(), 1);

    // Now the file does, so the next round doesn't start again.
    let saved: Value = serde_json::from_slice(&std::fs::read(&sync_json).unwrap()).unwrap();
    assert_eq!(saved["types"], json!(TYPES.iter().chain(&["$files"]).collect::<Vec<_>>()));
    assert!(saved["cursor"].as_u64().unwrap() > 0);
    assert_eq!(mac.sync().unwrap().received, 0);
}

#[test]
fn a_note_whose_picture_is_on_another_device_can_be_edited() {
    let dir = temp("picture");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let hash = "ab".repeat(32);
    pi.store.add_blob(&hash, 9).unwrap();
    let body = format!("![A cat](blob:{hash})");
    let note = obj(json!({"title": "Cat", "body": body, "images": [{"$blob": hash}]}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();

    assert!(splice(&mac, (&id, "body"), &body, (0, 0), "Look: ").unwrap().applied);
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.body(&id), format!("Look: {body}"));
    assert_eq!(pi.store.get(&id).unwrap().data["images"], json!([{"$blob": hash}]));
}

#[test]
fn a_file_from_a_server_is_not_a_note() {
    let dir = temp("server-file");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let remote = json!({"server": "s1", "path": "/etc/hosts", "hash": "ab".repeat(32)});
    let file = obj(json!({"title": "hosts", "body": "127.0.0.1", "remote": remote}));
    let id = pi.store.create("TextDocument", &file, "test").unwrap().id;
    pi.sync();
    assert_eq!(mac.sync().unwrap().changed, 1);
    assert!(mac.notes().unwrap().is_empty());
    assert!(splice(&mac, (&id, "body"), "127.0.0.1", (0, 0), "x").is_err());
    assert!(mac.update(&id, &obj(json!({"tags": ["a"]}))).is_err());
}

#[test]
fn tags_changed_on_both_sides_while_apart_are_all_changed() {
    let dir = temp("tags");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let note = obj(json!({"title": "Trip", "body": "", "tags": ["home", "travel"]}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();

    mac.update(&id, &obj(json!({"tags": ["home", "travel", "lisbon"]}))).unwrap();
    pi.store.update(&id, &obj(json!({"tags": ["travel"]})), "test").unwrap();
    mac.sync().unwrap();
    pi.sync();
    mac.sync().unwrap();
    assert_eq!(pi.store.get(&id).unwrap().data["tags"], json!(["travel", "lisbon"]));
    assert_eq!(mac.notes().unwrap()[0].data["tags"], json!(["travel", "lisbon"]));
}

#[test]
fn a_notes_project_syncs_and_other_edits_leave_it() {
    let dir = temp("note-project");
    let server = BackupServer::start(dir.0.join("server"));
    // The device syncs no to-dos, so it has the link and not the project.
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let project = mac.create("Project", &obj(json!({"title": "Garden", "order": 1}))).unwrap().id;
    let id = mac.create("TextDocument", &obj(json!({"title": "Beds", "body": "", "tags": []}))).unwrap().id;
    mac.update(&id, &obj(json!({"project": {"$link": project}}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.store.get(&id).unwrap().data["project"], json!({"$link": project}));

    // As an app that doesn't know of projects changes a note: only what it means to.
    pi.store.update(&id, &obj(json!({"tags": ["spring"]})), "test").unwrap();
    assert!(splice(&mac, (&id, "body"), "", (0, 0), "Cedar").unwrap().applied);
    pi.sync();
    mac.sync().unwrap();
    pi.sync();
    for data in [&mac.notes().unwrap()[0].data, &pi.store.get(&id).unwrap().data] {
        assert_eq!(data["project"], json!({"$link": project}));
        assert_eq!((&data["tags"], &data["body"]), (&json!(["spring"]), &json!("Cedar")));
    }

    mac.update(&id, &obj(json!({"project": null}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert!(!pi.store.get(&id).unwrap().data.contains_key("project"));
    assert!(mac.update(&id, &obj(json!({"project": "Garden"}))).is_err(), "only a link");
}

#[test]
fn only_a_notes_title_and_body_are_edited_as_text() {
    let dir = temp("fields");
    let mac = open_mac(&dir, Box::new(MemorySecrets::default())).unwrap();
    let note = mac.create("TextDocument", &obj(json!({"title": "", "body": ""}))).unwrap().id;
    let todo = mac.create("Todo", &obj(json!({"title": "Milk", "order": 1}))).unwrap().id;
    assert!(splice(&mac, (&note, "format"), "", (0, 0), "x").is_err());
    assert!(splice(&mac, (&todo, "title"), "Milk", (0, 0), "x").is_err());
    assert!(splice(&mac, (&note, "body"), "", (1, 0), "x").is_err(), "past the end");
    // Setting a note's text whole isn't offered, nor what the Editor keeps with it.
    for patch in [json!({"body": "x"}), json!({"title": "x"}), json!({"tags": ["a"], "pins": {}})] {
        assert!(mac.update(&note, &obj(patch)).is_err());
    }
    assert!(mac.update(&note, &obj(json!({"format": "rtf"}))).is_err(), "not a format there is");
    let done = mac.update(&note, &obj(json!({"tags": ["a"], "format": "markdown"}))).unwrap();
    assert_eq!(done.data, obj(json!({"title": "", "body": "", "tags": ["a"], "format": "markdown"})));
    // Notes stay out of the to-dos.
    assert!(mac.docs().unwrap().iter().all(|d| d.doc_type == "Todo"));
}
