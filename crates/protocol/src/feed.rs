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
    /// [`super::LoadPictureParams`]: fetch one of a FeedItem's pictures that
    /// was too big to fetch unasked (listed in its `htmlImagesTooBig`), because
    /// the user asked. Answers once it's kept in the item's `htmlImages`, or
    /// with an error in words for the user. It can take up to
    /// [`super::LOAD_PICTURE_TIMEOUT_MS`]. Asked as a streamed request, each
    /// part says how much has come: a [`crate::progress::Part`] in bytes.
    pub const LOAD_PICTURE: &str = "load_picture";
    /// [`super::ImportOpmlParams`]: subscribe to the feeds an OPML
    /// subscription list names (from another reader), each not already
    /// subscribed to. The list is read in the sandboxed worker. Answers
    /// [`super::ImportOpmlResult`], or an error in words for the user. A Feed
    /// whose address is such a list does the same when it's fetched, and is
    /// then deleted.
    pub const IMPORT_OPML: &str = "import_opml";
    /// [`super::LoadArticleParams`]: fetch a FeedItem's own web page and keep
    /// its main article (reader mode, found by the sandboxed worker) as its
    /// `htmlTree`, setting `fullArticle`. Answers once it's kept, or with an
    /// error in words for the user, also kept as the item's `articleError`.
    /// A Feed with `fullArticles` set has this done for its new items.
    pub const LOAD_ARTICLE: &str = "load_article";
}

/// `load_article`'s parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadArticleParams {
    /// The FeedItem's id.
    pub item: String,
}

/// The most OPML `import_opml` takes, in bytes.
pub const MAX_OPML_BYTES: usize = 4 * 1024 * 1024;

/// `import_opml`'s parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportOpmlParams {
    /// The list's text.
    pub opml: String,
}

/// `import_opml`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportOpmlResult {
    /// The feeds the list names.
    pub found: usize,
    /// How many of them were new, and are now subscribed to.
    pub added: usize,
}

/// How long a `load_picture` may take, in ms: ask with this timeout.
pub const LOAD_PICTURE_TIMEOUT_MS: u64 = 150_000;

/// `load_picture`'s parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadPictureParams {
    /// The FeedItem's id.
    pub item: String,
    /// The picture's URL, a key of the item's `htmlImagesTooBig`.
    pub url: String,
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
