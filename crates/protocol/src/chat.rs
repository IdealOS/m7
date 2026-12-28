//! Chat: a chat service keeps chat accounts in sync as documents.
//!
//! Every chat service (`chatd-imessage`, `chatd-dummy`, `chatd-matrix`) implements the same
//! interface, and the Chat app is built against it rather than any one of them.
//! The whole of it is written up in `docs/chat-service.md`; in short:
//!
//! - **Documents** are the interface. A `ChatAccount` per signed-in account
//!   (what the service is doing: `syncing`, `error`, `signedOut`), a
//!   `Conversation` per room summed up for lists (`lastMessage`, `unread`,
//!   `mentions`), and a `Message` per message, each linking to its
//!   conversation. Apps read them with live queries.
//! - **Acting** is changing documents, as with Mail. Send: create a `Message`
//!   with `outbox: true`, `conversation`, `text`, `sent` (now) and a `txnId`;
//!   the service sends it, fills `remoteId` and `sent`, and clears `outbox`. A
//!   send the network refuses gets `sendError` (clear it to try again, or
//!   delete the message). React, edit and delete: change a message's
//!   `reactions`, `text` or `redacted` and set `pending: true`. Read and mute:
//!   change a conversation's `readUpTo` or `muted` and set `pending: true`. The
//!   service tells the network and clears `pending`; a change the network
//!   refuses is put back, with `syncError` saying why.
//! - **Presence and typing** are for now, not for keeping: the `presence`
//!   stream carries them, and `typing` says the user is typing.
//! - **Everything else** here is for tools and Settings: signing in and out,
//!   a sync now, and the status.
//!
//! Several chat services run at once, each for one network, and each claims a name of
//! its own: [`SERVICE_PREFIX`] and its kind (`ChatAccount.service`). Chat content is
//! untrusted input: services bound every field with the limits below, and
//! nothing renders a message's HTML except as a `simplehtml` tree.

use serde::{Deserialize, Serialize};

/// What every chat service's name starts with: the rest is its kind, which is the
/// `service` of its `ChatAccount`s and `Conversation`s.
pub const SERVICE_PREFIX: &str = "chat-";
/// The name chatd-imessage claims.
pub const IMESSAGE_SERVICE: &str = "chat-imessage";
/// The name chatd-dummy claims.
pub const DUMMY_SERVICE: &str = "chat-dummy";
/// The name chatd-matrix claims.
pub const MATRIX_SERVICE: &str = "chat-matrix";

/// The document types a chat service keeps. They're what people wrote to the user, and
/// their network has them too: no backup or restore point holds them, they can't be
/// synced to other devices, and dbd erases deleted ones for good after a week.
pub const TYPES: [&str; 3] = ["ChatAccount", "Conversation", "Message"];

/// Largest `Message.text`, in bytes; longer ones are cut and marked `truncated`.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// Largest `Message.formatted` tree, in bytes of JSON; a bigger one is left out.
pub const MAX_FORMATTED_BYTES: usize = 64 * 1024;
/// Most members a `Conversation` lists (`memberCount` says how many in all).
pub const MAX_MEMBERS: usize = 50;
/// Most different reactions a `Message` keeps.
pub const MAX_REACTIONS: usize = 20;
/// Most attachments a `Message` keeps.
pub const MAX_ATTACHMENTS: usize = 32;
/// Longest `Conversation.lastMessage.text`, in characters.
pub const SNIPPET_CHARS: usize = 200;

/// A chat service's methods.
///
/// | method     | params              | result |
/// |------------|---------------------|--------|
/// | `status`   | none                | [`ChatStatus`] |
/// | `watch`    | none                | streamed [`ChatStatus`]es: now, then each change |
/// | `sign_in`  | [`SignInParams`]    | [`ChatStatus`]: signed in, and a sync started (`refused`, `unavailable`, `needs_password`); streamed, [`SignInEvent`]s on the way |
/// | `sign_out` | [`AccountParams`]   | null: the sign-in is forgotten (`not_found` if there's no such account) |
/// | `verify`   | [`AccountParams`]   | streamed [`VerifyEvent`]s until this device is verified from another of the user's (`refused`, `unavailable`, `not_found`) |
/// | `verify_answer` | [`VerifyAnswerParams`] | null: the other device was told (`not_found` if nothing is being compared) |
/// | `recover`  | [`RecoverParams`]   | null: this device is verified (`refused`: a wrong key) |
/// | `sync`     | none                | null: a sync has started (`not_signed_in`) |
/// | `presence` | none                | streamed [`PresenceEvent`]s, as they happen (none ends it) |
/// | `typing`   | [`TypingParams`]    | null: the network was told (`not_found`, `not_signed_in`) |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const SIGN_IN: &str = "sign_in";
    pub const SIGN_OUT: &str = "sign_out";
    pub const VERIFY: &str = "verify";
    pub const VERIFY_ANSWER: &str = "verify_answer";
    pub const RECOVER: &str = "recover";
    pub const SYNC: &str = "sync";
    pub const PRESENCE: &str = "presence";
    pub const TYPING: &str = "typing";
}

/// A chat service's error codes, beside the bus's own (`bad_request`).
pub mod code {
    /// No account is signed in (see `sign_in`).
    pub const NOT_SIGNED_IN: &str = "not_signed_in";
    /// No such account or conversation.
    pub const NOT_FOUND: &str = "not_found";
    /// The network said no: a wrong user or password, or a change it won't take.
    pub const REFUSED: &str = "refused";
    /// The network couldn't be reached.
    pub const UNAVAILABLE: &str = "unavailable";
    /// The server only takes a user name and a password: ask for them, and sign in again.
    pub const NEEDS_PASSWORD: &str = "needs_password";
}

/// What a chat service is doing with an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatState"))]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Its sign-in was forgotten or refused.
    SignedOut,
    Syncing,
    /// Up to date, following the network.
    Idle,
    /// The last sync failed; `message` says why. It tries again later.
    Error,
}

/// One account's status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatAccountStatus"))]
pub struct AccountStatus {
    /// The `ChatAccount` document's id.
    pub account: String,
    /// The account's own id on its network.
    pub user: String,
    pub state: State,
    /// What went wrong, in the `error` state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// When the last sync finished, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<i64>,
    /// Whether the user has shown that this device is theirs, on a network with encrypted
    /// conversations. Without it, older messages in those may not be readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

/// How an account is added to a service, and signed in to again: what Settings asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatSignInWith"))]
#[serde(rename_all = "snake_case")]
pub enum SignInWith {
    /// Nothing here: it's done in the Companion app on a Mac.
    Companion,
    /// A user name.
    User,
    /// A server. It then has the user approve this device in a browser
    /// ([`SignInEvent::Approve`]), or only takes a password (`needs_password`).
    Server,
}

/// Result of `status`, and each part of `watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChatStatus {
    /// Which kind of service this is (`ChatAccount.service`): `dummy`, `matrix`, ...
    pub service: String,
    pub sign_in: SignInWith,
    pub accounts: Vec<AccountStatus>,
}

/// Params of `sign_in`. What each service needs differs: the dummy service
/// takes any user, a Matrix one a homeserver (`server`), and a user and a password if
/// that's all the server takes.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatSignInParams"))]
pub struct SignInParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Empty if the server asks for it itself.
    #[serde(default)]
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

impl std::fmt::Debug for SignInParams {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("SignInParams")
            .field("server", &self.server)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// One part of a streamed `sign_in`. Its result comes last; dropping the stream gives up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatSignInEvent"))]
#[serde(rename_all = "snake_case")]
pub enum SignInEvent {
    /// The user is to open `url` in a browser, on any computer, and approve this device
    /// there, where the same code is shown or asked for.
    Approve { url: String, code: String },
}

/// Params of `sign_out`: the `ChatAccount` document's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatAccountParams"))]
pub struct AccountParams {
    pub account: String,
}

/// One of the emoji two devices show, to see that they're talking to each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatVerifyEmoji"))]
pub struct VerifyEmoji {
    pub symbol: String,
    /// What it's called, in English.
    pub name: String,
}

/// One part of a streamed `verify`. Until the first, the user is to accept on another of
/// their devices. The stream ends once both have said the emoji are the same; dropping it
/// gives up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatVerifyEvent"))]
#[serde(rename_all = "snake_case")]
pub enum VerifyEvent {
    /// The other device shows emoji too: are they these, in this order? See `verify_answer`.
    Compare { emoji: Vec<VerifyEmoji> },
}

/// Params of `verify_answer`: whether both devices show the same emoji.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatVerifyAnswerParams"))]
pub struct VerifyAnswerParams {
    pub account: String,
    pub same: bool,
}

/// Params of `recover`: the account's recovery key, or its passphrase. It's used once and
/// never kept.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ChatRecoverParams"))]
pub struct RecoverParams {
    pub account: String,
    pub key: String,
}

impl std::fmt::Debug for RecoverParams {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("RecoverParams").field("account", &self.account).finish_non_exhaustive()
    }
}

/// Params of `typing`: the user is typing in a conversation (its document's
/// id), or stopped. Say it again every few seconds while typing goes on; the
/// network forgets it after a while.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TypingParams {
    pub conversation: String,
    pub typing: bool,
}

/// Whether someone is around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Online,
    /// Signed in but away.
    Unavailable,
    Offline,
}

/// Someone's presence changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UserPresence {
    /// Their id on the network, as in `Conversation.members[].id`.
    pub user: String,
    pub state: Presence,
    /// When they were last active, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active: Option<i64>,
}

/// Who is typing in a conversation now (none: nobody is).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Typing {
    /// The `Conversation` document's id.
    pub conversation: String,
    /// Their names, as the conversation shows them.
    pub users: Vec<String>,
}

/// One part of `presence`: `{"presence": {...}}` or `{"typing": {...}}`. A
/// new stream gets everyone's presence now first, then each change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PresenceEvent {
    Presence(UserPresence),
    Typing(Typing),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presence_events_are_tagged_by_kind() {
        let p = PresenceEvent::Presence(UserPresence {
            user: "@ada:x".into(),
            state: Presence::Online,
            last_active: None,
        });
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"presence": {"user": "@ada:x", "state": "online"}})
        );
        let t = PresenceEvent::Typing(Typing { conversation: "c1".into(), users: vec!["Ada".into()] });
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"typing": {"conversation": "c1", "users": ["Ada"]}})
        );
    }

    #[test]
    fn a_password_stays_out_of_logs() {
        let p = SignInParams { server: None, user: "josh".into(), password: Some("hunter2".into()) };
        assert!(!format!("{p:?}").contains("hunter2"));
        let p = RecoverParams { account: "a".into(), key: "hunter2".into() };
        assert!(!format!("{p:?}").contains("hunter2"));
    }
}
