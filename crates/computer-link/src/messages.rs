//! What a Mac says to show its messages on this device (#1335): the conversations the
//! user chose, and with the user's leave there, to send what's written on this one. It's a connection of its own, so that a long batch
//! can't hold up the mouse. Its first request is [`crate::Request::Messages`], and from
//! there on both ends speak [`Request`] and [`Reply`].
//!
//! ```text
//! Mac                                device
//! Messages { version }         ->    Waiting, until the user allows it there
//!                              <-    Ready { store }
//! Batch { 1, shared, changes } ->
//!                              <-    Stored { 1 }, once they're in the database
//! ```
//!
//! The Mac keeps track of what it has passed on to which [`Reply::Ready`]'s `store`, and
//! sends what has changed since. A device that starts afresh has another `store`, and is
//! sent everything. Each change says how a thing is now, so one that's sent again does no
//! harm: a batch that wasn't answered is sent again on the next connection.
//!
//! What the user no longer shares goes from the device: each connection's first batch
//! lists every conversation that's shared, and the device forgets the others.
//!
//! If the Mac's first request says it `sends`, the device may hand it messages to send:
//!
//! ```text
//!                              <-    Send { id, conversation, text }, at any time once it's Ready
//! Sent { id, outcome }         ->
//! ```
//!
//! Nobody may get a message twice. So the Mac notes an `id` for good before it sends that,
//! and never sends it again: it only says again what came of it. The device hands over what
//! has no outcome yet on each connection, with the same `id`. Only the user's own
//! "Try again", once they were told that it wasn't sent or may not have been, gives a message
//! another.
//!
//! If a device's [`Reply::Ready`] says it takes `photos`, the Mac also passes on a small
//! picture of those its contacts have one of ([`Change::Photo`]). An older device would
//! refuse a batch with one.
//!
//! The device takes nothing here for granted: it cuts what's too long, and refuses what
//! makes no sense.

use serde::{Deserialize, Serialize};

use crate::{MAX_FRAME, TAG};

/// What [`crate::Request::Messages`] says. A device that doesn't know a Mac's version
/// answers [`Reply::Unsupported`].
pub const VERSION: u32 = 1;
/// The reason of a [`Reply::Ended`] when the user turned messages off on the device, or took
/// back what the Mac may do. What it was sent has gone from there.
pub const OFF: &str = "Turned off there";

/// The most conversations that can be shared.
pub const MAX_SHARED: usize = 100;
/// How far back a conversation's messages are passed on.
pub const DAYS: i64 = 30;
/// The most messages of a conversation, the newest, that are passed on.
pub const MAX_MESSAGES: usize = 500;
/// The most bytes of a message's text. The rest is cut, and [`Message::cut`] says so.
pub const MAX_TEXT: usize = 8 * 1024;
/// The most bytes of an id, an address or a name.
pub const MAX_ID: usize = 256;
/// The most people of a conversation that are named.
pub const MAX_PEOPLE: usize = 50;
/// The most different reactions to a message, and the most files with one.
pub const MAX_REACTIONS: usize = 20;
pub const MAX_FILES: usize = 32;
/// The most bytes of someone's picture.
pub const MAX_PHOTO: usize = 12 * 1024;

/// The most bytes of changes in one batch, which leaves room in the frame for the list of
/// what's shared.
const MAX_BATCH: usize = 32 * 1024 - TAG;
const _: () = assert!(MAX_BATCH + MAX_SHARED * MAX_ID + 1024 < MAX_FRAME);

/// What the Mac says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Request {
    /// Keep these. Answered by [`Reply::Stored`]; one batch at a time.
    Batch {
        number: u64,
        /// The id of every conversation that's shared: with a connection's first batch,
        /// and whenever that changes. The others are forgotten.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shared: Option<Vec<String>>,
        /// In order. A conversation comes before its messages.
        #[serde(default)]
        changes: Vec<Change>,
    },
    /// What came of a [`Reply::Send`]. There's no answer: until the device knows, it hands the
    /// message over again on the next connection.
    Sent { id: String, outcome: Outcome },
    /// Still here. Answered by [`Reply::Pong`].
    Ping,
}

/// What the device says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Reply {
    /// The user must allow this computer's messages first, in Settings there.
    Waiting,
    /// Batches can come. `store` says which database they go to.
    Ready {
        store: String,
        /// They can have a [`Change::Photo`].
        #[serde(default)]
        photos: bool,
    },
    /// The device knows no such version, only up to this one.
    Unsupported { version: u32 },
    /// Batch `number` is in the database.
    Stored { number: u64 },
    /// Send this to a conversation that's shared, as the user wrote it: at most [`MAX_TEXT`]
    /// bytes. Only a Mac that [`sends`](crate::Request::Messages) is asked to.
    Send { id: String, conversation: String, text: String },
    /// It takes no more: it was turned off there, or it failed.
    Ended { reason: String },
    /// To [`Request::Ping`].
    Pong,
}

/// What came of a message that was to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Outcome {
    /// It's in the Mac's own messages, as the [`Message::id`] `message`.
    Sent { message: String },
    /// It surely wasn't sent. `reason` is for the user, as is the next.
    Failed { reason: String },
    /// It may have been.
    Unsure { reason: String },
}

/// How something is now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Change {
    Conversation(Conversation),
    Message(Message),
    /// These messages of a conversation aren't passed on any more: they were deleted, or
    /// they're too old.
    Gone {
        conversation: String,
        messages: Vec<String>,
    },
    /// What someone in a conversation looks like. It comes after the conversation.
    Photo {
        conversation: String,
        /// Their [`Person::address`].
        address: String,
        /// A JPEG in Base64, or none any more.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jpeg: Option<String>,
    },
}

/// Someone else in a conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// A phone number or an email address.
    pub address: String,
    /// What the Mac's contacts call them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A person or a group the user writes with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// It stays the same.
    pub id: String,
    /// What a group is called, if it has a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub group: bool,
    #[serde(default)]
    pub people: Vec<Person>,
    /// `iMessage`, `SMS` or `RCS`: what it used last.
    pub service: String,
    /// The user has read what was sent up to then, on the Mac or a phone. In ms since the
    /// Unix epoch, as all times here.
    #[serde(default)]
    pub read: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Text,
    /// Something happened to the group. `text` says what.
    Event,
    /// It was unsent.
    Unsent,
    /// It looks like a one-time login code, so it's left out.
    Code,
    /// Nothing can show it here.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// The user is one of them.
    #[serde(default)]
    pub mine: bool,
}

/// A file sent with a message: what it's called, not what's in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// It stays the same.
    pub id: String,
    /// Its [`Conversation::id`].
    pub conversation: String,
    #[serde(default)]
    pub kind: Kind,
    /// The user sent it.
    #[serde(default)]
    pub mine: bool,
    /// Whose it is, if it isn't the user's: a [`Person::address`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub sent: i64,
    #[serde(default)]
    pub text: String,
    /// The text was longer than [`MAX_TEXT`].
    #[serde(default)]
    pub cut: bool,
    #[serde(default)]
    pub edited: bool,
    /// The user's, and it couldn't be sent.
    #[serde(default)]
    pub failed: bool,
    /// The id of the message it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
}

/// `text` cut to `most` bytes, between characters.
pub fn cut(text: &mut String, most: usize) -> bool {
    let long = text.len() > most;
    if long {
        text.truncate(text.floor_char_boundary(most));
    }
    long
}

impl Change {
    /// Keep it within the limits above. Both ends do: the Mac so that it fits a batch, the
    /// device because it can't know that the Mac did.
    pub fn bound(&mut self) {
        let name = |s: &mut String| {
            cut(s, MAX_ID);
        };
        match self {
            Change::Conversation(c) => {
                name(&mut c.id);
                name(&mut c.service);
                c.name.as_mut().map(name);
                c.people.truncate(MAX_PEOPLE);
                for p in &mut c.people {
                    name(&mut p.address);
                    p.name.as_mut().map(name);
                }
            }
            Change::Message(m) => {
                name(&mut m.id);
                name(&mut m.conversation);
                m.from.as_mut().map(name);
                m.reply_to.as_mut().map(name);
                m.cut |= cut(&mut m.text, MAX_TEXT);
                m.reactions.truncate(MAX_REACTIONS);
                for r in &mut m.reactions {
                    cut(&mut r.emoji, 64);
                }
                m.files.truncate(MAX_FILES);
                for f in &mut m.files {
                    name(&mut f.name);
                    f.mime.as_mut().map(name);
                }
            }
            Change::Gone { conversation, messages } => {
                name(conversation);
                messages.truncate(MAX_MESSAGES);
                messages.iter_mut().for_each(name);
            }
            Change::Photo { conversation, address, jpeg } => {
                name(conversation);
                name(address);
                jpeg.take_if(|j| j.len() > MAX_PHOTO.div_ceil(3) * 4);
            }
        }
    }
}

/// `changes`, in order, in as many batches as they need for each to fit a frame.
pub fn batches(changes: Vec<Change>) -> Vec<Vec<Change>> {
    let mut all: Vec<Vec<Change>> = Vec::new();
    let mut room = 0;
    for change in changes.into_iter().flat_map(split_gone) {
        let (change, size) = fitted(change);
        if size > room {
            all.push(Vec::new());
            room = MAX_BATCH;
        }
        room = room.saturating_sub(size);
        all.last_mut().expect("one was just added").push(change);
    }
    all
}

/// Few enough ids at a time for each part to fit a batch.
fn split_gone(change: Change) -> Vec<Change> {
    match change {
        Change::Gone { conversation, messages } => messages
            .chunks(50)
            .map(|m| Change::Gone { conversation: conversation.clone(), messages: m.to_vec() })
            .collect(),
        other => vec![other],
    }
}

/// `change` within the limits, and its size as JSON, comma included.
fn fitted(mut change: Change) -> (Change, usize) {
    let size = |c: &Change| serde_json::to_vec(c).map_or(0, |v| v.len()) + 1;
    change.bound();
    let mut now = size(&change);
    // Escaped, a character can take six times the room it does in the text, and a name too.
    while now > MAX_BATCH {
        match &mut change {
            Change::Message(m) if !m.text.is_empty() => {
                let half = m.text.len() / 2;
                m.cut |= cut(&mut m.text, half);
            }
            Change::Message(m) => {
                m.files.pop();
                m.reactions.pop();
            }
            Change::Conversation(c) => {
                c.people.pop();
            }
            Change::Gone { messages, .. } => {
                messages.pop();
            }
            // Within the limits it always fits.
            Change::Photo { jpeg, .. } => *jpeg = None,
        }
        now = size(&change);
    }
    (change, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Handshake, Identity};

    fn text(id: usize, text: String) -> Change {
        Change::Message(Message {
            id: format!("m{id}"),
            conversation: "c".into(),
            sent: 1,
            text,
            ..Message::default()
        })
    }

    #[test]
    fn batches_fit_a_frame_and_keep_their_order() {
        let mut changes = vec![Change::Conversation(Conversation { id: "c".into(), ..Default::default() })];
        changes.extend((0..200).map(|n| text(n, "é".repeat(n * 40))));
        // The worst a message can be: every byte of it escaped.
        let nul = || "\0".repeat(MAX_ID);
        changes.push(Change::Message(Message {
            id: "worst".into(),
            text: "\0".repeat(1 << 20),
            files: vec![File { name: nul(), mime: Some(nul()), size: 1 }; 100],
            reactions: vec![Reaction { emoji: nul(), count: 1, mine: false }; 100],
            ..Message::default()
        }));
        let person = Person { address: nul(), name: Some(nul()) };
        changes.push(Change::Conversation(Conversation { people: vec![person; 100], ..Default::default() }));
        let photo = |bytes: usize| Change::Photo {
            conversation: nul(),
            address: nul(),
            jpeg: Some("A".repeat(bytes.div_ceil(3) * 4)),
        };
        changes.push(photo(MAX_PHOTO));
        changes.push(photo(MAX_PHOTO + 3));
        let old = (0..2000).map(|n| format!("old{n}")).collect::<Vec<_>>();
        changes.push(Change::Gone { conversation: "c".into(), messages: old.clone() });

        let all = batches(changes);
        let (mut mac, mut pi) = {
            let mut a = Handshake::lend(&Identity::generate(), &[1; 32], "Mac");
            let mut b = Handshake::accept(&Identity::generate(), &[1; 32], "Pi");
            b.read(&a.write().unwrap()).unwrap();
            a.read(&b.write().unwrap()).unwrap();
            b.read(&a.write().unwrap()).unwrap();
            (a.finish().unwrap().0, b.finish().unwrap().0)
        };
        let shared = vec!["x".repeat(MAX_ID); MAX_SHARED];
        let mut back = Vec::new();
        for (n, changes) in all.into_iter().enumerate() {
            let batch = Request::Batch { number: n as u64, shared: Some(shared.clone()), changes };
            let frame = mac.seal(&batch).expect("it fits");
            assert_eq!(pi.open::<Request>(&frame).unwrap(), batch);
            let Request::Batch { changes, .. } = batch else { unreachable!() };
            back.extend(changes);
        }
        assert!(matches!(&back[0], Change::Conversation(c) if c.id == "c"));
        for (n, c) in back[1..201].iter().enumerate() {
            let Change::Message(m) = c else { panic!("{c:?}") };
            assert_eq!((m.id.as_str(), m.cut), (format!("m{n}").as_str(), n * 80 > MAX_TEXT));
            assert_eq!(m.text.len(), (n * 80).min(MAX_TEXT));
        }
        let Change::Message(worst) = &back[201] else { panic!() };
        assert!(worst.cut && worst.id == "worst");
        let photos = back.iter().filter_map(|c| match c {
            Change::Photo { jpeg, .. } => Some(jpeg.is_some()),
            _ => None,
        });
        assert_eq!(photos.collect::<Vec<_>>(), [true, false], "one that's too big is left out");
        let gone = back.iter().filter_map(|c| match c {
            Change::Gone { messages, .. } => Some(messages.clone()),
            _ => None,
        });
        assert_eq!(gone.flatten().collect::<Vec<_>>(), old);
        assert!(batches(Vec::new()).is_empty());
    }

    #[test]
    fn they_read_as_the_docs_say() {
        let batch = Request::Batch {
            number: 1,
            shared: Some(vec!["c".into()]),
            changes: vec![text(1, "hi".into()), Change::Gone { conversation: "c".into(), messages: vec![] }],
        };
        let v = serde_json::to_value(&batch).unwrap();
        assert_eq!((&v["type"], &v["changes"][0]["type"]), (&"batch".into(), &"message".into()));
        let sent = Request::Sent { id: "a".into(), outcome: Outcome::Sent { message: "m".into() } };
        let v = serde_json::to_value(&sent).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "sent", "id": "a", "outcome": {"type": "sent", "message": "m"}})
        );
        // A Mac from before it could send doesn't say, nor does what it says trouble an old device.
        let old: crate::Request = serde_json::from_str(r#"{"type":"messages","version":1}"#).unwrap();
        assert_eq!(old, crate::Request::Messages { version: 1, sends: false });
        // A device from before there were photos doesn't say.
        let old: Reply = serde_json::from_str(r#"{"type":"ready","store":"s"}"#).unwrap();
        assert_eq!(old, Reply::Ready { store: "s".into(), photos: false });
        // What a later version leaves out or adds is no trouble.
        let short = r#"{"type":"message","id":"a","conversation":"c","sent":5,"later":true}"#;
        let Change::Message(m) = serde_json::from_str(short).unwrap() else { panic!() };
        assert_eq!((m.kind, m.sent, m.text.as_str()), (Kind::Text, 5, ""));
    }
}
