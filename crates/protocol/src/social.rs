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

/// The most pictures a Bluesky post may have.
pub const BLUESKY_MAX_IMAGES: usize = 4;
/// The largest picture Bluesky takes, in bytes (`app.bsky.embed.images`).
pub const BLUESKY_MAX_IMAGE_BYTES: usize = 2_000_000;
/// The longest description (alt text) of a picture, in graphemes, as Bluesky's own app has it.
pub const BLUESKY_MAX_ALT: usize = 2000;

/// The server a Bluesky handle signs in through when none is given.
pub const BLUESKY_DEFAULT_SERVER: &str = "https://bsky.social";

/// sociald's methods.
///
/// | method            | params                     | result |
/// |-------------------|----------------------------|--------|
/// | `accounts`        | none                       | [`AccountsResult`] |
/// | `connect_bluesky` | [`ConnectBlueskyParams`]   | [`Account`] (`refused` if Bluesky says no, `code_needed`) |
/// | `disconnect`      | [`AccountParams`]          | null (`not_found` if there's no such account) |
/// | `post`            | [`PostParams`]             | [`Posted`] (`signed_out`, `too_long`, `too_big`, `refused`, `unavailable`) |
/// | `schedule`        | [`ScheduleParams`]         | null (`too_many`, and as `post` for one it couldn't send) |
/// | `unschedule`      | [`UnscheduleParams`]       | null, whether or not it was scheduled (`refused` if it's being posted now) |
/// | `timeline`        | [`TimelineParams`]         | [`TimelinePage`] (`signed_out`, `unavailable`) |
/// | `picture`         | [`PictureParams`]          | [`FeedPicture`] (`not_found`, `unavailable`) |
pub mod method {
    pub const ACCOUNTS: &str = "accounts";
    pub const CONNECT_BLUESKY: &str = "connect_bluesky";
    pub const DISCONNECT: &str = "disconnect";
    pub const POST: &str = "post";
    pub const SCHEDULE: &str = "schedule";
    pub const UNSCHEDULE: &str = "unschedule";
    pub const TIMELINE: &str = "timeline";
    pub const PICTURE: &str = "picture";
}

/// The most posts that may be waiting for their time.
pub const MAX_SCHEDULED: usize = 100;
/// How late a scheduled post may go out, in ms: an hour. One whose time passed
/// longer ago than that, while the device was off or offline, is left for the
/// user to decide on.
pub const SCHEDULED_LATE_MS: i64 = 60 * 60 * 1000;

/// The most posts one `timeline` page has, and how many if not said.
pub const MAX_TIMELINE_LIMIT: u32 = 100;
pub const DEFAULT_TIMELINE_LIMIT: u32 = 30;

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
    /// A picture is bigger than the service takes, in bytes.
    pub const TOO_BIG: &str = "too_big";
    /// [`super::MAX_SCHEDULED`] posts are waiting already.
    pub const TOO_MANY: &str = "too_many";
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
    /// an app password for Moxon, signs in with that, and keeps only that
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

/// `post`'s params: plain text, posted as it is, and pictures. Links (`https://…`),
/// mentions (`@alice.bsky.social`) and tags (`#moxon`) in it are found and
/// made live; a mention of a handle that doesn't exist stays plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PostParams {
    /// Its [`Account::id`].
    pub account: String,
    /// At most [`BLUESKY_MAX_GRAPHEMES`] graphemes for Bluesky, and not blank
    /// unless there are pictures.
    pub text: String,
    /// Pictures shown with it, in order: at most [`BLUESKY_MAX_IMAGES`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<PostImage>,
}

/// A picture to post: a PNG or JPEG of at most [`BLUESKY_MAX_IMAGE_BYTES`],
/// posted byte for byte, so without anything in it that isn't to be public
/// (where a photo was taken, say).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PostImage {
    /// Its blob's hash in db. The app must be able to read it there: a
    /// document the app may read has to name it.
    pub blob: String,
    /// What it shows, for people who can't see it ("" if not said): at most
    /// [`BLUESKY_MAX_ALT`] graphemes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt: String,
    /// Its size in pixels, so its place is kept while it loads.
    pub width: u32,
    pub height: u32,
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

/// `schedule`'s params: post `post` at `at`, whether or not the app is running.
///
/// The app keeps the post as the document `doc`, which names its pictures.
/// sociald sets `scheduled` in it to the time, and tells how the post went by
/// updating it, as the app, removing `scheduled` and setting one of `url` (and `date`, when it went), `error` (why
/// it can't be posted, in words) or `missed` (the time it was for, more than
/// [`SCHEDULED_LATE_MS`] ago). Without Bluesky in reach it keeps trying. A post
/// whose document was deleted isn't sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScheduleParams {
    /// Scheduling the same document again replaces its post and time.
    pub doc: String,
    /// When, in ms since the Unix epoch. A time already past is now.
    pub at: i64,
    pub post: PostParams,
}

/// `unschedule`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnscheduleParams {
    /// Its [`ScheduleParams::doc`].
    pub doc: String,
}

/// `timeline`'s params: a page of the account's Following timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelineParams {
    /// Its [`Account::id`].
    pub account: String,
    /// Where the last page ended ([`TimelinePage::cursor`]); the newest if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// How many posts, 1 to [`MAX_TIMELINE_LIMIT`] ([`DEFAULT_TIMELINE_LIMIT`] if absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// A page of a timeline, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelinePage {
    pub posts: Vec<FeedPost>,
    /// Ask with this for the next, older page; absent at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Who wrote or reposted something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Author {
    pub handle: String,
    /// Their display name, if they set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One post as a timeline shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedPost {
    /// Its `at://` URI.
    pub uri: String,
    /// Its web page on bsky.app.
    pub url: String,
    pub author: Author,
    pub text: String,
    /// When it says it was written, in ms since the Unix epoch (0 if it doesn't say).
    pub date: i64,
    pub replies: u64,
    pub reposts: u64,
    pub likes: u64,
    /// It's on the timeline because this person reposted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reposted_by: Option<Author>,
    /// It replies to this person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<Author>,
    /// Its pictures, or a picture from its video.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<FeedImage>,
    /// A link card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkCard>,
    /// A post it quotes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
}

/// A picture on a timeline's post. It isn't fetched with the page: ask for it
/// with `picture`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedImage {
    /// What it shows, in words ("" if its poster didn't say).
    pub alt: String,
    /// The address to ask `picture` for; absent if it can't be fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    /// Its shape, width to height (not its size in pixels); absent if Bluesky doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// It's a picture from a video.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub video: bool,
}

/// `picture`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PictureParams {
    /// A [`FeedImage::thumb`]: sociald fetches from Bluesky's picture servers only.
    pub url: String,
}

/// `picture`'s answer: a PNG or JPEG in db, which the app that asked may read
/// for a day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedPicture {
    pub hash: String,
}

/// A link card on a post: the page it links to, as the poster's app described it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LinkCard {
    pub url: String,
    pub title: String,
    pub description: String,
}

/// A post quoted by another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Quote {
    /// Who wrote it; absent when it's gone (deleted, or hidden from the reader).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Author>,
    /// Its text, or why it can't be shown.
    pub text: String,
}
