//! PDFs on screen: `pdfd` draws a `Document`'s pages for the app showing it.
//!
//! pdfd claims `pdf`. An app opens a document with `open`, a streamed request
//! that lasts as long as the app keeps it open: its first part says the
//! session's id, how many pages there are and how big each is, so the app can
//! lay them all out before any is drawn. Cancelling it closes the document.
//!
//! Each page is a surface of its own ([`crate::surface`]): the app shows page
//! `n` (from 1) in a `surface` node with `service: "pdf"` and the id
//! [`surface_id`] gives, `<session>/<n>`, and the compositor attaches to it. A
//! page is drawn to fit the surface's size, centred on white; a `resize` draws it
//! again at the new size. So scrolling stays in the compositor, like any list's,
//! and only the pages on screen hold buffers.
//!
//! pdfd never reads a PDF itself: each open document gets a worker process,
//! sandboxed (its own user, no network, nowhere to write, a memory cap), which is
//! handed the document's bytes. A page that crashes the worker, takes too long or
//! needs too much memory fails alone (a [`DocEvent::Failed`] part): the worker
//! starts again for the next page. Only a worker that keeps failing closes the
//! document ([`DocEvent::Crashed`]). A page that's merely slow is said to be
//! ([`DocEvent::Slow`]), so the app can show that it's coming.
//!
//! A document is opened as the app: pdfd reads it from `db` with `"as"` the app's
//! id, so an app may open only a document it may read. A session belongs to the
//! app that opened it; only that app (or a system service acting for it with
//! `"as"`, as the compositor does) may attach to its pages.

use serde::{Deserialize, Serialize};

/// The name pdfd claims.
pub const SERVICE: &str = "pdf";

/// Most documents pdfd keeps open at once, for every app together.
pub const MAX_DOCUMENTS: usize = 8;
/// Most pages of one document attached at once (a screenful, and some).
pub const MAX_SURFACES: usize = 16;
/// Most runs of page sizes an `opened` part lists: pages past the last run are
/// the last run's size.
pub const MAX_SIZE_RUNS: usize = 4096;

/// pdfd's methods, beside the surface methods ([`crate::surface::method`]).
///
/// | method | params         | result |
/// |--------|----------------|--------|
/// | `open` | [`OpenDocParams`] | streamed [`DocEvent`]s |
/// | `text` | [`TextParams`] | [`TextResult`]: a page's text and where it is, to select |
pub mod method {
    pub const OPEN: &str = "open";
    pub const TEXT: &str = "text";
}

/// Most characters of one page's text `text` gives; lines past them are left out.
pub const MAX_TEXT_CHARS: usize = 60_000;

/// Params of `text`: page `page` (from 1) of the document open as `id` (the
/// session's id from [`DocEvent::Opened`]). Only the app that opened it may ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TextParams {
    pub id: String,
    pub page: u32,
}

/// Result of `text`: the page's lines in reading order, each with its box in
/// points (1/72 inch) from the page's top left as it's shown. A turned page
/// (`/Rotate`) gives none yet, and says so.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TextResult {
    pub lines: Vec<TextLine>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turned: bool,
}

/// A line of a page's text and where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TextLine {
    pub text: String,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// Where each character of `text` starts across the page (one for each
    /// Unicode scalar value, in order); each ends where the next starts, the last at `x1`.
    pub xs: Vec<f32>,
}

/// Error codes of `open`, beside the bus's own.
pub mod code {
    /// The PDF needs a password.
    pub const LOCKED: &str = "locked";
    /// It isn't a PDF that can be read, or reading it failed.
    pub const UNREADABLE: &str = "unreadable";
}

/// Params of `open`: the `Document` to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenDocParams {
    pub doc: String,
}

/// `count` pages in a row that are `width` by `height` points (1/72 inch), as
/// they're shown (turned by their rotation).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PageSizes {
    pub width: f32,
    pub height: f32,
    pub count: u32,
}

/// A part of `open`'s streamed answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum DocEvent {
    /// The first part: the session's id, for [`surface_id`], and its pages' sizes,
    /// in order, as runs ([`MAX_SIZE_RUNS`] at most).
    Opened { id: String, pages: u32, sizes: Vec<PageSizes> },
    /// Page `page` (from 1) couldn't be drawn; its surface gets no frame.
    Failed { page: u32, reason: String },
    /// Page `page` (from 1) is on screen with nothing in it yet, and has been for a
    /// moment: it's still being drawn, or waiting its turn. [`DocEvent::Drawn`] or
    /// [`DocEvent::Failed`] follows, unless the document closes first.
    Slow { page: u32 },
    /// Page `page`, said to be slow, isn't waited for any more: it's been drawn, or
    /// it's off the screen.
    Drawn { page: u32 },
    /// The document's worker kept failing; the stream ends after this.
    Crashed { reason: String },
}

/// The surface id of page `page` (from 1) of session `session`.
pub fn surface_id(session: &str, page: u32) -> String {
    format!("{session}/{page}")
}

/// The session and page (from 1) a surface id names, if it names one.
pub fn parse_surface_id(id: &str) -> Option<(&str, u32)> {
    let (session, page) = id.rsplit_once('/')?;
    let page: u32 = page.parse().ok().filter(|&p| p >= 1)?;
    (!session.is_empty()).then_some((session, page))
}

/// Run-length `sizes` (in order), whole points apart counting as different, at
/// most [`MAX_SIZE_RUNS`] runs: pages past the last run join it.
pub fn size_runs(sizes: impl IntoIterator<Item = (f32, f32)>) -> Vec<PageSizes> {
    let mut runs: Vec<PageSizes> = Vec::new();
    for (width, height) in sizes {
        let full = runs.len() == MAX_SIZE_RUNS;
        match runs.last_mut() {
            Some(r) if full || (r.width.round() == width.round() && r.height.round() == height.round()) => {
                r.count += 1
            }
            _ => runs.push(PageSizes { width, height, count: 1 }),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn surface_ids_name_a_session_and_a_page() {
        assert_eq!(surface_id("3", 12), "3/12");
        assert_eq!(parse_surface_id("3/12"), Some(("3", 12)));
        assert_eq!(parse_surface_id("a/b/2"), Some(("a/b", 2)));
        for bad in ["3", "3/0", "3/-1", "/2", "3/x", "3/"] {
            assert_eq!(parse_surface_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn page_sizes_go_as_runs() {
        let letter = (612.0, 792.0);
        let runs = size_runs([letter, (612.2, 791.9), (792.0, 612.0), letter]);
        assert_eq!(
            runs,
            [
                PageSizes { width: 612.0, height: 792.0, count: 2 },
                PageSizes { width: 792.0, height: 612.0, count: 1 },
                PageSizes { width: 612.0, height: 792.0, count: 1 },
            ]
        );
        // Every page a different size: capped, and every page still counted.
        let runs = size_runs((0..MAX_SIZE_RUNS + 10).map(|i| (100.0 + i as f32, 100.0)));
        assert_eq!(runs.len(), MAX_SIZE_RUNS);
        assert_eq!(runs.iter().map(|r| r.count).sum::<u32>(), MAX_SIZE_RUNS as u32 + 10);
        assert_eq!(runs.last().unwrap().count, 11);
    }

    #[test]
    fn events_read_as_documented() {
        let e = DocEvent::Opened {
            id: "1".into(),
            pages: 3,
            sizes: vec![PageSizes { width: 612.0, height: 792.0, count: 3 }],
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({"event": "opened", "id": "1", "pages": 3, "sizes": [{"width": 612.0, "height": 792.0, "count": 3}]})
        );
        let f: DocEvent =
            serde_json::from_value(json!({"event": "failed", "page": 2, "reason": "x"})).unwrap();
        assert_eq!(f, DocEvent::Failed { page: 2, reason: "x".into() });
    }
}
