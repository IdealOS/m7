//! Reading the Mac's Messages database (#1337), which holds iMessage and SMS alike.
//!
//! macOS keeps it in `chat.db`, and lets an app read it only if the user gives it Full
//! Disk Access. Nothing here writes to it, or to the index SQLite keeps beside it.
//!
//! Apple doesn't document the database, and it gains columns now and then, so columns
//! that aren't in every version are asked for only if they're there.
//!
//! - A person has a chat for each service. They're one [`Conversation`] here.
//! - A text the user sends to themself is there twice, as sent and as received. It's
//!   given once, as sent.
//! - A reaction is a row of its own that names a message. It's given with the message.
//! - An edit, an unsending or a deletion changes or removes the row that's there. So what's
//!   new isn't found by a row's number: a conversation's recent messages are read whole, and
//!   compared with what was seen before ([`Seen`]).
//! - What looks like a one-time login code is left out: that there was one is all that's
//!   said ([`Kind::Code`]).

pub mod text;

mod seen;
pub mod share;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;

pub use seen::{Changes, Gone, Seen};

/// The most time between the two rows of a text to oneself.
const TWIN_MS: i64 = 60_000;
/// 2001-01-01, which the database counts from, in ms since the Unix epoch.
const EPOCH_2001_MS: i64 = 978_307_200_000;
/// What a chat's `style` is if it's a group's.
const GROUP: i64 = 43;

/// Why the database can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// macOS doesn't let this app: the user must give it Full Disk Access.
    Denied,
    /// This Mac has no Messages database.
    Missing,
    /// Anything else, for the log. It says nothing of what's in the messages.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Denied => f.write_str("macOS doesn't let this app read your messages"),
            Error::Missing => f.write_str("there are no messages on this Mac"),
            Error::Failed(why) => write!(f, "couldn't read your messages: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Failed(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where macOS keeps the database.
pub fn default_path() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join("Library/Messages/chat.db"))
}

/// A person or a group the user writes with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Conversation {
    /// The person's number or address, or the group's id. It stays the same.
    pub id: String,
    /// What the group is called, if it's been given a name.
    pub name: Option<String>,
    pub group: bool,
    /// The numbers and addresses of the others in it.
    pub people: Vec<String>,
    /// `iMessage`, `SMS` or `RCS`: what it used last.
    pub service: String,
    /// When its last message was sent, in ms since the Unix epoch.
    pub last: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    /// Something happened to the group. `text` says what.
    Event,
    /// It was unsent.
    Unsent,
    /// It looks like a one-time login code, so it's left out.
    Code,
    /// Nothing here can show it: a game's move, say, or an edited message whose text
    /// wasn't found.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// The user is one of them.
    pub mine: bool,
}

/// A file sent with a message. Only what it's called is read, not the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attachment {
    pub name: String,
    /// Its MIME type, if that's known.
    pub mime: Option<String>,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    pub id: String,
    /// Its [`Conversation::id`].
    pub conversation: String,
    pub kind: Kind,
    /// The user sent it.
    pub mine: bool,
    /// Whose it is, if it isn't the user's: a number or an address.
    pub from: Option<String>,
    /// In ms since the Unix epoch.
    pub sent: i64,
    pub text: String,
    pub edited: bool,
    /// The user's, and it couldn't be sent.
    pub failed: bool,
    /// The id of the message it answers.
    pub reply_to: Option<String>,
    pub reactions: Vec<Reaction>,
    pub attachments: Vec<Attachment>,
}

/// Which messages of a conversation to read.
#[derive(Debug, Clone, Copy)]
pub struct Window {
    /// Those sent since then, in ms since the Unix epoch.
    pub since: i64,
    /// The newest so many of them.
    pub most: usize,
}

/// The open database.
pub struct Messages {
    db: Connection,
    /// The columns its `message` and `chat` tables have.
    columns: HashSet<String>,
}

/// A row of `message` that is one, rather than a reaction to one.
struct Raw {
    message: Message,
    /// The number or address of the user's that it was sent from or to.
    own: Option<String>,
}

impl Messages {
    /// Open the database at `path`, only to read.
    pub fn open(path: &Path) -> Result<Messages> {
        // SQLite's own error doesn't say why it couldn't open a file.
        std::fs::File::open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => Error::Denied,
            std::io::ErrorKind::NotFound => Error::Missing,
            _ => Error::Failed(e.to_string()),
        })?;
        let uri = format!("file:{}?mode=ro&readonly_shm=1", in_uri(path));
        let flags =
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(uri, flags)?;
        db.busy_timeout(Duration::from_secs(2))?;
        let mut columns = HashSet::new();
        for table in ["message", "chat"] {
            let mut st = db.prepare("SELECT name FROM pragma_table_info(?1)")?;
            for name in st.query_map([table], |r| r.get::<_, String>(0))? {
                columns.insert(format!("{table}.{}", name?));
            }
        }
        if !columns.contains("message.guid") || !columns.contains("chat.guid") {
            return Err(Error::Failed("it isn't a Messages database".into()));
        }
        Ok(Messages { db, columns })
    }

    /// A number that changes whenever another program has written to the database.
    pub fn version(&self) -> Result<i64> {
        Ok(self.db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    /// `message`'s column `name`, or null if this version of the database hasn't got it.
    fn column(&self, name: &str) -> String {
        match self.columns.contains(&format!("message.{name}")) {
            true => format!("m.{name}"),
            false => "NULL".into(),
        }
    }

    /// The `most` conversations with the newest messages, newest first.
    pub fn conversations(&self, most: usize) -> Result<Vec<Conversation>> {
        let mut people: HashMap<i64, Vec<String>> = HashMap::new();
        let mut st = self.db.prepare(
            "SELECT j.chat_id, h.id FROM chat_handle_join j JOIN handle h ON h.ROWID = j.handle_id
             ORDER BY j.chat_id, h.id",
        )?;
        for row in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (chat, person) = row?;
            people.entry(chat).or_default().push(person);
        }
        let mut st = self.db.prepare(
            "SELECT c.ROWID, c.guid, c.chat_identifier, c.style, c.display_name, c.service_name, l.last
             FROM (SELECT chat_id, max(message_date) AS last FROM chat_message_join GROUP BY chat_id) l
             JOIN chat c ON c.ROWID = l.chat_id ORDER BY l.last DESC, c.ROWID DESC",
        )?;
        let mut rows = st.query([])?;
        let mut all: Vec<Conversation> = Vec::new();
        let mut had = HashSet::new();
        while let Some(r) = rows.next()?
            && all.len() < most
        {
            let group = r.get::<_, Option<i64>>(3)? == Some(GROUP);
            let id = conversation_id(group, r.get(1)?, r.get(2)?);
            // A person's other chats: the newest came first, and speaks for them.
            if !had.insert(id.clone()) {
                continue;
            }
            let mut people = people.remove(&r.get(0)?).unwrap_or_default();
            people.dedup();
            all.push(Conversation {
                id,
                name: r.get::<_, Option<String>>(4)?.filter(|n| !n.trim().is_empty()),
                group,
                people,
                service: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                last: unix_ms(r.get(6)?),
            });
        }
        Ok(all)
    }

    /// The messages in `window` of each of `conversations`, oldest first.
    pub fn read(&self, conversations: &[String], window: Window) -> Result<Vec<Message>> {
        let mut all = Vec::new();
        for (id, chats) in self.chats(conversations)? {
            all.extend(self.read_one(&id, &chats, window)?);
        }
        Ok(all)
    }

    /// Up to when the user has read each of `conversations`, in ms since the Unix epoch: the
    /// newest message they opened, on any of their devices, or sent. Those with neither
    /// aren't there.
    pub fn read_until(&self, conversations: &[String]) -> Result<BTreeMap<String, i64>> {
        // Newest first, so it seldom has to look far.
        let mut st = self.db.prepare(&format!(
            "SELECT j.message_date FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id
             WHERE j.chat_id = ?1 AND (m.is_from_me = 1 OR {} = 1)
             ORDER BY j.message_date DESC LIMIT 1",
            self.column("is_read"),
        ))?;
        let mut all = BTreeMap::new();
        for (id, chats) in self.chats(conversations)? {
            for chat in chats {
                if let Some(ns) = st.query_row([chat], |r| r.get(0)).optional()? {
                    let until = all.entry(id.clone()).or_insert(0);
                    *until = unix_ms(ns).max(*until);
                }
            }
        }
        Ok(all)
    }

    /// The rows of `chat` that each of `conversations` is made of.
    fn chats(&self, conversations: &[String]) -> Result<BTreeMap<String, Vec<i64>>> {
        let wanted: HashSet<&str> = conversations.iter().map(String::as_str).collect();
        let mut chats: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut st = self.db.prepare("SELECT ROWID, guid, chat_identifier, style FROM chat")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let group = r.get::<_, Option<i64>>(3)? == Some(GROUP);
            let id = conversation_id(group, r.get(1)?, r.get(2)?);
            if wanted.contains(id.as_str()) {
                chats.entry(id).or_default().push(r.get(0)?);
            }
        }
        Ok(chats)
    }

    fn read_one(&self, conversation: &str, chats: &[i64], window: Window) -> Result<Vec<Message>> {
        let mut raws = Vec::new();
        for &chat in chats {
            // Twice as many, as a text to oneself is there twice.
            raws.extend(self.raws(conversation, chat, window.since, window.most.saturating_mul(2))?);
        }
        raws.sort_by(|a, b| (a.message.sent, &a.message.id).cmp(&(b.message.sent, &b.message.id)));
        let mut messages = without_twins(conversation, raws);
        messages.drain(..messages.len().saturating_sub(window.most));

        let Some(oldest) = messages.first().map(|m| m.sent) else { return Ok(messages) };
        let mut reactions = HashMap::new();
        for &chat in chats {
            self.reactions(chat, oldest, &mut reactions)?;
        }
        let mut attached = self.db.prepare_cached(
            "SELECT a.transfer_name, a.filename, a.mime_type, a.total_bytes FROM attachment a
             JOIN message_attachment_join j ON j.attachment_id = a.ROWID
             JOIN message m ON m.ROWID = j.message_id WHERE m.guid = ?1 ORDER BY a.ROWID",
        )?;
        for m in &mut messages {
            if m.kind == Kind::Unsent || m.kind == Kind::Event {
                continue;
            }
            m.attachments = attached
                .query_map([&m.id], |r| {
                    let path: Option<String> = r.get(1)?;
                    let name = r.get::<_, Option<String>>(0)?.or(path).unwrap_or_default();
                    Ok(Attachment {
                        name: name.rsplit('/').next().unwrap_or_default().to_owned(),
                        mime: r.get(2)?,
                        size: r.get::<_, Option<i64>>(3)?.unwrap_or(0).max(0) as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            if m.kind == Kind::Other && !m.attachments.is_empty() {
                m.kind = Kind::Text;
            }
            if let Some(by) = reactions.remove(&m.id) {
                m.reactions = summed(by);
            }
        }
        Ok(messages)
    }

    /// The newest `most` rows of `chat` sent since `since`.
    fn raws(&self, conversation: &str, chat: i64, since: i64, most: usize) -> Result<Vec<Raw>> {
        let columns = [
            "guid",
            "text",
            "attributedBody",
            "is_from_me",
            "date",
            "error",
            "item_type",
            "group_action_type",
            "group_title",
            "date_edited",
            "date_retracted",
            "message_summary_info",
            "thread_originator_guid",
            "destination_caller_id",
        ];
        let columns = columns.map(|c| self.column(c)).join(", ");
        let mut st = self.db.prepare_cached(&format!(
            "SELECT {columns}, h.id, o.id
             FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id
             LEFT JOIN handle h ON h.ROWID = m.handle_id
             LEFT JOIN handle o ON o.ROWID = {}
             WHERE j.chat_id = ?1 AND j.message_date >= ?2 AND NOT ({})
             ORDER BY j.message_date DESC, m.ROWID DESC LIMIT ?3",
            self.column("other_handle"),
            self.is_reaction(),
        ))?;
        let mut rows = st.query(params![chat, apple_ns(since), i64::try_from(most).unwrap_or(i64::MAX)])?;
        let mut raws = Vec::new();
        while let Some(r) = rows.next()? {
            let number = |i: usize| r.get::<_, Option<i64>>(i).map(Option::unwrap_or_default);
            let mine = number(3)? != 0;
            let from = r.get::<_, Option<String>>(14)?.filter(|_| !mine);
            let plain = r.get::<_, Option<String>>(1)?.filter(|t| !t.is_empty());
            let body = plain.or_else(|| text::from_archive(r.get_ref(2).ok()?.as_blob().ok()?));
            // Where a file or a link's preview goes.
            let body = body.unwrap_or_default().replace(['\u{fffc}', '\u{fffd}'], "").trim().to_owned();
            let edited = number(9)? != 0;
            let unsent = body.is_empty()
                && (number(10)? != 0 || r.get_ref(11)?.as_blob().is_ok_and(text::has_unsent_parts));
            let event = match number(6)? {
                0 => None,
                item => Some(event(item, number(7)?, r.get(8)?, r.get(15)?)),
            };
            let (kind, text) = match event {
                Some(None) => continue,
                Some(Some(what)) => (Kind::Event, what),
                None if unsent => (Kind::Unsent, String::new()),
                None if body.is_empty() => (Kind::Other, String::new()),
                None if !mine && text::is_login_code(&body) => (Kind::Code, String::new()),
                None => (Kind::Text, body),
            };
            let message = Message {
                id: r.get(0)?,
                conversation: conversation.to_owned(),
                kind,
                mine,
                from,
                sent: unix_ms(number(4)?),
                text,
                edited: edited && !unsent,
                failed: mine && number(5)? != 0,
                reply_to: r.get::<_, Option<String>>(12)?.filter(|id| !id.is_empty()),
                reactions: Vec::new(),
                attachments: Vec::new(),
            };
            raws.push(Raw { message, own: r.get(13)? });
        }
        Ok(raws)
    }

    fn is_reaction(&self) -> String {
        format!("ifnull({}, 0) BETWEEN 2000 AND 3999", self.column("associated_message_type"))
    }

    /// Add to `all` who reacted to what in `chat` since `since`: by message, then by person
    /// (none is the user), who has one reaction to a message at a time.
    fn reactions(&self, chat: i64, since: i64, all: &mut HashMap<String, By>) -> Result<()> {
        let mut st = self.db.prepare_cached(&format!(
            "SELECT m.associated_message_guid, {}, {}, m.is_from_me, h.id
             FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id
             LEFT JOIN handle h ON h.ROWID = m.handle_id
             WHERE j.chat_id = ?1 AND j.message_date >= ?2 AND {}
             ORDER BY j.message_date, m.ROWID",
            self.column("associated_message_type"),
            self.column("associated_message_emoji"),
            self.is_reaction(),
        ))?;
        let mut rows = st.query(params![chat, apple_ns(since)])?;
        while let Some(r) = rows.next()? {
            let Some(to) = r.get::<_, Option<String>>(0)? else { continue };
            // `p:0/ID` for a part of a message, `bp:ID` for a link's preview.
            let id = to.rsplit(['/', ':']).next().unwrap_or_default().to_owned();
            let mine = r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0;
            let who = if mine { None } else { Some(r.get::<_, Option<String>>(4)?.unwrap_or_default()) };
            let kind: i64 = r.get(1)?;
            let by = all.entry(id).or_default();
            if kind >= 3000 {
                by.remove(&who);
                continue;
            }
            let emoji = match kind {
                2000 => "❤️".into(),
                2001 => "👍".into(),
                2002 => "👎".into(),
                2003 => "😂".into(),
                2004 => "‼️".into(),
                2005 => "❓".into(),
                2006 => r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                // A sticker, which is a file.
                _ => String::new(),
            };
            if emoji.is_empty() {
                by.remove(&who);
            } else {
                by.insert(who, emoji);
            }
        }
        Ok(())
    }
}

/// Who reacted, with what.
type By = BTreeMap<Option<String>, String>;

fn summed(by: By) -> Vec<Reaction> {
    let mut all: Vec<Reaction> = Vec::new();
    for (who, emoji) in by {
        let mine = who.is_none();
        match all.iter_mut().find(|r| r.emoji == emoji) {
            Some(r) => {
                r.count += 1;
                r.mine |= mine;
            }
            None => all.push(Reaction { emoji, count: 1, mine }),
        }
    }
    all
}

/// The messages of `raws`, which are in order, less the received half of each text the user
/// sent to themself. Two people may well say the same thing at once, so only in a
/// conversation with one of the user's own addresses.
fn without_twins(conversation: &str, raws: Vec<Raw>) -> Vec<Message> {
    let own = raws.iter().any(|r| r.own.as_deref() == Some(conversation));
    let sent: Vec<(i64, String)> = match own {
        true => {
            raws.iter().map(|r| &r.message).filter(|m| m.mine).map(|m| (m.sent, m.text.clone())).collect()
        }
        false => Vec::new(),
    };
    let twin = |m: &Message| {
        let same = |(at, text): &(i64, String)| {
            (at - m.sent).abs() <= TWIN_MS && (*text == m.text || m.kind == Kind::Code)
        };
        !m.mine && m.kind != Kind::Event && sent.iter().any(same)
    };
    raws.into_iter().map(|r| r.message).filter(|m| !twin(m)).collect()
}

/// What happened to a group, if there's a way to say it here.
fn event(item: i64, action: i64, title: Option<String>, who: Option<String>) -> Option<String> {
    let who = who.unwrap_or_else(|| "someone".into());
    match (item, action) {
        (1, 0) => Some(format!("added {who}")),
        (1, 1) => Some(format!("removed {who}")),
        (2, _) => Some(match title.filter(|t| !t.is_empty()) {
            Some(title) => format!("named the group “{title}”"),
            None => "took away the group's name".into(),
        }),
        (3, 0) => Some("left the group".into()),
        (3, 1) => Some("changed the group's picture".into()),
        (3, 2) => Some("took away the group's picture".into()),
        _ => None,
    }
}

/// See [`Conversation::id`].
fn conversation_id(group: bool, guid: String, identifier: Option<String>) -> String {
    match identifier {
        Some(person) if !group && !person.is_empty() => person,
        _ => guid,
    }
}

/// `date` as the database has it: in ns since 2001, or in seconds in old ones.
fn unix_ms(date: i64) -> i64 {
    match date {
        0 => 0,
        d if d.abs() > 1_000_000_000_000 => d / 1_000_000 + EPOCH_2001_MS,
        d => d * 1000 + EPOCH_2001_MS,
    }
}

fn apple_ns(unix_ms: i64) -> i64 {
    unix_ms.saturating_sub(EPOCH_2001_MS).max(0).saturating_mul(1_000_000)
}

/// `path` with what means something in a URI escaped.
fn in_uri(path: &Path) -> String {
    path.to_string_lossy().replace('%', "%25").replace('?', "%3f").replace('#', "%23")
}
