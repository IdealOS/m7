//! Simple web pages: `weblited` fetches a page and gives it as a simple HTML
//! tree, for the Web Lite app, which draws it with an `html` node. There's no
//! browser engine: no scripts run and no forms are sent.
//!
//! weblited claims `weblite`, and apps reach it with the `service:weblite`
//! grant. Everything is fetched by the sandboxed `net-fetch` (HTTPS only,
//! public addresses only, no cookies), and the page is read by a sandboxed
//! `weblite-worker`, never by weblited itself. It keeps nothing about the
//! pages: a picture's blob belongs to no document, so dbd lets it go about a
//! day later.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The name weblited claims.
pub const SERVICE: &str = "weblite";

/// The most a `page` may send in `post`, in bytes.
pub const MAX_POST: usize = 32 * 1024;

/// The longest address, in bytes.
pub const MAX_URL: usize = 4096;

/// weblited's methods.
///
/// | method    | params        | result |
/// |-----------|---------------|--------|
/// | `page`    | [`WebLiteParams`] | [`WebLitePage`] |
/// | `picture` | [`WebLiteParams`] | [`WebLitePicture`] |
/// | `tree`    | [`WebLiteTreeParams`] | nothing, with one descriptor: the tree's JSON |
///
/// `tree` is the compositor's, for an `html` node's `docFrom`: a page asked
/// for with `held` has its tree kept in weblited, which the compositor takes
/// from there, so a megabyte of JSON doesn't go through the app twice.
///
/// `page` asked for as a stream may send one part before its answer: the top
/// of a long page (a [`WebLitePage`] with `partial` set), ready sooner than
/// the whole, which the answer then replaces.
pub mod method {
    pub const PAGE: &str = "page";
    pub const PICTURE: &str = "picture";
    pub const TREE: &str = "tree";
}

/// weblited's error codes, besides the bus's own. The message is for the person.
pub mod code {
    /// It couldn't be fetched: no such server, no network, the server refused.
    pub const UNREACHABLE: &str = "unreachable";
    /// It came, but it isn't something that can be shown.
    pub const UNREADABLE: &str = "unreadable";
    /// The tree asked for isn't held (any more): the page is asked for again.
    pub const GONE: &str = "gone";
}

/// What to fetch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WebLiteParams {
    /// An `https:` address; an `http:` one is fetched as `https:`.
    pub url: String,
    /// For `page`: hold the tree for the compositor (`htmlHeld`, for an `html`
    /// node's `docFrom`) rather than giving it in the answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// For `page`: send this to the address (a `POST`) rather than only
    /// asking for it: a form's values as a browser writes them
    /// (`a=1&b=two+words`), at most [`MAX_POST`] bytes. For a form the user
    /// chose to send. No cookies go with it, and a redirect never passes it
    /// on to another site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
}

/// Which held tree the compositor wants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WebLiteTreeParams {
    /// A page's `htmlHeld`.
    pub id: String,
}

/// A page, ready to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WebLitePage {
    /// Where it came from, redirects followed.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The page as a simple HTML tree, for an `html` node, its links and
    /// pictures as whole addresses. Null if it's held (`htmlHeld`).
    #[serde(default)]
    pub html_tree: Value,
    /// The tree is held in weblited under this name, if the page was asked
    /// for with `held`: an `html` node's `docFrom` is
    /// `{"service": "weblite", "id": …}`. The last dozen or so are held; one
    /// that's gone is an `error` to the node, and the page is asked for again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_held: Option<String>,
    /// The pictures it shows, in order, each once: what to ask `picture` for.
    pub pictures: Vec<String>,
    /// The pictures it carries in itself (`data:` pictures, and its SVG
    /// drawings as PNGs): the blob of each, by its name in the tree. Kept
    /// for about a day, as the others are.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub embedded: std::collections::BTreeMap<String, String>,
    /// The page's forms and their controls (`{"forms": […], "controls": […]}`,
    /// as the tree has them: simplehtml's `Form` and `Control`), for an `html`
    /// node's `forms`, which draws their fields. The app has them here even
    /// when the tree is held. Each form names the address it would be sent
    /// to: weblited sends nothing itself. Null if the page has none.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub forms: Value,
    /// This is only the top of the page, sent ahead of the whole of it (a
    /// stream's part): `pictures` is empty, as the whole page names them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

/// A page's picture, kept for about a day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WebLitePicture {
    /// Its blob, for the `html` node's `images`.
    pub hash: String,
}
