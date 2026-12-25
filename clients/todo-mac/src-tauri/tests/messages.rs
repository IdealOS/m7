//! Reading a made-up Messages database, with the tables and columns macOS 27 has that are
//! used. Nothing here touches the Mac's own.
#![cfg(target_os = "macos")]

#[path = "common/chat_db.rs"]
mod chat_db;
mod common;

use chat_db::*;
use common::temp;
use rusqlite::params;
use todo_mac::messages::{Conversation, Error, Kind, Message, Messages, Window};

fn texts(messages: &[Message]) -> Vec<&str> {
    messages.iter().map(|m| m.text.as_str()).collect()
}

fn addresses(c: &Conversation) -> Vec<&str> {
    c.people.iter().map(|p| p.address.as_str()).collect()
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
    assert_eq!(addresses(&all[0]), [ADA]);
    assert_eq!(all[1].name.as_deref(), Some("Climbing"));
    assert_eq!(addresses(&all[1]), [ADA, "ben@example.com"]);
    assert_eq!(messages.conversations(1).unwrap().len(), 1);
}

#[test]
fn a_conversation_is_by_what_its_newest_message_was_sent_by() {
    let mac = mac();
    let service = || Messages::open(&mac.path).unwrap().conversations(10).unwrap()[0].service.clone();
    mac.say(1, 1, 0, "a", "one");
    assert_eq!(service(), "iMessage", "what the chat says, if no message does");
    mac.set("a", "service = ?2", "RCS");
    assert_eq!(service(), "RCS");
    mac.say(1, 0, 10, "b", "two");
    mac.set("b", "service = ?2", "SMS");
    assert_eq!(service(), "SMS", "in the same chat, which still says iMessage");
    mac.say(1, 0, 20, "c", "it doesn't say");
    assert_eq!(service(), "SMS");
    mac.say(1, 1, 30, "d", "three");
    mac.set("d", "service = ?2", "iMessage");
    assert_eq!(service(), "iMessage");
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
    let photo = &by("photo").files[0];
    assert_eq!(
        (photo.name.as_str(), photo.mime.as_deref(), photo.size),
        ("IMG_1.HEIC", Some("image/heic"), 1234)
    );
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

/// How long it takes to read all that can be shared: 100 conversations, 200 messages each.
#[test]
#[ignore = "a measurement"]
fn reading_a_hundred_conversations() {
    let mac = mac();
    mac.db.execute_batch("CREATE INDEX message_guid ON message (guid); BEGIN").unwrap();
    for chat in 100..400 {
        let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
        mac.db.execute(row, params![chat, format!("person {chat}")]).unwrap();
        for m in 0..if chat < 200 { 200 } else { 1000 } {
            mac.say(
                chat,
                m % 2,
                m - if chat < 200 { 0 } else { 5_000_000 },
                &format!("{chat}-{m}"),
                "a message of a usual length",
            );
        }
    }
    mac.db.execute_batch("COMMIT").unwrap();
    let messages = Messages::open(&mac.path).unwrap();
    let ids: Vec<String> = (100..200).map(|c| format!("person {c}")).collect();
    for _ in 0..3 {
        let start = std::time::Instant::now();
        assert_eq!(messages.conversations(usize::MAX).unwrap().len(), 300);
        let listed = start.elapsed();
        messages.read_until(&ids).unwrap();
        let until = start.elapsed();
        assert_eq!(messages.read(&ids, Window { since: NOON, most: 500 }).unwrap().len(), 20_000);
        println!("listed in {listed:?}, read until {:?}, read {:?}", until - listed, start.elapsed() - until);
    }
}

mod sharing {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use todo_mac::messages::contacts;
    use todo_mac::messages::share::{Access, Change, Sharing, SharingStatus};

    fn open(mac: &Mac) -> Sharing {
        Sharing::open(Some(mac.path.clone()), Box::new(mac.friends.clone()), &mac.dir.0)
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
        let off = SharingStatus {
            on: false,
            all: false,
            over: false,
            access: Access::Unknown,
            contacts: contacts::Access::Unasked,
            device: None,
            replies: false,
            conversations: Vec::new(),
        };
        assert_eq!(sharing.status(), off);
        sharing.set(Change { on: Some(true), ..Change::default() }).unwrap();
        assert_eq!(sharing.status().access, Access::Allowed);
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, false)]);
        sharing.set(Change { share: vec![ADA.into()], ..Change::default() }).unwrap();
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, true)]);

        // As it was, the next time the app runs, and only the user can read it.
        assert_eq!(open(&mac).status(), sharing.status());
        let kept = std::fs::metadata(mac.dir.0.join("messages.json")).unwrap();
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
    fn people_go_by_their_names_once_the_user_allows_it() {
        let mac = mac();
        mac.say(1, 1, 0, "a", "one");
        mac.say(3, 2, 1, "b", "two");
        mac.friends.are(&[("Ada Example", "(555) 010-0001"), ("Ben", "BEN@example.com")]);
        let sharing = open(&mac);
        let named = |sharing: &Sharing| {
            let status = sharing.status();
            let all = status.conversations.iter().flat_map(|c| c.conversation.people.clone());
            (status.contacts, all.filter_map(|p| p.name).collect::<Vec<_>>())
        };
        // Not even asked while messages are off.
        sharing.ask_for_names(Box::new(|| panic!("it's off")));
        sharing.set(Change { on: Some(true), ..Change::default() }).unwrap();
        assert_eq!(named(&sharing), (contacts::Access::Unasked, vec![]));
        mac.friends.answer(contacts::Access::Refused);
        assert_eq!(named(&sharing), (contacts::Access::Refused, vec![]));
        assert_eq!((sharing.status().conversations.len(), mac.friends.reads()), (2, 0));

        sharing.ask_for_names(Box::new(|| {}));
        let both = vec!["Ada Example".to_owned(), "Ben".into(), "Ada Example".into()];
        assert_eq!(named(&sharing), (contacts::Access::Allowed, both));
        let names = sharing.names();
        assert_eq!(mac.friends.reads(), 1, "they're read once");
        mac.friends.are(&[("Ada Example", "555 010 0001"), ("Ben", "ben@example.com")]);
        assert!(std::sync::Arc::ptr_eq(&names, &sharing.names()), "nobody's name changed");
        mac.friends.are(&[("Ada Lovely", "555 010 0001")]);
        assert_eq!(named(&sharing).1, ["Ada Lovely", "Ada Lovely"]);

        // They can't be read for once: it goes by what it had, and tries again.
        mac.friends.fail(true);
        mac.friends.are(&[("Ada Later", "555 010 0001")]);
        assert_eq!(named(&sharing).1, ["Ada Lovely", "Ada Lovely"]);
        mac.friends.fail(false);
        std::thread::sleep(std::time::Duration::from_millis(10_100));
        assert_eq!(named(&sharing).1, ["Ada Later", "Ada Later"]);

        // Taken back, the names go.
        mac.friends.answer(contacts::Access::Refused);
        assert_eq!(named(&sharing), (contacts::Access::Refused, vec![]));
        // None of it was written down.
        for file in std::fs::read_dir(&mac.dir.0).unwrap() {
            let kept = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!kept.windows(3).any(|w| w == b"Ada"));
        }
    }

    /// How many seconds after [`NOON`] it is.
    fn now() -> i64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        now.as_secs() as i64 - NOON / 1000
    }

    /// Conversations `ids`, each with one message, the last the newest: an hour ago.
    fn conversations(mac: &Mac, ids: std::ops::Range<i64>) {
        let (t, end) = (now() - 3600, ids.end);
        for i in ids {
            let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
            mac.db.execute(row, params![100 + i, format!("c{i}")]).unwrap();
            mac.say(100 + i, 1, t + i - end, &format!("m{i}"), "hello");
        }
    }

    /// What's passed on, and whether there are more.
    fn passed_on(sharing: &Sharing) -> (std::collections::BTreeSet<String>, bool) {
        sharing.shared(&sharing.messages().unwrap().conversations(usize::MAX).unwrap())
    }

    #[test]
    fn all_are_shared_but_the_old_and_those_left_out() {
        let mac = mac();
        let day = 24 * 3600;
        mac.say(1, 1, now() - 40 * day, "a", "long ago");
        mac.say(3, 2, now() - day, "b", "yesterday");
        // As it was kept before there was such a switch.
        let before = format!("{{\"on\":true,\"chosen\":[\"{ADA}\"],\"device\":null}}");
        std::fs::write(mac.dir.0.join("messages.json"), before).unwrap();
        let sharing = open(&mac);
        assert!(!sharing.status().all);
        assert_eq!(shared(&sharing.status()), [(GROUP, false), (ADA, true)]);
        let set = |c: Change| sharing.set(c).unwrap();
        set(Change { all: Some(true), ..Change::default() });
        assert_eq!(shared(&sharing.status()), [(GROUP, true), (ADA, false)]);

        conversations(&mac, 0..2);
        assert_eq!(shared(&sharing.status()), [("c1", true), ("c0", true), (GROUP, true), (ADA, false)]);
        set(Change { unshare: vec!["c1".into(), GROUP.into()], ..Change::default() });
        set(Change { share: vec![GROUP.into()], ..Change::default() });
        let status = sharing.status();
        assert_eq!(shared(&status), [("c1", false), ("c0", true), (GROUP, true), (ADA, false)]);
        assert_eq!(
            status.conversations.iter().map(|c| c.except).collect::<Vec<_>>(),
            [true, false, false, false]
        );
        mac.say(101, 1, now(), "c", "again");
        mac.say(1, 1, now(), "d", "back again");
        for sharing in [&sharing, &open(&mac)] {
            let (ids, over) = passed_on(sharing);
            assert_eq!(
                (ids.iter().map(String::as_str).collect::<Vec<_>>(), over),
                (vec![ADA, GROUP, "c0"], false)
            );
        }

        // Off again, it's the ones chosen before.
        set(Change { all: Some(false), ..Change::default() });
        assert_eq!(passed_on(&sharing), ([ADA.to_owned()].into(), false));
        set(Change { on: Some(false), all: Some(true), ..Change::default() });
        assert_eq!(passed_on(&sharing), Default::default());
    }

    #[test]
    fn at_most_a_hundred_are_shared_and_they_dont_come_and_go() {
        let mac = mac();
        conversations(&mac, 0..100);
        let sharing = open(&mac);
        sharing.set(Change { on: Some(true), all: Some(true), ..Change::default() }).unwrap();
        assert_eq!((passed_on(&sharing).0.len(), passed_on(&sharing).1), (100, false));
        // Another takes the place of the oldest.
        conversations(&mac, 100..101);
        let (first, over) = passed_on(&sharing);
        assert_eq!(
            (first.len(), over, first.contains("c0"), first.contains("c100")),
            (100, true, false, true)
        );
        assert!(sharing.status().over);
        // Its last message deleted, c1 is now older than c0, but stays.
        mac.db
            .execute(
                "UPDATE chat_message_join SET message_date = ?1 WHERE chat_id = 101",
                [apple(NOON + (now() - 7200) * 1000)],
            )
            .unwrap();
        assert_eq!(passed_on(&sharing).0, first);
        // Something new in c0 does bring it in.
        mac.say(100, 1, now(), "new", "hello");
        let (then, _) = passed_on(&sharing);
        assert_eq!((then.len(), then.contains("c0"), then.contains("c1")), (100, true, false));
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
        let none = Sharing::open(None, Box::new(mac.friends.clone()), &mac.dir.0);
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
        std::fs::write(mac.dir.0.join("messages.json"), "{\"on\": true, \"chosen\"").unwrap();
        assert!(!open(&mac).status().on);
    }
}

#[test]
fn a_message_that_was_sent_is_found_among_the_new_rows() {
    let mac = mac();
    let open = || Messages::open(&mac.path).unwrap();
    assert_eq!(open().newest_row().unwrap(), 0);
    mac.say(1, 0, 0, "old", "hi");
    mac.say(2, 1, 10, "b", "by SMS");
    assert_eq!(open().newest_chat(ADA).unwrap().as_deref(), Some("SMS;-;+15550100001"));
    assert_eq!(open().newest_chat(GROUP).unwrap().as_deref(), Some(GROUP));
    assert_eq!(open().newest_chat("nobody").unwrap(), None);
    let after = open().newest_row().unwrap();
    let found = |text: &str| open().sent_after(after, ADA, text).unwrap();
    assert!(found("hi").is_empty(), "it's from before");
    mac.say(1, 1, 20, "hers", "hi");
    mac.say(3, 0, 21, "elsewhere", "hi");
    mac.react(1, 0, 22, "hers", 2001, None);
    assert!(found("hi").is_empty() && found("Loved “something”").is_empty());
    mac.say(1, 0, 23, "x", "hi");
    mac.say(2, 0, 24, "y", "hi");
    assert_eq!(found(" hi\n"), ["x", "y"], "in either of the person's chats");
    // An accent as a character of its own, and a line's end as scripts write it.
    mac.say(1, 0, 25, "z", "cafe\u{301}\rnow");
    assert_eq!(found("café\nnow"), ["z"]);
    mac.say(1, 0, 26, "archived", "");
    let archive = include_bytes!("../src/messages/short.typedstream").as_slice();
    mac.set("archived", "attributedBody = ?2", archive);
    let read = mac.read(&[ADA], ALL);
    let text = &read.iter().find(|m| m.id == "archived").unwrap().text;
    assert_eq!(found(text), ["archived"]);
}
