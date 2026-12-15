//! Text fields and areas: editing, undo, the caret, and their keys.

use super::*;

/// A text area's props that mark stretches of its text, and those that say where
/// on screen they are.
pub(super) const MARKS: [(&str, &str); 2] = [("marks", "_marks"), ("highlight", "_highlight")];

impl Desktop {
    pub(super) fn text_value(&self, node: NodeId) -> String {
        let p = &self.scene.node(node).expect("exists").props;
        p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// Change text widget `node` with `f`. A change updates the shown text, tells
    /// the app (`change`), goes to the bound document if there is one, and moves
    /// the caret and selection on screen.
    pub(super) fn edit(&mut self, node: NodeId, f: impl FnOnce(&mut Edit) -> Option<Splice>) {
        // Start from the shown text, or catch up with it if the app replaced it.
        let shown = self.text_value(node);
        match self.edits.get_mut(&node) {
            Some(e) if e.text() != shown => e.set_text(&shown),
            Some(_) => {}
            None => {
                self.edits.insert(node, Edit::new(&shown));
            }
        }
        let e = self.edits.get_mut(&node).expect("inserted");
        let splice = f(e);
        let text = e.text().to_owned();
        if let Some(s) = splice {
            let kind = Kind::of(&s);
            self.set(node, json!({"_value": text.clone()}));
            self.apps.reported(node, json!(text));
            self.event(node, "change", json!(text));
            if let Some(Value::Object(bind)) = self.prop(node, "bind").cloned()
                && let (Some(doc), Some(path)) =
                    (bind.get("doc").and_then(Value::as_str), bind.get("path").and_then(Value::as_str))
                // Out of step with the document, offsets taken from this text
                // would be wrong: the edit isn't sent, and the document's text,
                // when it comes, replaces it.
                && !self.follows.get(&node).is_some_and(|f| f.stale)
            {
                let mut params =
                    json!({"id": doc, "path": path, "at": s.at, "delete": s.delete, "insert": s.insert});
                self.act_for(node, &mut params);
                let group = self.histories.entry(node).or_default().edit(kind, Instant::now());
                self.request(Some(Pending::Splice { node, group }), "db", "splice", params);
                if let Some(f) = self.follows.get_mut(&node) {
                    f.in_flight += 1;
                }
            }
        }
        self.show_caret(node);
    }

    /// A press in text widget `node`, which is at `rect`: it takes the focus,
    /// with its caret where the press was.
    pub(super) fn press_text(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) {
        // Where that is, before focusing: focusing a field puts its caret at the
        // end and scrolls there, which in a long text would move what was
        // clicked on.
        let at = self.index_at(node, rect, x, y);
        let mut e = Edit::new(&self.text_value(node));
        e.move_caret(Move::To(at), false);
        self.edits.insert(node, e);
        self.set_focus(Some(node));
        self.edit(node, |e| {
            e.move_caret(Move::To(at), false);
            None
        });
    }

    /// Whether a press on text field `node` drags its number (see `scrub`):
    /// while it's being typed in, it selects text as any field's does.
    pub(super) fn scrubs(&self, node: NodeId) -> bool {
        self.kind(node) == Some(NodeKind::TextField)
            && self.focus != Some(node)
            && self.scene.node(node).is_some_and(|n| scrub::scrubs(&n.props, &self.text_value(node)))
    }

    /// Put `text`, its number as dragged or stepped, in field `node`, and tell
    /// its app.
    pub(super) fn scrub_to(&mut self, node: NodeId, text: &str) {
        if self.text_value(node) == text {
            return;
        }
        self.edit(node, |e| {
            e.select_all();
            Some(e.insert(text))
        });
        self.event(node, "scrub", json!(text));
    }

    /// Undo (or redo) bound text field `node`'s newest group of edits, through
    /// db: each change set is undone with a new one, which redo undoes in turn.
    pub(super) fn undo_text(&mut self, node: NodeId, redo: bool) {
        let Some(h) = self.histories.get_mut(&node) else { return };
        let Some((sets, group)) = (if redo { h.redo() } else { h.undo() }) else { return };
        for set in sets {
            let mut params = json!({"change_set": set});
            self.act_for(node, &mut params);
            self.request(Some(Pending::Undo { node, group }), "db", "undo", params);
        }
    }

    /// Do what an app asked of its widget `node`: select text in it, focus it,
    /// or add its own change sets to the widget's undo history.
    /// Focus moves only within the frontmost window, so an app behind can't take
    /// the keyboard.
    pub(super) fn do_asked(&mut self, node: NodeId, asked: Asked) {
        if let Asked::Find { text, at } = asked {
            return self.find_in_page(node, text, at);
        }
        let keyed_list = asked == Asked::Focus && (self.scroll_keys(node) || self.selectable(node).is_some());
        if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) && !keyed_list {
            return;
        }
        match asked {
            Asked::Select(anchor, caret) => self.edit(node, |e| {
                e.select_range(anchor, caret);
                None
            }),
            Asked::Undoable(sets) => self.histories.entry(node).or_default().add(sets),
            Asked::Find { .. } => {}
            Asked::Focus => {
                let mut at = Some(node);
                while let Some(n) = at {
                    if Some(n) == self.top_window() {
                        return self.set_focus(Some(node));
                    }
                    at = self.scene.parent(n);
                }
            }
        }
    }

    /// Put text widget `node`'s caret and selection on screen, scrolling to keep
    /// the caret in view.
    pub(super) fn show_caret(&mut self, node: NodeId) {
        let Some(e) = self.edits.get(&node).cloned() else { return };
        let told = (e.anchor(), e.caret());
        if self.apps.listens_for_select(node) && self.selects_told.get(&node) != Some(&told) {
            self.selects_told.insert(node, told);
            self.event(node, "select", json!([told.0, told.1]));
        }
        let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else { return };
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let font = self.font_of(node);
        let (pad_l, pad_r) = field_pad(&self.scene.style(node));
        let inner_w = (rect.w - pad_l - pad_r).max(1.0);
        let width = multiline.then_some(inner_w);
        let shown = self.shown_text(node, e.text());
        let (cx, cy, ch) = self.layout.caret_at(node, &shown, &font, width, e.caret());
        let sel: Vec<Value> = e
            .selection()
            .map(|(a, b)| self.layout.selection_rects(node, &shown, &font, width, a, b))
            .unwrap_or_default()
            .into_iter()
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        let mut changes = json!({"_caret": [cx, cy, ch], "_sel": sel});
        if multiline {
            let inner_h = (rect.h - 8.0).max(1.0);
            let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll", 0.0);
            let to = if cy < scrolled {
                cy
            } else if cy + ch > scrolled + inner_h {
                cy + ch - inner_h
            } else {
                scrolled
            };
            changes["_scroll"] = json!(to.max(0.0));
        } else {
            let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll_x", 0.0);
            let to = if cx < scrolled {
                cx
            } else if cx > scrolled + inner_w {
                cx - inner_w
            } else {
                scrolled
            };
            // Never further than the text needs: text that fits scrolls back to its start.
            let end = shown.chars().count();
            let (end_x, _, _) = self.layout.caret_at(node, &shown, &font, None, end);
            changes["_scroll_x"] = json!(to.min(end_x - inner_w).max(0.0));
        }
        self.set(node, changes);
    }

    /// Put text area `node`'s marks on screen: each of its `marks` (character
    /// ranges, `[from, to]`, as an app's checker found mistakes) becomes
    /// rectangles on the rows it covers, `_marks`, which are drawn under the
    /// text; and so for its `highlight`. Ranges past the end are cut to it.
    pub(super) fn show_marks(&mut self, node: NodeId) {
        for (from, to) in MARKS {
            let Some(rects) = self.mark_rects(node, from) else { return };
            let shown = if rects.is_empty() { Value::Null } else { Value::Array(rects) };
            if self.prop(node, to).cloned().unwrap_or(Value::Null) != shown {
                self.set(node, json!({to: shown}));
            }
        }
    }

    /// Where the character ranges in text area `node`'s prop `name` are, or None
    /// before it's laid out.
    fn mark_rects(&mut self, node: NodeId, name: &str) -> Option<Vec<Value>> {
        let ranges: Vec<(usize, usize)> = match self.prop(node, name) {
            Some(Value::Array(marks)) => marks
                .iter()
                .filter_map(|r| {
                    let r = r.as_array()?;
                    Some((r.first()?.as_u64()? as usize, r.get(1)?.as_u64()? as usize))
                })
                .collect(),
            _ => Vec::new(),
        };
        if ranges.is_empty() {
            return Some(Vec::new());
        }
        let rect = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node))?;
        let font = self.font_of(node);
        let (pad_l, pad_r) = field_pad(&self.scene.style(node));
        let width = Some((rect.w - pad_l - pad_r).max(1.0));
        let shown = self.shown_text(node, &self.text_value(node));
        let end = shown.chars().count();
        let rects = ranges
            .into_iter()
            .flat_map(|(a, b)| {
                self.layout.selection_rects(node, &shown, &font, width, a.min(end), b.min(end))
            })
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        Some(rects)
    }

    /// The font node `node`'s text is drawn in, from its style and props.
    pub(super) fn font_of(&self, node: NodeId) -> crate::style::Font {
        let props = self.scene.node(node).map(|n| &n.props);
        crate::draw::text_font(&self.scene.style(node), props.unwrap_or(&Props::new()))
    }

    /// A text widget's text as it's drawn and measured: one bullet per character
    /// in a `secret` field, so carets and clicks line up with what's shown.
    pub(super) fn shown_text(&self, node: NodeId, text: &str) -> String {
        if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) {
            "•".repeat(text.chars().count())
        } else {
            text.to_owned()
        }
    }

    /// The character under (`x`, `y`) in text widget `node`, which is at `rect`.
    pub(super) fn index_at(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) -> usize {
        let text = self.shown_text(node, &self.text_value(node));
        let font = self.font_of(node);
        let p = &self.scene.node(node).expect("exists").props;
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let (pad_l, pad_r) = field_pad(&self.scene.style(node));
        let inner_x = rect.x + pad_l;
        if multiline {
            let top = rect.y + 4.0 + 2.0 - num(p, "_scroll", 0.0);
            let width = (rect.w - pad_l - pad_r).max(1.0);
            self.layout.index_at(node, &text, &font, Some(width), x - inner_x, y - top)
        } else {
            let scrolled = num(p, "_scroll_x", 0.0);
            self.layout.index_at(node, &text, &font, None, x - inner_x + scrolled, 1.0)
        }
    }

    pub(super) fn text_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let extend = mods.shift;
        // Words: Option (Alt) as on a Mac, or Ctrl as on a PC.
        let word = mods.alt || (mods.ctrl && !mods.logo);
        // Emacs keys, as macOS text fields take them: Ctrl and a letter, without
        // Command. Ctrl-C, Ctrl-X and Ctrl-V stay copy, cut and paste.
        if mods.ctrl
            && !mods.logo
            && !mods.alt
            && let Key::Char(c) = key
        {
            let moved = |m: Move| {
                move |e: &mut Edit| {
                    e.move_caret(m, extend);
                    None
                }
            };
            match c.to_ascii_lowercase() {
                'a' => return self.edit(node, moved(Move::LineStart)),
                'e' => return self.edit(node, moved(Move::LineEnd)),
                'f' => return self.edit(node, moved(Move::Right)),
                'b' => return self.edit(node, moved(Move::Left)),
                'n' => return self.text_key(node, Key::Down, Mods { shift: extend, ..Mods::default() }),
                'p' => return self.text_key(node, Key::Up, Mods { shift: extend, ..Mods::default() }),
                'd' => return self.edit(node, Edit::delete),
                'h' => return self.edit(node, Edit::backspace),
                'k' => {
                    let mut killed = None;
                    self.edit(node, |e| {
                        let (text, splice) = e.kill_line()?;
                        killed = Some(text);
                        Some(splice)
                    });
                    if let Some(text) = killed {
                        self.kill_ring = text;
                    }
                    return;
                }
                'y' => {
                    let text = self.kill_ring.clone();
                    if !text.is_empty() {
                        self.edit(node, |e| Some(e.insert(&text)));
                    }
                    return;
                }
                't' => return self.edit(node, Edit::transpose),
                _ => {}
            }
        }
        match key {
            // Command (Super on a PC keyboard) for the clipboard and select-all;
            // Ctrl works for the clipboard too.
            Key::Char(c)
                if mods.logo || (mods.ctrl && matches!(c.to_ascii_lowercase(), 'c' | 'x' | 'v' | 'z')) =>
            {
                match c.to_ascii_lowercase() {
                    // Command-Z undoes, Command-Shift-Z redoes (bound fields: db
                    // keeps their changes).
                    'z' => self.undo_text(node, mods.shift),
                    'a' => self.edit(node, |e| {
                        e.select_all();
                        None
                    }),
                    // A secret field's text never goes on the clipboard.
                    'c' | 'x' if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) => {}
                    'c' => {
                        let text = self.edits.get(&node).map(Edit::selected_text).unwrap_or_default();
                        if !text.is_empty() {
                            self.clipboard = Clipboard::text(text);
                        }
                    }
                    'x' => {
                        let mut cut = None;
                        self.edit(node, |e| {
                            let (text, splice) = e.cut()?;
                            cut = Some(text);
                            Some(splice)
                        });
                        if let Some(text) = cut {
                            self.clipboard = Clipboard::text(text);
                        }
                    }
                    // A picture goes to the app, if it takes pastes here (the
                    // Editor puts it in the document): a text widget can't.
                    'v' if self.clipboard.image.is_some() && self.clip_key(Some(node), key, mods) => {}
                    'v' => {
                        let mut text = self.clipboard.text.clone();
                        if !multiline {
                            text = text.replace(['\n', '\r'], " ");
                        }
                        if !text.is_empty() {
                            self.edit(node, |e| Some(e.insert(&text)));
                        }
                    }
                    _ => {}
                }
            }
            // Ctrl with another letter types nothing (Option-letter types accents).
            Key::Char(_) if mods.ctrl => {}
            Key::Char(c) => self.edit(node, |e| Some(e.insert(&c.to_string()))),
            Key::Enter if multiline => self.edit(node, |e| Some(e.insert("\n"))),
            Key::Enter => {
                let text = self.text_value(node);
                self.event(node, "submit", json!(text));
            }
            // Command-Backspace deletes to the line's start; Option (or Ctrl) a word.
            Key::Backspace if mods.logo => self.edit(node, |e| e.delete_to(Move::LineStart)),
            Key::Backspace if word => self.edit(node, |e| e.delete_to(Move::WordLeft)),
            Key::Backspace => self.edit(node, Edit::backspace),
            Key::Delete if mods.logo => self.edit(node, |e| e.delete_to(Move::LineEnd)),
            Key::Delete if word => self.edit(node, |e| e.delete_to(Move::WordRight)),
            Key::Delete => self.edit(node, Edit::delete),
            // Command-Left and -Right: the line's ends.
            Key::Left => self.edit(node, |e| {
                let m = if mods.logo {
                    Move::LineStart
                } else if word {
                    Move::WordLeft
                } else {
                    Move::Left
                };
                e.move_caret(m, extend);
                None
            }),
            Key::Right => self.edit(node, |e| {
                let m = if mods.logo {
                    Move::LineEnd
                } else if word {
                    Move::WordRight
                } else {
                    Move::Right
                };
                e.move_caret(m, extend);
                None
            }),
            // Home and End: the line's ends; with Ctrl or Command, the whole text's.
            Key::Home => self.edit(node, |e| {
                e.move_caret(if mods.primary() { Move::Home } else { Move::LineStart }, extend);
                None
            }),
            Key::End => self.edit(node, |e| {
                e.move_caret(if mods.primary() { Move::End } else { Move::LineEnd }, extend);
                None
            }),
            // Option-Up and -Down: by paragraph.
            Key::Up if mods.alt => self.edit(node, |e| {
                e.move_caret(Move::ParagraphUp, extend);
                None
            }),
            Key::Down if mods.alt => self.edit(node, |e| {
                e.move_caret(Move::ParagraphDown, extend);
                None
            }),
            // Command-Up and -Down: the start and end of the text.
            Key::Up if mods.logo => self.edit(node, |e| {
                e.move_caret(Move::Home, extend);
                None
            }),
            Key::Down if mods.logo => self.edit(node, |e| {
                e.move_caret(Move::End, extend);
                None
            }),
            // A number field's steps.
            Key::Up | Key::Down if !multiline => {
                // (None here, for a field that isn't one.)
                let by = if key == Key::Up { 1.0 } else { -1.0 } * if extend { 10.0 } else { 1.0 };
                let props = &self.scene.node(node).expect("exists").props;
                if let Some(to) = scrub::stepped(props, &self.text_value(node), by) {
                    self.scrub_to(node, &to);
                }
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if multiline => {
                let Some(e) = self.edits.get(&node).cloned() else { return };
                // Wrapped as drawn: a text area outside a layout container has
                // only its own rect.
                let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else {
                    return;
                };
                let font = self.font_of(node);
                let (pad_l, pad_r) = field_pad(&self.scene.style(node));
                let width = Some((rect.w - pad_l - pad_r).max(1.0));
                let (cx, cy, ch) = self.layout.caret_at(node, e.text(), &font, width, e.caret());
                // Page Up and Down go a view's height, less a row to keep in sight.
                let page = ((rect.h - 8.0) - ch).max(ch);
                let ty = match key {
                    Key::Up => cy - ch / 2.0,
                    Key::Down => cy + ch * 1.5,
                    Key::PageUp => (cy - page).max(0.0) + ch / 2.0,
                    _ => cy + page + ch / 2.0,
                };
                let at = self.layout.index_at(node, e.text(), &font, width, cx, ty);
                self.edit(node, |e| {
                    e.move_caret(Move::To(at), extend);
                    None
                });
            }
            _ => {}
        }
    }

    // --- Keys --------------------------------------------------------------------
}
