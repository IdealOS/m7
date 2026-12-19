//! Loading a page's pictures: the hook between a [`Doc`] and whatever gets
//! its images' bytes and decodes them.
//!
//! simplehtml never fetches or decodes anything. A page names its pictures
//! ([`ImageSrc`]); layout gives each the room its `width` and `height` say, or
//! the size a decoded picture has; and a painter draws them. A
//! [`PictureLoader`] turns a source into pixels. Write your own to apply your
//! app's policy (IdealOS fetches remote pictures in a sandbox, and only when
//! the user lets it), or use the `simplehtml-pictures` crate's.
//!
//! Loading can happen whenever suits: the page can be laid out and drawn
//! with boxes first, and again once the pictures are in.

use std::collections::HashMap;
use std::sync::Arc;

use crate::{Doc, ImageSrc, Kind, NodeId, Profile};

/// A decoded picture: 8-bit RGBA, not premultiplied, row by row from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} x {})", self.width, self.height)
    }
}

/// Turns a picture's source into pixels, or nothing.
pub trait PictureLoader {
    /// The picture `src` names, decoded, for a page of `profile`: None when
    /// there's none, it can't be had, or policy says no. Untrusted pages
    /// (email) are the ones to be careful with: a remote picture there tells
    /// its sender the message was opened.
    fn load(&self, src: &ImageSrc, profile: Profile) -> Option<Picture>;
}

/// The page's picture nodes (its images, and its boxes' background pictures)
/// and their sources, in document order: those with no source left out.
pub fn sources(doc: &Doc) -> impl Iterator<Item = (NodeId, &ImageSrc)> {
    doc.nodes.iter().enumerate().filter_map(|(i, node)| match &node.kind {
        Kind::Image(image) if image.src != ImageSrc::None => Some((i as NodeId, &image.src)),
        _ => None,
    })
}

/// Every picture of `doc` that `loader` gives, by node: each source loaded
/// once however often it's used, and no more than `most` sources tried, so
/// a page can't make a loader fetch without end.
pub fn load_all(doc: &Doc, loader: &dyn PictureLoader, most: usize) -> HashMap<NodeId, Arc<Picture>> {
    let mut tried: HashMap<&ImageSrc, Option<Arc<Picture>>> = HashMap::new();
    let mut out = HashMap::new();
    for (node, src) in sources(doc) {
        if !tried.contains_key(src) {
            if tried.len() >= most {
                continue;
            }
            tried.insert(src, loader.load(src, doc.profile).map(Arc::new));
        }
        if let Some(Some(picture)) = tried.get(src) {
            out.insert(node, picture.clone());
        }
    }
    out
}
