//! What the engine asks of the network, in the service's own words, so the engine can
//! be tried without one. [`crate::matrix`] answers with matrix-rust-sdk.

/// Why a change didn't reach the network.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The server said no, and will again: tell the user.
    Refused(String),
    /// It couldn't be reached, or asked to wait: try again later.
    Later(String),
}

pub type Done<T> = Result<T, Fail>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Person {
    pub id: String,
    pub name: String,
}

/// A room the user is in.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub name: String,
    /// `direct` or `group`.
    pub kind: &'static str,
    /// The space it's in: its id and name.
    pub space: Option<(String, String)>,
    /// Some of the others in it.
    pub members: Vec<Person>,
    pub member_count: u64,
    pub encrypted: bool,
    pub muted: bool,
    /// The user may not write in it.
    pub read_only: bool,
}

/// What's known of a room.
#[derive(Debug, Clone, PartialEq)]
pub enum Known {
    In(Box<Room>),
    /// The user left it, or was made to.
    Left,
    /// Nothing yet, or it isn't one to show (a space, an invitation).
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reaction {
    pub emoji: String,
    pub count: u64,
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Attachment {
    pub name: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
}

/// A message as it stands: edited, reacted to, deleted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Msg {
    pub id: String,
    /// `text`, `emote`, `notice` or `system`.
    pub kind: &'static str,
    pub sender: Person,
    pub mine: bool,
    pub text: String,
    /// The formatted body, as the sender wrote it: untrusted.
    pub html: Option<String>,
    pub sent: i64,
    pub reply_to: Option<String>,
    pub thread: Option<String>,
    pub reactions: Vec<Reaction>,
    pub attachments: Vec<Attachment>,
    pub mentions_me: bool,
    pub edited: Option<i64>,
    pub redacted: bool,
    /// The id this device sent it with, if it did.
    pub txn: Option<String>,
}

/// A room's newest messages, oldest first, and how far the user has read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub messages: Vec<Msg>,
    /// The newest message read on any of the user's devices, and when it was read.
    pub read: Option<(String, i64)>,
}

/// The network, as one signed-in account.
#[allow(async_fn_in_trait)]
pub trait Net {
    async fn room(&self, room: &str) -> Done<Known>;
    /// The room's newest messages: `at_least` that many if it has them, and back to
    /// `back_to` if that's given and isn't too far.
    async fn page(&self, room: &str, at_least: usize, back_to: Option<&str>) -> Done<Page>;
    /// Send `text`; the new message's id. The same `txn` twice sends once.
    async fn send(&self, room: &str, text: &str, reply_to: Option<&str>, txn: &str) -> Done<String>;
    async fn edit(&self, room: &str, id: &str, text: &str) -> Done<()>;
    async fn redact(&self, room: &str, id: &str) -> Done<()>;
    /// Put the user's reaction `emoji` on a message, or take it off.
    async fn react(&self, room: &str, id: &str, emoji: &str, on: bool) -> Done<()>;
    /// The user has read up to message `id`.
    async fn read(&self, room: &str, id: &str) -> Done<()>;
    async fn mute(&self, room: &str, on: bool) -> Done<()>;
}
