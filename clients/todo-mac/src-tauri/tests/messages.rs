//! Reading a made-up Messages database, with the tables and columns macOS 27 has that are
//! used. Nothing here touches the Mac's own.
#![cfg(target_os = "macos")]

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{TempDir, temp};
use rusqlite::{Connection, params};
use todo_mac::messages::{Error, Kind, Message, Messages, Seen, Window};

const TABLES: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT, service TEXT);
    CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, guid TEXT UNIQUE, style INTEGER, chat_identifier TEXT,
        service_name TEXT, display_name TEXT);
    CREATE TABLE message (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, text TEXT,
        attributedBody BLOB, handle_id INTEGER DEFAULT 0, service TEXT, error INTEGER DEFAULT 0, date INTEGER,
        is_read INTEGER DEFAULT 0,
        is_from_me INTEGER DEFAULT 0, item_type INTEGER DEFAULT 0, other_handle INTEGER DEFAULT 0,
        group_title TEXT, group_action_type INTEGER DEFAULT 0, associated_message_guid TEXT,
        associated_message_type INTEGER DEFAULT 0, associated_message_emoji TEXT, thread_originator_guid TEXT,
        date_edited INTEGER DEFAULT 0, date_retracted INTEGER DEFAULT 0, message_summary_info BLOB,
        destination_caller_id TEXT);
    CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY, filename TEXT, mime_type TEXT, transfer_name TEXT,
        total_bytes INTEGER);
    CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER, UNIQUE(chat_id, handle_id));
    CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER, message_date INTEGER DEFAULT 0,
        PRIMARY KEY (chat_id, message_id));
    CREATE INDEX chat_message_join_idx ON chat_message_join (chat_id, message_date, message_id);
    CREATE TABLE message_attachment_join (message_id INTEGER, attachment_id INTEGER);";

/// Handle 1 and chats 1 and 2 are Ada's, handle 2 is Ben, chat 3 a group of both, and
/// handle 3 and chat 4 the user's own number.
const PEOPLE: &str = "
    INSERT INTO handle VALUES (1, '+15550100001', 'iMessage'), (2, 'ben@example.com', 'iMessage'),
        (3, '+15550100009', 'iMessage');
    INSERT INTO chat VALUES (1, 'any;-;+15550100001', 45, '+15550100001', 'iMessage', ''),
        (2, 'SMS;-;+15550100001', 45, '+15550100001', 'SMS', NULL),
        (3, 'any;+;chat77', 43, 'chat77', 'iMessage', 'Climbing'),
        (4, 'any;-;+15550100009', 45, '+15550100009', 'iMessage', '');
    INSERT INTO chat_handle_join VALUES (1, 1), (2, 1), (3, 1), (3, 2), (4, 3);";

const ADA: &str = "+15550100001";
const GROUP: &str = "any;+;chat77";
const ME: &str = "+15550100009";
/// 2026-12-24, noon UTC, in ms.
const NOON: i64 = 1_798_113_600_000;
const ALL: Window = Window { since: 0, most: 100 };

struct Mac {
    db: Connection,
    path: PathBuf,
    _dir: TempDir,
}

fn mac() -> Mac {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let dir = temp(&format!("messages-{}", MADE.fetch_add(1, Ordering::Relaxed)));
    let path = dir.0.join("chat #1?.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(PEOPLE).unwrap();
    Mac { db, path, _dir: dir }
}

fn apple(ms: i64) -> i64 {
    (ms - 978_307_200_000) * 1_000_000
}

impl Mac {
    /// A message in `chat` from `handle` (0 is the user), `s` seconds after noon.
    fn say(&self, chat: i64, handle: i64, s: i64, id: &str, text: &str) {
        let date = apple(NOON + s * 1000);
        self.db
            .execute(
                "INSERT INTO message (guid, text, handle_id, is_from_me, date, destination_caller_id)
                 VALUES (?1, nullif(?2, ''), ?3, ?3 = 0, ?4, ?5)",
                params![id, text, handle, date, ME],
            )
            .unwrap();
        let row = self.db.last_insert_rowid();
        self.db.execute("INSERT INTO chat_message_join VALUES (?1, ?2, ?3)", [chat, row, date]).unwrap();
    }

    fn react(&self, chat: i64, handle: i64, s: i64, to: &str, kind: i64, emoji: Option<&str>) {
        let id = format!("r{s}");
        self.say(chat, handle, s, &id, "Loved “something”");
        self.set(&id, "associated_message_guid = ?2", format!("p:0/{to}"));
        self.set(&id, "associated_message_type = ?2", kind);
        self.set(&id, "associated_message_emoji = ?2", emoji);
    }

    fn set(&self, id: &str, what: &str, value: impl rusqlite::ToSql) {
        let done = self.db.execute(&format!("UPDATE message SET {what} WHERE guid = ?1"), params![id, value]);
        assert_eq!(done.unwrap(), 1);
    }

    fn read(&self, conversations: &[&str], window: Window) -> Vec<Message> {
        let ids: Vec<String> = conversations.iter().map(|c| c.to_string()).collect();
        Messages::open(&self.path).unwrap().read(&ids, window).unwrap()
    }
}

fn texts(messages: &[Message]) -> Vec<&str> {
    messages.iter().map(|m| m.text.as_str()).collect()
}

#[test]
fn conversations_are_listed_newest_first_and_a_person_once() {
    let mac = mac();
    mac.say(2, 1, 0, "a", "by SMS");
    mac.say(3, 2, 10, "b", "to the group");
    mac.say(1, 1, 20, "c", "by iMessage");
    let messages = Messages::open(&mac.path).unwrap();
    let all = messages.conversations(10).unwrap();
    let ids: Vec<_> = all.iter().map(|c| (c.id.as_str(), c.group, c.last)).collect();
    assert_eq!(ids, [(ADA, false, NOON + 20_000), (GROUP, true, NOON + 10_000)], "none without messages");
    assert_eq!((all[0].name.as_deref(), all[0].service.as_str()), (None, "iMessage"));
    assert_eq!(all[0].people, [ADA]);
    assert_eq!(all[1].name.as_deref(), Some("Climbing"));
    assert_eq!(all[1].people, [ADA, "ben@example.com"]);
    assert_eq!(messages.conversations(1).unwrap().len(), 1);
}

#[test]
fn only_the_chosen_conversations_are_read_oldest_first_and_recent() {
    let mac = mac();
    mac.say(2, 1, 0, "a", "one");
    mac.say(1, 0, 10, "b", "two");
    mac.say(1, 1, 20, "c", "three");
    mac.say(3, 2, 30, "d", "not chosen");
    let all = mac.read(&[ADA], ALL);
    assert_eq!(texts(&all), ["one", "two", "three"], "both of the person's chats");
    assert_eq!((all[0].from.as_deref(), all[0].mine, all[0].sent), (Some(ADA), false, NOON));
    assert_eq!((all[1].from.as_deref(), all[1].mine), (None, true));
    assert!(all.iter().all(|m| m.conversation == ADA && m.kind == Kind::Text));
    assert_eq!(texts(&mac.read(&[ADA], Window { since: NOON + 5000, most: 100 })), ["two", "three"]);
    assert_eq!(texts(&mac.read(&[ADA], Window { since: 0, most: 1 })), ["three"]);
    assert!(mac.read(&[], ALL).is_empty());
    assert!(mac.read(&["nobody"], ALL).is_empty());
}

#[test]
fn how_far_the_user_has_read_is_known() {
    let mac = mac();
    let until = |conversation: &str| {
        let messages = Messages::open(&mac.path).unwrap();
        messages.read_until(&[conversation.into()]).unwrap().get(conversation).copied()
    };
    mac.say(1, 1, 0, "a", "one");
    assert_eq!(until(ADA), None);
    mac.set("a", "is_read = ?2", 1);
    mac.say(1, 1, 10, "b", "two");
    mac.say(2, 1, 20, "c", "by SMS");
    assert_eq!(until(ADA), Some(NOON));
    mac.set("c", "is_read = ?2", 1);
    assert_eq!(until(ADA), Some(NOON + 20_000), "in either of the person's chats");
    mac.say(1, 0, 30, "d", "an answer");
    mac.say(1, 1, 40, "e", "not read yet");
    assert_eq!(until(ADA), Some(NOON + 30_000), "who answers has read");
    mac.say(3, 2, 50, "f", "in the group");
    assert_eq!(until(GROUP), None);
}

#[test]
fn a_text_to_oneself_is_there_once() {
    let mac = mac();
    for (s, text) in [(0, "milk"), (5, "milk"), (10, "eggs")] {
        mac.say(4, 0, s, &format!("sent{s}"), text);
        mac.say(4, 3, s, &format!("back{s}"), text);
    }
    mac.say(4, 0, 15, "sent15", "my verification code is 482913");
    mac.say(4, 3, 15, "back15", "my verification code is 482913");
    mac.say(4, 3, 20, "alone", "from another address of mine");
    let all = mac.read(&[ME], ALL);
    assert_eq!(
        texts(&all),
        ["milk", "milk", "eggs", "my verification code is 482913", "from another address of mine"]
    );
    assert!(all[..4].iter().all(|m| m.mine));
    assert_eq!(texts(&mac.read(&[ME], Window { since: 0, most: 2 })).len(), 2);

    // Two people who say the same thing at once both said it.
    mac.say(1, 0, 30, "x", "ok");
    mac.say(1, 1, 30, "y", "ok");
    assert_eq!(texts(&mac.read(&[ADA], ALL)), ["ok", "ok"]);
}

#[test]
fn reactions_go_with_their_message() {
    let mac = mac();
    mac.say(3, 0, 0, "a", "Saturday?");
    mac.react(3, 1, 1, "a", 2001, None);
    mac.react(3, 2, 2, "a", 2001, None);
    mac.react(3, 0, 3, "a", 2006, Some("🎉"));
    let seen = |mac: &Mac| -> Vec<(String, u32, bool)> {
        let all = mac.read(&[GROUP], ALL);
        assert_eq!(texts(&all), ["Saturday?"], "a reaction isn't a message");
        all[0].reactions.iter().map(|r| (r.emoji.clone(), r.count, r.mine)).collect()
    };
    assert_eq!(seen(&mac), [("🎉".into(), 1, true), ("👍".into(), 2, false)]);
    mac.react(3, 1, 4, "a", 3001, None);
    mac.react(3, 2, 5, "a", 2000, None);
    assert_eq!(seen(&mac), [("🎉".into(), 1, true), ("❤️".into(), 1, false)], "taken back, and changed");
    // The message is older than what's read, so its reactions have nowhere to go.
    assert!(mac.read(&[GROUP], Window { since: NOON + 500, most: 100 }).is_empty());
}

#[test]
fn what_isnt_plain_text_is_said_sensibly() {
    let mac = mac();
    mac.say(3, 1, 0, "archived", "");
    mac.set(
        "archived",
        "attributedBody = ?2",
        include_bytes!("../src/messages/short.typedstream").as_slice(),
    );
    mac.say(3, 1, 1, "edited", "now this");
    mac.set("edited", "date_edited = ?2", apple(NOON + 9000));
    mac.say(3, 1, 2, "unsent", "");
    mac.set("unsent", "date_edited = ?2", apple(NOON + 9000));
    let mut info = Vec::new();
    let parts = plist::Value::Array(vec![plist::Value::Integer(0.into())]);
    let info_dict = plist::Value::Dictionary([("rp".to_owned(), parts)].into_iter().collect());
    info_dict.to_writer_binary(&mut info).unwrap();
    mac.set("unsent", "message_summary_info = ?2", info);
    mac.say(3, 1, 3, "code", "Your verification code is 482913");
    mac.say(3, 1, 4, "photo", "\u{fffc}");
    mac.db
        .execute_batch(
            "INSERT INTO attachment VALUES (1, '~/Library/Messages/Attachments/a/b/IMG_1.HEIC', 'image/heic',
                 'IMG_1.HEIC', 1234);
             INSERT INTO message_attachment_join SELECT ROWID, 1 FROM message WHERE guid = 'photo';",
        )
        .unwrap();
    mac.say(3, 1, 5, "game", "");
    mac.say(3, 1, 6, "named", "");
    mac.set("named", "item_type = 2, group_title = ?2", "Bouldering");
    mac.say(3, 1, 7, "added", "");
    mac.set("added", "item_type = 1, other_handle = ?2", 2);
    mac.say(3, 1, 8, "unknown", "");
    mac.set("unknown", "item_type = ?2", 99);
    mac.say(3, 0, 9, "reply", "yes");
    mac.set("reply", "thread_originator_guid = ?2", "edited");
    mac.say(3, 0, 10, "failed", "no signal");
    mac.set("failed", "error = ?2", 22);

    let all = mac.read(&[GROUP], ALL);
    let said: Vec<_> = all.iter().map(|m| (m.id.as_str(), m.kind, m.text.as_str())).collect();
    assert_eq!(
        said,
        [
            ("archived", Kind::Text, "Hello from a made-up friend 👋"),
            ("edited", Kind::Text, "now this"),
            ("unsent", Kind::Unsent, ""),
            ("code", Kind::Code, ""),
            ("photo", Kind::Text, ""),
            ("game", Kind::Other, ""),
            ("named", Kind::Event, "named the group “Bouldering”"),
            ("added", Kind::Event, "added ben@example.com"),
            ("reply", Kind::Text, "yes"),
            ("failed", Kind::Text, "no signal"),
        ]
    );
    let by = |id: &str| all.iter().find(|m| m.id == id).unwrap();
    assert!(by("edited").edited && !by("unsent").edited);
    assert_eq!(by("reply").reply_to.as_deref(), Some("edited"));
    assert!(by("failed").failed && !by("reply").failed);
    let photo = &by("photo").attachments[0];
    assert_eq!(
        (photo.name.as_str(), photo.mime.as_deref(), photo.size),
        ("IMG_1.HEIC", Some("image/heic"), 1234)
    );
}

#[test]
fn changes_are_told_once() {
    let mac = mac();
    mac.say(1, 1, 0, "a", "one");
    mac.say(1, 1, 1, "b", "two");
    let mut seen = Seen::default();
    let mut round = |what: &str, chosen: &[&str]| {
        let changes = seen.changes(&mac.read(chosen, ALL));
        assert_eq!(seen.changes(&mac.read(chosen, ALL)), changes, "until they're passed on");
        seen.passed_on(&changes);
        // As it's kept between runs.
        seen = serde_json::from_str(&serde_json::to_string(&seen).unwrap()).unwrap();
        assert!(seen.changes(&mac.read(chosen, ALL)).is_empty(), "{what}");
        let ids = |v: Vec<String>| v.join(" ");
        (
            ids(changes.changed.iter().map(|m| m.id.clone()).collect()),
            ids(changes.gone.iter().map(|g| g.id.clone()).collect()),
        )
    };
    let is = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(round("the first time", &[ADA]), is("a b", ""));
    mac.say(1, 0, 2, "c", "three");
    assert_eq!(round("a new one", &[ADA]), is("c", ""));
    mac.set("a", "text = ?2, date_edited = 5", "one, edited");
    assert_eq!(round("an edit", &[ADA]), is("a", ""));
    mac.react(1, 1, 3, "c", 2000, None);
    assert_eq!(round("a reaction", &[ADA]), is("c", ""));
    mac.db.execute("DELETE FROM chat_message_join WHERE message_id = 2", []).unwrap();
    assert_eq!(round("a deletion", &[ADA]), is("", "b"));
    assert_eq!(round("no longer chosen", &[]), is("", "a c"));
}

#[test]
fn why_it_cant_be_read_is_told_apart() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("no-messages");
    let path = dir.0.join("chat.db");
    let why = || Messages::open(&path).err().unwrap();
    assert_eq!(why(), Error::Missing);
    std::fs::write(&path, "not a database, though it is long enough to be read as if it were one").unwrap();
    assert!(matches!(why(), Error::Failed(_)));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(why(), Error::Denied);
}

#[test]
fn it_reads_while_messages_writes_and_writes_nothing() {
    let mac = mac();
    mac.say(1, 1, 0, "a", "one");
    let messages = Messages::open(&mac.path).unwrap();
    let before = messages.version().unwrap();
    assert_eq!(messages.version().unwrap(), before);
    mac.say(1, 1, 1, "b", "two");
    assert_ne!(messages.version().unwrap(), before, "it's told of the change");
    assert_eq!(messages.read(&[ADA.into()], ALL).unwrap().len(), 2);
}

#[test]
fn an_older_database_without_newer_columns_is_read() {
    let mac = mac();
    mac.say(1, 1, 0, "a", "one");
    for column in
        ["is_read", "associated_message_emoji", "date_edited", "date_retracted", "message_summary_info"]
    {
        mac.db.execute_batch(&format!("ALTER TABLE message DROP COLUMN {column}")).unwrap();
    }
    assert_eq!(texts(&mac.read(&[ADA], ALL)), ["one"]);
}

/// As many as the real one had when this was written. `cargo test --release -- --ignored`.
#[test]
#[ignore = "takes a while"]
fn a_big_database_is_read_quickly() {
    let mac = mac();
    mac.db.execute_batch("BEGIN").unwrap();
    for i in 0..325_000 {
        mac.say(1 + i % 4, (i % 3).min(1), i, &format!("g{i}"), "a message of a usual length, more or less");
    }
    mac.db.execute_batch("COMMIT").unwrap();
    let messages = Messages::open(&mac.path).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(messages.conversations(100).unwrap().len(), 3);
    let listed = start.elapsed();
    let window = Window { since: NOON, most: 500 };
    assert_eq!(messages.read(&[ADA.into(), GROUP.into()], window).unwrap().len(), 1000);
    println!("listed in {listed:?}, 2 read in {:?}", start.elapsed() - listed);
}

mod sharing {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use todo_mac::messages::share::{Access, Change, Sharing, SharingStatus};

    fn open(mac: &Mac) -> Sharing {
        Sharing::open(Some(mac.path.clone()), &mac._dir.0)
    }

    fn shared(status: &SharingStatus) -> Vec<(&str, bool)> {
        status.conversations.iter().map(|c| (c.conversation.id.as_str(), c.shared)).collect()
    }

    #[test]
    fn nothing_is_read_or_shared_until_the_user_says_so() {
        let mac = mac();
        mac.say(1, 1, 0, "a", "one");
        mac.say(3, 2, 1, "b", "two");
        let sharing = open(&mac);
        let off = SharingStatus { on: false, access: Access::Unknown, conversations: Vec::new() };
        assert_eq!(sharing.status(), off);
        sharing.set(Change { on: Some(true), ..Change::default() }).unwrap();
        assert_eq!(sharing.status().access, Access::Allowed);
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, false)]);
        sharing.set(Change { share: vec![ADA.into()], ..Change::default() }).unwrap();
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, true)]);

        // As it was, the next time the app runs, and only the user can read it.
        assert_eq!(open(&mac).status(), sharing.status());
        let kept = std::fs::metadata(mac._dir.0.join("messages.json")).unwrap();
        assert_eq!(kept.permissions().mode() & 0o777, 0o600);

        // Turned off and on again, the choice stands.
        sharing.set(Change { on: Some(false), ..Change::default() }).unwrap();
        assert_eq!(sharing.status(), off);
        sharing.set(Change { on: Some(true), ..Change::default() }).unwrap();
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, true)]);
        sharing.set(Change { unshare: vec![ADA.into()], ..Change::default() }).unwrap();
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, false)]);
    }

    #[test]
    fn a_shared_conversation_is_listed_however_old() {
        let mac = mac();
        mac.say(1, 1, 0, "old", "long ago");
        for i in 0..250 {
            let chat = 100 + i;
            let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
            mac.db.execute(row, params![chat, format!("person {i}")]).unwrap();
            mac.say(chat, 1, 1 + i, &format!("m{i}"), "hello");
        }
        let sharing = open(&mac);
        sharing.set(Change { on: Some(true), ..Change::default() }).unwrap();
        assert_eq!(sharing.status().conversations.len(), 200);
        sharing.set(Change { share: vec![ADA.into()], ..Change::default() }).unwrap();
        let status = sharing.status();
        assert_eq!(status.conversations.len(), 201);
        assert_eq!(shared(&status).last(), Some(&(ADA, true)));
    }

    #[test]
    fn it_says_why_it_cant_read_them_and_notices_when_it_can() {
        let mac = mac();
        mac.say(1, 1, 0, "a", "one");
        let sharing = open(&mac);
        sharing.set(Change { on: Some(true), share: vec![ADA.into()], ..Change::default() }).unwrap();
        let mode = |m| std::fs::set_permissions(&mac.path, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        let status = sharing.status();
        assert_eq!((status.access, status.conversations.len()), (Access::Denied, 0));
        mode(0o600);
        assert_eq!(shared(&sharing.status()), [(ADA, true)], "the choice wasn't lost");
        let none = Sharing::open(None, &mac._dir.0);
        assert_eq!(none.status().access, Access::Missing);
    }

    #[test]
    fn there_is_a_limit_to_how_many() {
        let mac = mac();
        let sharing = open(&mac);
        let some = |n: std::ops::Range<usize>| n.map(|i| format!("c{i}")).collect();
        sharing.set(Change { share: some(0..100), ..Change::default() }).unwrap();
        assert!(
            sharing.set(Change { share: some(100..101), ..Change::default() }).unwrap_err().contains("100")
        );
        sharing.set(Change { share: some(100..101), unshare: some(0..1), ..Change::default() }).unwrap();
    }

    #[test]
    fn a_damaged_choice_shares_nothing() {
        let mac = mac();
        std::fs::write(mac._dir.0.join("messages.json"), "{\"on\": true, \"chosen\"").unwrap();
        assert!(!open(&mac).status().on);
    }
}
