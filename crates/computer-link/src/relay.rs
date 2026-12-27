//! What computersd, which holds the connection to a Mac, asks chatd-imessage, which
//! keeps the Mac's messages, over the bus. They're methods of its `chat-imessage` service that it
//! takes from computersd alone.

use serde::{Deserialize, Serialize};

use crate::messages::{Change, Outcome};

/// | method          | params      | result |
/// |-----------------|-------------|--------|
/// | `relay_allowed` | [`Allowed`] | null: the messages of all other computers are gone |
/// | `relay_open`    | [`Open`]    | [`Opened`]: batches can come from it |
/// | `relay_batch`   | [`Batch`]   | null: it's in the database (`not_open` without a `relay_open` first) |
/// | `relay_sends`   | [`Sends`]   | a stream of [`Send`]: what the computer is to send, from the first that has no outcome |
/// | `relay_sent`    | [`Sent`]    | null: it's known what came of it |
pub mod method {
    pub const ALLOWED: &str = "relay_allowed";
    pub const OPEN: &str = "relay_open";
    pub const BATCH: &str = "relay_batch";
    pub const SENDS: &str = "relay_sends";
    pub const SENT: &str = "relay_sent";
}

/// The service hasn't opened this computer, or was started again since.
pub const NOT_OPEN: &str = "not_open";

/// The computers whose messages may be here, by key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Allowed {
    pub computers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// Its key.
    pub computer: String,
    pub name: String,
    /// It sends messages too.
    #[serde(default)]
    pub sends: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    /// For [`crate::messages::Reply::Ready`].
    pub store: String,
}

/// A [`crate::messages::Request::Batch`] from `computer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub computer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Vec<String>>,
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sends {
    pub computer: String,
}

/// A [`crate::messages::Reply::Send`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Send {
    pub id: String,
    pub conversation: String,
    pub text: String,
}

/// A [`crate::messages::Request::Sent`] from `computer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub computer: String,
    pub id: String,
    pub outcome: Outcome,
}
