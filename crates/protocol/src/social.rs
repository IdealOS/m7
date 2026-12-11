//! Social accounts: `sociald` posts to Bluesky for the user (LinkedIn later,
//! see issue #613).
//!
//! sociald claims `social`, and apps reach it with the `service:social` grant.
//! Each account's sign-in lives in secretsd under sociald's name, never in the
//! database, so it stays out of queries, history, snapshots and backups. Apps
//! never see a token or a password: they name an account by its [`Account::id`].
//!
//! A Bluesky account is connected with its handle and an *app password* (made
//! at bsky.app, Settings, Privacy and security, App passwords), never the
//! account's own password. sociald swaps it for a session and forgets it. When
//! Bluesky refuses the session and its refresh, the account is kept, marked
//! [`Account::signed_out`], until it's connected again.

use serde::{Deserialize, Serialize};

/// The name sociald claims.
pub const SERVICE: &str = "social";

/// The most characters a Bluesky post may have, counted as graphemes (what a
/// reader sees as one character: an emoji with skin tone and all).
pub const BLUESKY_MAX_GRAPHEMES: usize = 300;

/// The server a Bluesky handle signs in through when none is given.
pub const BLUESKY_DEFAULT_SERVER: &str = "https://bsky.social";

/// sociald's methods.
///
/// | method            | params                     | result |
/// |-------------------|----------------------------|--------|
/// | `accounts`        | none                       | [`AccountsResult`] |
/// | `connect_bluesky` | [`ConnectBlueskyParams`]   | [`Account`] (`refused` if Bluesky says no, `code_needed`) |
/// | `disconnect`      | [`AccountParams`]          | null (`not_found` if there's no such account) |
/// | `post`            | [`PostParams`]             | [`Posted`] (`signed_out`, `too_long`, `refused`, `unavailable`) |
pub mod method {
    pub const ACCOUNTS: &str = "accounts";
    pub const CONNECT_BLUESKY: &str = "connect_bluesky";
    pub const DISCONNECT: &str = "disconnect";
    pub const POST: &str = "post";
}

/// sociald's error codes, beside the bus's own (`bad_request`, `not_found`).
pub mod code {
    /// The service said no: a wrong handle or password, or a post it won't take.
    pub const REFUSED: &str = "refused";
    /// The account signs in with a code Bluesky emails: ask for it and
    /// connect again with [`ConnectBlueskyParams::code`].
    pub const CODE_NEEDED: &str = "code_needed";
    /// The account's sign-in ran out: connect it again.
    pub const SIGNED_OUT: &str = "signed_out";
    /// The post is longer than the service takes.
    pub const TOO_LONG: &str = "too_long";
    /// The service couldn't be reached, or answered with something odd.
    pub const UNAVAILABLE: &str = "unavailable";
}

/// A social network sociald can post to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Bluesky,
}

/// A connected account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Account {
    /// How apps name it: the network and the account's lasting id, such as
    /// `bluesky:did:plc:abc123` (a handle can change; this doesn't).
    pub id: String,
    pub network: Network,
    /// The name people know it by, such as `alice.bsky.social`.
    pub handle: String,
    /// Its sign-in ran out: connect it again before posting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_out: bool,
}

/// `accounts`' answer: every connected account, in the order they were connected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AccountsResult {
    pub accounts: Vec<Account>,
}

/// `connect_bluesky`'s params.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConnectBlueskyParams {
    /// The account's handle (`alice.bsky.social`, a leading `@` is fine) or email.
    pub handle: String,
    /// The account's password, or an app password (`abcd-efgh-ijkl-mnop`).
    /// Never kept. For the account's own password, sociald has Bluesky make
    /// an app password for IdealOS, signs in with that, and keeps only that
    /// session; the first one is ended.
    #[serde(alias = "app_password")]
    pub password: String,
    /// The sign-in code Bluesky emailed, when it asked for one (`code_needed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The server to sign in through, for an account hosted elsewhere:
    /// [`BLUESKY_DEFAULT_SERVER`] if absent. `https:` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

impl std::fmt::Debug for ConnectBlueskyParams {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ConnectBlueskyParams")
            .field("handle", &self.handle)
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

/// Params naming one account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AccountParams {
    /// Its [`Account::id`].
    pub account: String,
}

/// `post`'s params: plain text, posted as it is. Links (`https://…`),
/// mentions (`@alice.bsky.social`) and tags (`#idealos`) in it are found and
/// made live; a mention of a handle that doesn't exist stays plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PostParams {
    /// Its [`Account::id`].
    pub account: String,
    /// At most [`BLUESKY_MAX_GRAPHEMES`] graphemes for Bluesky, and not blank.
    pub text: String,
}

/// `post`'s answer: where the post is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Posted {
    /// The network's own name for it, such as
    /// `at://did:plc:abc123/app.bsky.feed.post/3kxyz`.
    pub uri: String,
    /// Its web page, such as `https://bsky.app/profile/alice.bsky.social/post/3kxyz`.
    pub url: String,
}
