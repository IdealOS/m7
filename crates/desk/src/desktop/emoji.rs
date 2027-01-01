//! Emoji typed by name in a text area with `emoji`: a colon and a letter open a list
//! of those whose names match, which Return or Tab chooses from while the typing
//! goes on. The list is a menu (see `menus`) that leaves the text its keys.

use super::*;
use crate::emoji;

/// How many it lists.
const LISTED: usize = 8;

impl Desktop {
    /// The name being typed at the caret of text area `node`, and where it starts.
    fn emoji_typed(&self, node: NodeId) -> Option<(usize, emoji::Typed)> {
        if self.prop(node, "emoji").and_then(Value::as_bool) != Some(true) || self.read_only(node) {
            return None;
        }
        let e = self.edits.get(&node).filter(|e| e.selection().is_none())?;
        let text = e.text();
        let end = text.char_indices().nth(e.caret()).map_or(text.len(), |(i, _)| i);
        let typed = emoji::typed(&text[..end])?;
        Some((e.caret() - typed.len, typed))
    }

    /// Text area `node`'s text was typed in: list the emoji whose names match what's
    /// before the caret, or put the list away. A name ended with a colon that is one
    /// becomes it.
    pub(super) fn complete_emoji(&mut self, node: NodeId) {
        let Some((at, typed)) = self.emoji_typed(node) else {
            self.emoji_dismissed = None;
            return self.close_emoji();
        };
        if typed.closed {
            self.close_emoji();
            if let Some(e) = emoji::called(&typed.name) {
                self.put_emoji(node, e);
            }
            return;
        }
        if self.emoji_dismissed == Some((node, at)) {
            return;
        }
        self.emoji_dismissed = None;
        let found = emoji::matching(&typed.name, LISTED);
        let Some(caret) = self.caret_on_screen(node, at).filter(|_| !found.is_empty()) else {
            return self.close_emoji();
        };
        let labels = found.iter().map(|(name, e)| format!("{e}  {name}")).collect();
        let values = found.iter().map(|(_, e)| (*e).to_owned()).collect();
        self.show_emoji(labels, values, caret, node);
    }

    /// Where the caret would be on screen at character `at` of text area `node`.
    fn caret_on_screen(&mut self, node: NodeId, at: usize) -> Option<Rect> {
        let rect = self.scene.screen_rects().get(&node)?.0;
        let text = self.text_value(node);
        let font = self.font_of(node);
        let (pad_l, pad_r) = self.text_pad(node);
        let width = Some((rect.w - pad_l - pad_r).max(1.0));
        let scrolled = num(&self.scene.node(node)?.props, "_scroll", 0.0);
        let (x, y, h) = self.layout.caret_at(node, &text, &font, width, at);
        Some(Rect { x: rect.x + pad_l + x, y: rect.y + 6.0 - scrolled + y, w: 0.0, h })
    }

    fn show_emoji(&mut self, labels: Vec<String>, values: Vec<String>, caret: Rect, node: NodeId) {
        let new = !self.emoji_open();
        if new {
            self.close_menu();
        }
        let w = self.menu_width(&labels, &[], 220.0, false);
        let mut rect = self.fit_menu(caret.x, caret.y + caret.h + 4.0, w, labels.len());
        if rect.y < caret.y + caret.h {
            // No room under the line: over it.
            rect.y = (caret.y - rect.h - 4.0).max(0.0);
        }
        let subs = vec![Items::new(); labels.len()];
        let purpose = MenuFor::Emoji(node);
        self.menu = Some(Menu { labels, values, subs, highlight: 0, rect, purpose, sub: None, pie: None });
        self.draw_menu();
        if new {
            self.fade_in(MENU);
        }
    }

    pub(super) fn emoji_open(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| matches!(m.purpose, MenuFor::Emoji(_)))
    }

    pub(super) fn close_emoji(&mut self) {
        if self.emoji_open() {
            self.close_menu();
        }
    }

    /// Put `emoji` in place of its name at text area `node`'s caret.
    pub(super) fn put_emoji(&mut self, node: NodeId, emoji: &str) {
        let Some((at, typed)) = self.emoji_typed(node) else { return };
        self.edit(node, |e| {
            e.select_range(at, at + typed.len);
            Some(e.insert(emoji))
        });
    }

    /// A key with the list of emoji open: it moves in the list, chooses from it or
    /// puts it away, or is typing, which changes what's listed. False for any other,
    /// with the list put away.
    pub(super) fn emoji_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(MenuFor::Emoji(node)) = self.menu.as_ref().map(|m| m.purpose) else { return false };
        let bare = mods == Mods::default();
        match key {
            _ if self.focus != Some(node) => {}
            Key::Up | Key::Down if bare => {
                self.menu_key(key);
                return true;
            }
            Key::Enter | Key::Tab if bare => {
                self.choose_menu();
                return true;
            }
            Key::Escape if bare => {
                self.emoji_dismissed = self.emoji_typed(node).map(|(at, _)| (node, at));
                self.close_menu();
                return true;
            }
            Key::Char(_) | Key::Backspace if bare || mods == (Mods { shift: true, ..Mods::default() }) => {
                self.typed(key, mods);
                return true;
            }
            _ => {}
        }
        self.close_menu();
        false
    }
}
