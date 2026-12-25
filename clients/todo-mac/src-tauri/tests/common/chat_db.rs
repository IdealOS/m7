//! A made-up Messages database, with the tables and columns macOS 27 has that are used.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};
use todo_mac::messages::contacts::{Access, Contact, Contacts};
use todo_mac::messages::hand::{Hand, Permission, Trouble};
use todo_mac::messages::{Message, Messages, Window};

use crate::common::{TempDir, temp};

pub const TABLES: &str = "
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
pub const PEOPLE: &str = "
    INSERT INTO handle VALUES (1, '+15550100001', 'iMessage'), (2, 'ben@example.com', 'iMessage'),
        (3, '+15550100009', 'iMessage');
    INSERT INTO chat VALUES (1, 'any;-;+15550100001', 45, '+15550100001', 'iMessage', ''),
        (2, 'SMS;-;+15550100001', 45, '+15550100001', 'SMS', NULL),
        (3, 'any;+;chat77', 43, 'chat77', 'iMessage', 'Climbing'),
        (4, 'any;-;+15550100009', 45, '+15550100009', 'iMessage', '');
    INSERT INTO chat_handle_join VALUES (1, 1), (2, 1), (3, 1), (3, 2), (4, 3);";

pub const ADA: &str = "+15550100001";
pub const GROUP: &str = "any;+;chat77";
pub const ME: &str = "+15550100009";
/// 2026-12-24, noon UTC, in ms.
pub const NOON: i64 = 1_798_113_600_000;
pub const ALL: Window = Window { since: 0, most: 100 };

/// Made-up contacts, to change as the user would. Nobody has been asked at first.
#[derive(Clone, Default)]
pub struct Friends(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    access: Access,
    version: u64,
    all: Vec<Contact>,
    /// Reading them fails.
    fails: bool,
    /// How often they were read.
    reads: usize,
}

impl Friends {
    pub fn answer(&self, access: Access) {
        let mut state = self.0.lock().unwrap();
        state.access = access;
        state.version += 1;
    }

    /// Everyone there is now: their names, and a number or address each.
    pub fn are(&self, all: &[(&str, &str)]) {
        let mut state = self.0.lock().unwrap();
        state.version += 1;
        state.all = all
            .iter()
            .map(|(name, address)| {
                let (emails, phones) = [(*address).to_owned()].into_iter().partition(|a| a.contains('@'));
                Contact { name: (*name).into(), phones, emails, picture: None }
            })
            .collect();
    }

    /// The one called `name` has this picture now.
    pub fn picture(&self, name: &str, picture: Option<Vec<u8>>) {
        let mut state = self.0.lock().unwrap();
        state.version += 1;
        state.all.iter_mut().find(|c| c.name == name).unwrap().picture = picture;
    }

    pub fn fail(&self, yes: bool) {
        self.0.lock().unwrap().fails = yes;
    }

    pub fn reads(&self) -> usize {
        self.0.lock().unwrap().reads
    }
}

impl Contacts for Friends {
    fn access(&self) -> Access {
        self.0.lock().unwrap().access
    }

    /// The user says yes.
    fn ask(&self, done: Box<dyn Fn() + Send + Sync>) {
        self.answer(Access::Allowed);
        done();
    }

    fn version(&self) -> u64 {
        self.0.lock().unwrap().version
    }

    fn country(&self) -> String {
        "us".into()
    }

    fn all(&self) -> Result<Vec<Contact>, String> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.access, Access::Allowed, "read without leave");
        state.reads += 1;
        if state.fails { Err("not now".into()) } else { Ok(state.all.clone()) }
    }
}

/// A stand-in for the Messages app, which sends into the made-up database.
#[derive(Clone)]
pub struct Texter {
    path: PathBuf,
    state: Arc<Mutex<Texting>>,
}

#[derive(Default)]
struct Texting {
    /// The chats and texts it was asked to send.
    asked: Vec<(String, String)>,
    /// It says this, rather than that it went well.
    says: Option<Trouble>,
    /// What it's asked to send goes nowhere.
    loses: bool,
    /// It takes this long.
    slow: std::time::Duration,
    /// macOS asked the user this often.
    prompts: usize,
}

impl Texter {
    pub fn asked(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().asked.clone()
    }

    pub fn does(&self, says: Option<Trouble>, loses: bool) {
        let mut state = self.state.lock().unwrap();
        (state.says, state.loses) = (says, loses);
    }

    pub fn takes(&self, time: std::time::Duration) {
        self.state.lock().unwrap().slow = time;
    }

    pub fn prompts(&self) -> usize {
        self.state.lock().unwrap().prompts
    }
}

impl Hand for Texter {
    fn permission(&self, ask: bool) -> Permission {
        let mut state = self.state.lock().unwrap();
        state.prompts += usize::from(ask);
        if state.prompts > 0 { Permission::Allowed } else { Permission::Unasked }
    }

    fn send(&self, chat: &str, text: &str) -> Result<(), Trouble> {
        let mut state = self.state.lock().unwrap();
        state.asked.push((chat.into(), text.into()));
        let slow = state.slow;
        drop(state);
        std::thread::sleep(slow);
        let state = self.state.lock().unwrap();
        let db = Connection::open(&self.path).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let date = apple(now.as_millis() as i64);
        let id = format!("sent{}", state.asked.len());
        // What's lost leaves an empty row in no chat, as macOS 26 does.
        let said = if state.loses { "" } else { text };
        db.execute(
            "INSERT INTO message (guid, text, is_from_me, date) VALUES (?1, nullif(?2, ''), 1, ?3)",
            params![id, said, date],
        )
        .unwrap();
        if !state.loses {
            let row = db.last_insert_rowid();
            let into = "INSERT INTO chat_message_join SELECT ROWID, ?2, ?3 FROM chat WHERE guid = ?1";
            assert_eq!(db.execute(into, params![chat, row, date]).unwrap(), 1, "there's such a chat");
        }
        state.says.map_or(Ok(()), Err)
    }

    fn patience(&self) -> std::time::Duration {
        std::time::Duration::from_millis(500)
    }
}

pub struct Mac {
    pub db: Connection,
    pub path: PathBuf,
    pub friends: Friends,
    pub texter: Texter,
    pub dir: TempDir,
}

/// A picture `side` pixels wide and high, all of one shade, as a PNG.
pub fn picture(side: u32, shade: u8) -> Vec<u8> {
    let mut made = Vec::new();
    let mut to = png::Encoder::new(&mut made, side, side);
    to.set_color(png::ColorType::Grayscale);
    let mut to = to.write_header().unwrap();
    to.write_image_data(&vec![shade; (side * side) as usize]).unwrap();
    to.finish().unwrap();
    made
}

pub fn mac() -> Mac {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let dir = temp(&format!("messages-{}", MADE.fetch_add(1, Ordering::Relaxed)));
    let path = dir.0.join("chat #1?.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(PEOPLE).unwrap();
    let texter = Texter { path: path.clone(), state: Arc::default() };
    Mac { db, path, texter, friends: Friends::default(), dir }
}

pub fn apple(ms: i64) -> i64 {
    (ms - 978_307_200_000) * 1_000_000
}

impl Mac {
    /// A message in `chat` from `handle` (0 is the user), `s` seconds after noon.
    pub fn say(&self, chat: i64, handle: i64, s: i64, id: &str, text: &str) {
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

    pub fn react(&self, chat: i64, handle: i64, s: i64, to: &str, kind: i64, emoji: Option<&str>) {
        let id = format!("r{s}");
        self.say(chat, handle, s, &id, "Loved “something”");
        self.set(&id, "associated_message_guid = ?2", format!("p:0/{to}"));
        self.set(&id, "associated_message_type = ?2", kind);
        self.set(&id, "associated_message_emoji = ?2", emoji);
    }

    pub fn set(&self, id: &str, what: &str, value: impl rusqlite::ToSql) {
        let done = self.db.execute(&format!("UPDATE message SET {what} WHERE guid = ?1"), params![id, value]);
        assert_eq!(done.unwrap(), 1);
    }

    pub fn read(&self, conversations: &[&str], window: Window) -> Vec<Message> {
        let ids: Vec<String> = conversations.iter().map(|c| c.to_string()).collect();
        Messages::open(&self.path).unwrap().read(&ids, window).unwrap()
    }
}
