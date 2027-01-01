//! `html` nodes: following their links, by click and by keyboard. Tab moves
//! through a page's links (the focused one is its `_link`, an index into the
//! laid-out page's links) before going on to the next widget.

use super::*;

/// Room kept round a link scrolled into view.
const REVEAL_MARGIN: f32 = 16.0;

impl Desktop {
    /// The link (its index in the page's links) under (`x`, `y`) in html node
    /// `node`, which is at `rect`.
    pub(super) fn html_link_at(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<usize> {
        self.scene.html_laid(node)?.link_at(x - rect.x, y - rect.y)
    }

    /// The large picture whose Load button is under (`x`, `y`) in html node
    /// `node`, which is at `rect`.
    pub(super) fn html_large_at(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<String> {
        let p = &self.scene.node(node)?.props;
        self.scene.html_laid(node)?.large_at(p, x - rect.x, y - rect.y)
    }

    /// Whether the keyboard is on something in html node `node` that's
    /// pressed like a button (Space as well as Enter): a `<details>`'s
    /// summary or a button with a command.
    pub(super) fn on_button(&self, node: NodeId) -> bool {
        use simplehtml::layout::{COMMAND, TOGGLE};
        let at = self.prop(node, "_link").and_then(Value::as_u64);
        let laid = self.scene.html_laid(node);
        at.and_then(|i| laid?.links.get(i as usize)).is_some_and(|l| l.link == TOGGLE || l.link == COMMAND)
    }

    /// How many links html node `node` has.
    pub(super) fn html_links(&self, node: NodeId) -> usize {
        self.scene.html_laid(node).map_or(0, |l| l.links.len())
    }

    /// Follow link `i` of html node `node`: a `#name` in the page scrolls
    /// there; anything else goes to the app as a `link` event. A
    /// `<details>`'s summary opens or closes it, and a button with a command
    /// sends it to the app as a `command` event, with the text of what it's
    /// for (#710).
    pub(super) fn follow_link(&mut self, node: NodeId, i: usize) {
        let Some(laid) = self.scene.html_laid(node).cloned() else { return };
        if let Some(l) = laid.links.get(i).filter(|l| l.link == simplehtml::layout::COMMAND) {
            let Some(c) = laid.doc.command(l.node) else { return };
            // One the page carries out itself (#1043): a dialog or popover
            // opens in the middle of what its scroll view shows.
            if c.is_built_in() {
                let viewport = self.html_view(node).map(|(top, view)| [top.max(0.0), view]);
                self.set(node, json!({"_command": l.node, "_viewport": viewport}));
                return;
            }
            let mut e = json!({"command": c.name});
            if let Some(t) = &c.target {
                e["for"] = json!(t);
                if let Some(text) = crate::html::text_of(&laid.doc, t) {
                    e["text"] = json!(text);
                }
            }
            let reply = self.apps.event(node, "command", Some(e));
            self.send(reply);
            return;
        }
        if let Some(l) = laid.links.get(i).filter(|l| l.link == simplehtml::layout::TOGGLE) {
            let details = laid.doc.nodes.iter().position(|n| n.children.contains(&l.node));
            if let Some(details) = details {
                self.set(node, json!({"_toggle": details}));
            }
            return;
        }
        let Some(href) = laid.href(i) else { return };
        if let Some(name) = href.strip_prefix('#')
            && let Some(y) = laid.anchor(name)
        {
            self.reveal_in_scroll(node, y, y, true);
            return;
        }
        let reply = self.apps.event(node, "link", Some(json!({"href": href, "index": i})));
        self.send(reply);
    }

    /// Put the keyboard on link `i` of html node `node`, scrolled into view.
    pub(super) fn focus_link(&mut self, node: NodeId, i: usize) {
        self.set(node, json!({"_link": i}));
        if let Some(r) = self.scene.html_laid(node).and_then(|l| l.link_bounds(i)) {
            self.reveal_in_scroll(node, r.y, r.y + r.h, false);
        }
    }

    /// Tab (or Shift-Tab, `back`) within the focused html node: the next link,
    /// if there's one that way. False to go on to the next widget.
    pub(super) fn tab_in_html(&mut self, node: NodeId, back: bool) -> bool {
        let count = self.html_links(node);
        let at = self.prop(node, "_link").and_then(Value::as_u64).map(|n| n as usize);
        let next = match (at, back) {
            (Some(i), false) if i + 1 < count => i + 1,
            (Some(i), true) if i > 0 && i <= count => i - 1,
            // On the page but on no link (a new page, or a click on its
            // text): the first link from the top of what shows.
            (None, false) => {
                let top = self.html_view(node).map_or(0.0, |(top, _)| top);
                let laid = self.scene.html_laid(node);
                let shows = |i: &usize| laid.and_then(|l| l.link_bounds(*i)).is_some_and(|r| r.y + r.h > top);
                match (0..count).find(shows) {
                    Some(i) => i,
                    None => return false,
                }
            }
            _ => return false,
        };
        self.focus_link(node, next);
        true
    }

    /// Scroll the scroll view `node` is in so the part of it from
    /// `top` to `bottom` (in the node's coordinates) shows: at the top of the
    /// view with `to_top`, otherwise only as far as it takes.
    pub(super) fn reveal_in_scroll(&mut self, node: NodeId, top: f32, bottom: f32, to_top: bool) {
        let mut scroll = self.scene.parent(node);
        while let Some(s) = scroll.filter(|&s| self.kind(s) != Some(NodeKind::Scroll)) {
            scroll = self.scene.parent(s);
        }
        let Some(scroll) = scroll else { return };
        let rects = self.scene.screen_rects();
        let (Some(&(at, _)), Some(&(view, _))) = (rects.get(&node), rects.get(&scroll)) else { return };
        let (top, bottom) = (at.y + top, at.y + bottom);
        let dy = if to_top {
            top - view.y
        } else if top < view.y && bottom > view.y + view.h {
            // It fills the view already.
            0.0
        } else if top - REVEAL_MARGIN < view.y {
            top - REVEAL_MARGIN - view.y
        } else if bottom + REVEAL_MARGIN > view.y + view.h {
            (bottom + REVEAL_MARGIN - view.y - view.h).min(top - REVEAL_MARGIN - view.y)
        } else {
            0.0
        };
        if dy != 0.0 {
            self.scroll_by(scroll, dy);
        }
    }
}

// --- Lazy pictures (#1045) --------------------------------------------------------

impl Desktop {
    /// Html node `node`'s pictures, now its `images` or doc are set: those its
    /// size attributes fix are wanted once near the view
    /// ([`Desktop::want_near_pictures`]), unless they're decoded already; the
    /// rest at once, as they size the page.
    pub(super) fn want_html_pictures(&mut self, node: NodeId) {
        let fixed = match (self.scene.html_doc(node), self.fixed_pictures.get(&node)) {
            (Some(doc), Some((d, f))) if std::sync::Arc::ptr_eq(doc, d) => Some(f.clone()),
            (Some(doc), _) => {
                let f = std::sync::Arc::new(crate::html::fixed_pictures(doc));
                self.fixed_pictures.insert(node, (doc.clone(), f.clone()));
                Some(f)
            }
            (None, _) => {
                self.fixed_pictures.remove(&node);
                None
            }
        };
        let images: Vec<(String, String)> = self
            .prop(node, "images")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter().filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_owned()))).collect()
            })
            .unwrap_or_default();
        let mut later = std::collections::HashSet::new();
        for (cid, hash) in images {
            let decoded = self.images.get(&hash).is_some_and(|c| c.image.is_some());
            if !decoded && fixed.as_ref().is_some_and(|f| f.contains_key(&cid)) {
                later.insert(cid);
            } else {
                self.want_blob(node, hash);
            }
        }
        if later.is_empty() {
            self.lazy_pictures.remove(&node);
        } else {
            self.lazy_pictures.insert(node, later);
        }
    }

    /// Wants the lazy pictures (see [`Desktop::want_html_pictures`]) whose
    /// boxes are within a view of what its scroll view shows: one view above
    /// to two below, as layout looks ahead. A page in no scroll view wants
    /// them all.
    pub(super) fn want_near_pictures(&mut self) {
        if self.lazy_pictures.is_empty() {
            return;
        }
        let nodes: Vec<NodeId> = self.lazy_pictures.keys().copied().collect();
        for node in nodes {
            if self.scene.node(node).is_none() {
                self.lazy_pictures.remove(&node);
                self.fixed_pictures.remove(&node);
                continue;
            }
            let Some(laid) = self.scene.html_laid(node).cloned() else { continue };
            let (lo, hi) = self.html_near(node);
            let Some(pending) = self.lazy_pictures.get_mut(&node) else { continue };
            let near: Vec<String> = laid
                .items
                .iter()
                .filter_map(|item| match item {
                    crate::html::Item::Image { rect, cid, .. }
                        if rect.y < hi && rect.y + rect.h > lo && pending.remove(cid) =>
                    {
                        Some(cid.clone())
                    }
                    _ => None,
                })
                .collect();
            if pending.is_empty() {
                self.lazy_pictures.remove(&node);
            }
            let p = self.scene.node(node).map(|n| n.props.clone()).unwrap_or_default();
            for cid in near {
                if let Some(hash) = crate::html::image_hash(&p, &cid) {
                    self.want_blob(node, hash.to_owned());
                }
            }
        }
    }

    /// The part of html node `node`'s page, from its top in its own pixels,
    /// within a view of what its scroll view shows.
    fn html_near(&self, node: NodeId) -> (f32, f32) {
        match self.html_view(node) {
            Some((top, view)) => (top - view, top + 2.0 * view),
            None => (f32::NEG_INFINITY, f32::INFINITY),
        }
    }

    /// Where html node `node`'s scroll view shows its page from (in the
    /// page's own pixels, from its top), and how tall the view is; none if
    /// it's in no scroll view.
    pub(super) fn html_view(&self, node: NodeId) -> Option<(f32, f32)> {
        let mut offset = 0.0;
        let mut at = node;
        while let Some(parent) = self.scene.parent(at) {
            offset += self.scene.local_rect(at).map_or(0.0, |r| r.y);
            if self.kind(parent) == Some(NodeKind::Scroll) {
                let scrolled = self.prop(parent, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let view = self.scene.layout_rect(parent).map_or(0.0, |r| r.h);
                return Some((scrolled - offset, view));
            }
            at = parent;
        }
        None
    }

    /// Escape in html node `node`: closes its shown popovers, or else its
    /// last modal dialog. Whether there was one.
    pub(super) fn html_dismiss(&mut self, node: NodeId) -> bool {
        let open = self.scene.html_laid(node).is_some_and(|l| !l.top_layer.is_empty());
        if open {
            self.set(node, json!({"_dismiss": true}));
        }
        open
    }

    /// A press at (`x`, `y`) on html node `node`, drawn at `rect`: outside
    /// all its shown popovers, it hides them (and goes on to what's there).
    pub(super) fn html_press_outside(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) {
        let Some(laid) = self.scene.html_laid(node) else { return };
        let (px, py) = (x - rect.x, y - rect.y);
        let popovers = laid.top_layer.iter().any(|t| !t.modal);
        let inside = laid.top_layer.iter().any(|t| {
            px >= t.rect.x && px < t.rect.x + t.rect.w && py >= t.rect.y && py < t.rect.y + t.rect.h
        });
        if popovers && !inside {
            self.set(node, json!({"_hide_popovers": true}));
        }
    }
}
