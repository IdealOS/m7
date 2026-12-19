//! Offline wikis: `zimd` reads ZIM archives, the files Kiwix makes of
//! Wikipedia (and Wiktionary, Stack Exchange and more), from a folder.
//!
//! zimd claims `zim`, and apps reach it with the `service:zim` grant. An
//! archive is named by its file's name in the folder. `search` finds articles
//! whose titles start with some text; `article` gives one as a simple HTML
//! tree (the `simplehtml` crate's `Doc`, for an `html` node), made from the
//! archive's HTML by a sandboxed `zim-worker`, never by zimd itself.
//!
//! Paths are as the archive's own links name them, without a namespace in
//! newer archives (`Moon`) and with one in older ones (`A/Moon`). A link
//! followed in an article is passed as it is, with the article it was on as
//! `from`: zimd resolves it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The name zimd claims.
pub const SERVICE: &str = "zim";

/// The most hits `search` answers with.
pub const MAX_HITS: usize = 50;

/// The longest text `search` takes, and the longest path or link `article`
/// takes, in bytes.
pub const MAX_TEXT: usize = 1024;

/// zimd's methods.
///
/// | method     | params              | result |
/// |------------|---------------------|--------|
/// | `archives` | none                | [`ArchivesResult`] |
/// | `search`   | [`ZimSearchParams`] | [`ZimSearchResult`] |
/// | `article`  | [`ArticleParams`]   | [`Article`] |
/// | `random`   | [`ArchiveParams`]   | [`ZimHit`] |
pub mod method {
    pub const ARCHIVES: &str = "archives";
    pub const SEARCH: &str = "search";
    pub const ARTICLE: &str = "article";
    pub const RANDOM: &str = "random";
}

/// zimd's error codes, besides the bus's own.
pub mod code {
    /// No archive by that name, or no article at that path.
    pub const NOT_FOUND: &str = "not_found";
    /// The archive couldn't be read, or the article couldn't be made into a tree.
    pub const UNREADABLE: &str = "unreadable";
}

/// An archive in the folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArchiveInfo {
    /// Its file's name, such as `wikipedia_en_all_nopic_2026-09.zim`: what
    /// the other methods name it by.
    pub id: String,
    /// What it calls itself, such as `Wikipedia`; else its file's name.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its language, as ISO 639-3 codes, such as `eng`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// When it was made, such as `2026-09-01`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// How many articles it has.
    pub articles: u32,
    /// Its file's size, in bytes.
    pub bytes: u64,
}

/// `archives`' answer: those in the folder, by title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArchivesResult {
    pub archives: Vec<ArchiveInfo>,
}

/// `random`'s params: which archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArchiveParams {
    pub archive: String,
}

/// `search`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ZimSearchParams {
    pub archive: String,
    /// What titles start with, ignoring case; 1 to [`MAX_TEXT`] bytes.
    pub text: String,
    /// The most hits, up to [`MAX_HITS`] (the default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// An article found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ZimHit {
    pub title: String,
    /// What to pass `article` as `path`.
    pub path: String,
}

/// `search`'s answer: the shortest titles first, so an exact match leads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ZimSearchResult {
    pub hits: Vec<ZimHit>,
}

/// `article`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArticleParams {
    pub archive: String,
    /// The article: a path, or a link as an article's HTML wrote it (relative
    /// to `from`, percent-encoded, perhaps with a `#fragment`). Left out, the
    /// archive's main page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The path of the article the link in `path` was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// An article, ready to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Article {
    /// Where it is, redirects followed: what to pass `article` again, and as
    /// `from` with a link on it.
    pub path: String,
    pub title: String,
    /// The part of the article the link named, without its `#`, if it named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment: Option<String>,
    /// The article as a simple HTML tree, for an `html` node.
    pub html_tree: Value,
}
