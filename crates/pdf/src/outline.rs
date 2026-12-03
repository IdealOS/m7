//! A PDF's outline (the bookmarks a viewer shows as a table of contents), which
//! hayro doesn't read: the catalog's `/Outlines` tree, each entry's title, and the
//! page its destination is on (PDF 32000-1, 12.3.3).
//!
//! The tree is the file's to describe, so a hostile one can loop (an entry whose
//! `/Next` comes back round), nest without end, or name a destination in a huge
//! name tree. Every walk here is bounded: entries seen once, at most `max` of them,
//! [`MAX_DEPTH`] levels, and a name tree read to [`MAX_NAMES`] names.

use std::collections::{HashMap, HashSet};

use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier, String as PdfString};

use crate::strings;

/// How deep the outline is read.
pub const MAX_DEPTH: u32 = 16;
/// The most named destinations read from a name tree.
const MAX_NAMES: usize = 100_000;
/// The longest title kept, in characters.
pub const MAX_TITLE: usize = 200;

/// One entry of the outline.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineItem {
    pub title: String,
    /// The page it goes to, from 1, when that's a page of this PDF.
    pub page: Option<u32>,
    /// 0 for a top-level entry.
    pub depth: u32,
}

/// The outline, in order, at most `max` entries.
pub fn read(pdf: &Pdf, max: usize) -> Vec<OutlineItem> {
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict>(xref.root_id()) else { return Vec::new() };
    let Some(first) = catalog.get::<Dict>(b"Outlines").and_then(|o| o.get::<Dict>(b"First")) else {
        return Vec::new();
    };
    let pages: HashMap<ObjectIdentifier, u32> = pdf
        .pages()
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.raw().obj_id()?, u32::try_from(i + 1).ok()?)))
        .collect();
    let mut walk = Walk { catalog, pages, names: None, seen: HashSet::new(), out: Vec::new(), max };
    walk.siblings(first, 0);
    walk.out
}

struct Walk<'a> {
    catalog: Dict<'a>,
    /// Each page's object, and its number.
    pages: HashMap<ObjectIdentifier, u32>,
    /// Named destinations' pages, read the first time a name is looked up.
    names: Option<HashMap<Vec<u8>, u32>>,
    seen: HashSet<ObjectIdentifier>,
    out: Vec<OutlineItem>,
    max: usize,
}

impl<'a> Walk<'a> {
    /// `item` and its siblings after it, with their children.
    fn siblings(&mut self, item: Dict<'a>, depth: u32) {
        let mut next = Some(item);
        while let Some(item) = next.take() {
            if self.out.len() >= self.max {
                return;
            }
            // An entry seen before means the tree loops: stop there.
            match item.obj_id() {
                Some(id) if !self.seen.insert(id) => return,
                None => return, // entries are always indirect objects
                _ => {}
            }
            let title = item
                .get::<PdfString>(b"Title")
                .and_then(|t| strings::field(t.as_bytes()))
                .map(|t| t.chars().take(MAX_TITLE).collect());
            if let Some(title) = title {
                let page = self.page_of(&item);
                self.out.push(OutlineItem { title, page, depth });
            }
            if depth + 1 < MAX_DEPTH
                && let Some(child) = item.get::<Dict>(b"First")
            {
                self.siblings(child, depth + 1);
            }
            next = item.get::<Dict>(b"Next");
        }
    }

    /// The page an outline entry goes to: its `/Dest`, or its action's `/D` when
    /// the action is a GoTo.
    fn page_of(&mut self, item: &Dict<'a>) -> Option<u32> {
        if let Some(dest) = item.get::<Object>(b"Dest") {
            return self.dest_page(dest);
        }
        let action = item.get::<Dict>(b"A")?;
        if action.get::<Name>(b"S")?.as_str() != "GoTo" {
            return None;
        }
        self.dest_page(action.get::<Object>(b"D")?)
    }

    /// A destination's page: an array starting with the page, or a name or string
    /// to look up.
    fn dest_page(&mut self, dest: Object<'a>) -> Option<u32> {
        match dest {
            Object::Array(a) => self.array_page(&a),
            Object::Name(n) => self.named(n.as_str().as_bytes()),
            Object::String(s) => self.named(s.as_bytes()),
            _ => None,
        }
    }

    fn array_page(&self, a: &Array<'a>) -> Option<u32> {
        let page = a.iter::<Dict>().next()?;
        self.pages.get(&page.obj_id()?).copied()
    }

    fn named(&mut self, name: &[u8]) -> Option<u32> {
        if self.names.is_none() {
            self.names = Some(self.read_names());
        }
        self.names.as_ref()?.get(name).copied()
    }

    /// Every named destination's page: the catalog's `/Dests` dictionary (PDF 1.1)
    /// and the `/Dests` name tree under `/Names`.
    fn read_names(&self) -> HashMap<Vec<u8>, u32> {
        let mut names = HashMap::new();
        if let Some(dests) = self.catalog.get::<Dict>(b"Dests") {
            for key in dests.keys().take(MAX_NAMES) {
                if let Some(page) =
                    dests.get::<Object>(key.as_str().as_bytes()).and_then(|v| self.value_page(v))
                {
                    names.insert(key.as_str().as_bytes().to_vec(), page);
                }
            }
        }
        if let Some(tree) = self.catalog.get::<Dict>(b"Names").and_then(|n| n.get::<Dict>(b"Dests")) {
            let mut seen = HashSet::new();
            self.name_tree(tree, 0, &mut seen, &mut names);
        }
        names
    }

    /// A name tree's leaves into `names` (PDF 32000-1, 7.9.6).
    fn name_tree(
        &self,
        node: Dict<'a>,
        depth: u32,
        seen: &mut HashSet<ObjectIdentifier>,
        names: &mut HashMap<Vec<u8>, u32>,
    ) {
        if depth > MAX_DEPTH || names.len() >= MAX_NAMES {
            return;
        }
        if let Some(id) = node.obj_id()
            && !seen.insert(id)
        {
            return;
        }
        if let Some(pairs) = node.get::<Array>(b"Names") {
            let mut it = pairs.iter::<Object>();
            while let (Some(key), Some(value)) = (it.next(), it.next()) {
                if names.len() >= MAX_NAMES {
                    return;
                }
                if let (Some(key), Some(page)) = (key.into_string(), self.value_page(value)) {
                    names.insert(key.as_bytes().to_vec(), page);
                }
            }
        }
        if let Some(kids) = node.get::<Array>(b"Kids") {
            for kid in kids.iter::<Dict>() {
                self.name_tree(kid, depth + 1, seen, names);
            }
        }
    }

    /// A named destination's page: an array, or a dictionary holding one in `/D`.
    fn value_page(&self, value: Object<'a>) -> Option<u32> {
        match value {
            Object::Array(a) => self.array_page(&a),
            Object::Dict(d) => self.array_page(&d.get::<Array>(b"D")?),
            _ => None,
        }
    }
}
