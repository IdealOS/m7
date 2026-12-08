//! Feeds: `feedd` keeps the user's feeds (RSS, Atom, JSON Feed) fresh as documents.
//!
//! Apps need only the database. To subscribe, create a `Feed` with a `url`; to
//! unsubscribe, delete it (feedd then deletes its items). feedd fetches each
//! feed when it's new and every [`REFRESH_SECS`] after, fills in the Feed's
//! `title` (unless it has one), `link` and `description`, and keeps each of its
//! entries as a `FeedItem` (`feed` links to the Feed; `key`, `title`, `link`,
//! `author`, `date`, `summary`, and the content as a simple HTML tree in
//! `htmlTree`). An app marks an item `read`; feedd never changes `read`. A
//! fetch that fails sets the Feed's `error`, in words for the user, and feedd
//! tries again later, waiting longer each time.
//!
//! Feeds are fetched by `net-fetch` (the `fetch` crate): HTTPS only, from
//! public addresses only, each redirect checked, time and size capped. Plain
//! `http:` is never fetched, and a redirect to it fails: a Feed made with an
//! `http:` address is tried once as `https:`, and if that works its `url`
//! becomes the `https:` one; if not, its `error` says the site doesn't offer
//! https, and it isn't tried again unless asked (`refresh`). A feed is read by `feed-worker`, in the
//! tightest sandbox, so feedd never parses a stranger's XML or HTML itself.
//!
//! feedd claims `feed` for a refresh now and for its status.

use serde::{Deserialize, Serialize};

/// The name feedd claims.
pub const SERVICE: &str = "feed";

/// How often a feed is fetched, in seconds, when it works.
pub const REFRESH_SECS: u64 = 30 * 60;

/// The longest feedd waits before trying a failing feed again, in seconds.
pub const MAX_BACKOFF_SECS: u64 = 24 * 60 * 60;

/// feedd's methods.
pub mod method {
    /// `{feed?}`: fetch one Feed (by id) now, or with none every feed. Answers
    /// at once; the documents change as the fetches finish.
    pub const REFRESH: &str = "refresh";
    /// Each feed's fetching, as a [`super::FeedStatus`] list.
    pub const STATUS: &str = "status";
}

/// `refresh`'s parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefreshParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed: Option<String>,
}

/// How one feed's fetching is going.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedStatus {
    /// The Feed's id.
    pub feed: String,
    pub url: String,
    /// When it was last fetched, in ms since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<i64>,
    /// When it will be fetched next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
    /// Fetches that have failed in a row.
    #[serde(default)]
    pub failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `status`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusResult {
    pub feeds: Vec<FeedStatus>,
}
