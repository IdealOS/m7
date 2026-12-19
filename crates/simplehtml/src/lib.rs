#![warn(missing_docs)]
//! A small HTML renderer for email and help pages.
//!
//! Untrusted HTML is first normalized ([`normalize`]): parsed with html5ever,
//! cut down to the elements and CSS properties the renderer supports, and its
//! cascade resolved into a bounded [`Doc`] of nodes with computed styles. That
//! runs in a sandboxed worker; the tree is what's stored and handed on. Layout
//! and drawing read the tree, never HTML.
//!
//! There is no JavaScript, nothing is fetched, and no HTML is ever written
//! back out, so the tree can only say what the renderer can show.

pub mod a11y;
mod color;
mod css;
mod dom;
pub mod layout;
mod normalize;
pub mod pictures;
pub mod style;
pub mod text;
pub mod theme;
mod tree;
pub mod url;

pub use color::Rgba;
pub use normalize::{
    Census, Dropped, clean_url, normalize, normalize_at, normalize_census, normalize_first_party,
    normalize_profile, normalize_profile_with, normalize_with, scheme_link,
};
pub use tree::{Command, Doc, Image, ImageSrc, Kind, Limits, Node, NodeId, Profile, Role, VERSION};
