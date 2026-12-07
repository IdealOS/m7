//! feedd keeps the user's feeds fresh: it fetches each `Feed` through the
//! sandboxed `net-fetch`, has `feed-worker` read it ([`worker`]), and keeps its
//! items as `FeedItem` documents.
//!
//! This first part is the reading: [`rss`] (RSS 2.0, 0.9x and 1.0), [`date`]
//! and the worker that turns items' HTML into simple HTML trees.

pub mod date;
pub mod rss;
pub mod worker;
