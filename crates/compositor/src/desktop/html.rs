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
