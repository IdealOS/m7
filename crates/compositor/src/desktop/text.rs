//! Text fields and areas: editing, undo, the caret, and their keys.

use super::actions::By;
use super::readtext::{line_around, word_around};
use super::*;
use crate::syntax::Syntax;
use protocol::keymap::Standard;

/// The longest code (in bytes) looked through for a bracket's pair: past it,
/// none is outlined, so a big file stays quick to move about in.
const MAX_BRACKET_SCAN: usize = 512 * 1024;

/// A row of a document no taller than this is one of text, not a picture.
const TALL_ROW: f32 = 60.0;

/// A text area's props that mark stretches of its text, and those that say where
/// on screen they are.
pub(super) const MARKS: [(&str, &str); 2] = [("marks", "_marks"), ("highlight", "_highlight")];

impl Desktop {
    pub(super) fn text_value(&self, node: NodeId) -> String {
        let p = &self.scene.node(node).expect("exists").props;
        p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// Whether text widget `node` only shows its text (`readOnly`): it's selected,
    /// copied and scrolled as any other, and nothing typed changes it.
    pub(super) fn read_only(&self, node: NodeId) -> bool {
        self.prop(node, "readOnly").and_then(Value::as_bool) == Some(true) || self.is_bare(node)
    }

    /// Change text widget `node` with `f`. A change updates the shown text, tells
    /// the app (`change`), goes to the bound document if there is one, and moves
    /// the caret and selection on screen. In a read-only one a change is dropped,
    /// leaving the caret and selection as they were.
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
        let read_only = self.read_only(node);
        let e = self.edits.get_mut(&node).expect("inserted");
        let before = read_only.then(|| e.clone());
        let mut splice = f(e);
        if let Some(before) = before
            && splice.take().is_some()
        {
            *e = before;
        }
        let text = e.text().to_owned();
        if self.layout.flow(node).is_some() {
            return self.edited_document(node, splice, text);
        }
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
    /// with its caret where the press was. A double click selects the word there,
    /// and a triple click all of a field, or the paragraph in an area. Returns
    /// what a drag from here selects by, and what it starts with.
    pub(super) fn press_text(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) -> (Unit, (usize, usize)) {
        let unit = self.click_unit(node, x, y);
        // Where that is, before focusing: focusing a field puts its caret at the
        // end and scrolls there, which in a long text would move what was
        // clicked on.
        let (from, to) = self.text_unit_at(node, rect, x, y, unit);
        let mut e = Edit::new(&self.text_value(node));
        e.select_range(from, to);
        self.edits.insert(node, e);
        self.set_focus(Some(node));
        self.edit(node, |e| {
            e.select_range(from, to);
            None
        });
        (unit, (from, to))
    }

    /// The pointer moved to (`x`, `y`) while selecting in text widget `node`,
    /// at `rect`, by `unit`, from `origin`.
    pub(super) fn drag_text(
        &mut self,
        node: NodeId,
        rect: Rect,
        x: f32,
        y: f32,
        unit: Unit,
        origin: (usize, usize),
    ) {
        let (a, b) = self.text_unit_at(node, rect, x, y, unit);
        let document = self.layout.flow(node).is_some();
        self.edit(node, |e| {
            match unit {
                // From where it started, whatever was selected since: in a table that's whole
                // rows as soon as it's in two cells.
                Unit::Char if document => e.select_range(origin.0, a),
                Unit::Char => e.move_caret(Move::To(a), true),
                _ if a < origin.0 => e.select_range(origin.1, a),
                _ => e.select_range(origin.0, b.max(origin.1)),
            }
            None
        });
    }

    /// The `unit` of text widget `node`'s text at (`x`, `y`), as a character
    /// range: the place between two characters nearest there (an empty range),
    /// the word there, or its paragraph. A field is one paragraph, and one of
    /// bullets is one word too, so as not to show where its words are.
    fn text_unit_at(&mut self, node: NodeId, rect: Rect, x: f32, y: f32, unit: Unit) -> (usize, usize) {
        let at = self.index_at(node, rect, x, y);
        if unit == Unit::Char {
            return (at, at);
        }
        let text: Vec<char> = self.text_value(node).chars().collect();
        if self.bulleted(node) || (unit == Unit::Paragraph && self.kind(node) == Some(NodeKind::TextField)) {
            return (0, text.len());
        }
        // The character under the pointer, which is the one before the nearest
        // place when that's on the character's far side.
        let on = if unit == Unit::Word && self.before_index(node, rect, x, y, at) {
            at.saturating_sub(1)
        } else {
            at
        };
        let (start, end) = line_around(&text, on);
        if unit == Unit::Paragraph {
            return (start, end);
        }
        let (a, b) = word_around(&text[start..end], on - start);
        (start + a, start + b)
    }

    /// Whether (`x`, `y`) in text widget `node`, at `rect`, comes before where
    /// character `index` is drawn: left of it, or on a row above.
    fn before_index(&mut self, node: NodeId, rect: Rect, x: f32, y: f32, index: usize) -> bool {
        let text = self.shown_text(node, &self.text_value(node));
        let font = self.font_of(node);
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let (pad_l, pad_r) = self.text_pad(node);
        let width = multiline.then_some((rect.w - pad_l - pad_r).max(1.0));
        let p = &self.scene.node(node).expect("exists").props;
        let (scroll_x, scroll_y) = (num(p, "_scroll_x", 0.0), num(p, "_scroll", 0.0));
        let (cx, cy, _) = self.layout.caret_at(node, &text, &font, width, index);
        // In the padding above or left of the text is on its first row or character.
        let row_above = multiline && (y - (rect.y + 6.0 - scroll_y)).max(0.0) < cy;
        row_above || (x - (rect.x + pad_l) + scroll_x).max(0.0) < cx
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
        let asked = match asked {
            Asked::Find { text, at } => return self.find_in_page(node, text, at),
            Asked::Rich(v) => return self.change_document(node, &v),
            Asked::Typing(v) => return self.type_as(node, &v),
            Asked::Reveal(v) => return self.reveal_on_canvas(node, &v),
            other => other,
        };
        let keyed_list = asked == Asked::Focus && (self.scroll_keys(node) || self.selectable(node).is_some());
        let canvas = asked == Asked::Focus && self.kind(node) == Some(NodeKind::Canvas);
        let surface =
            asked == Asked::Focus && self.kind(node) == Some(NodeKind::Surface) && !self.inert(node);
        if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea))
            && !keyed_list
            && !canvas
            && !surface
        {
            return;
        }
        match asked {
            Asked::Select(anchor, caret) => {
                self.leave_things(node);
                self.enter_words(node);
                self.edit(node, |e| {
                    e.select_range(anchor, caret);
                    None
                });
            }
            Asked::Undoable(sets) => self.histories.entry(node).or_default().add(sets),
            Asked::Find { .. } | Asked::Rich(_) | Asked::Typing(_) | Asked::Reveal(_) => {}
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
        if self.is_bare(node) {
            return self.show_document(node);
        }
        let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else { return };
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let font = self.font_of(node);
        let (pad_l, pad_r) = self.text_pad(node);
        let inner_w = (rect.w - pad_l - pad_r).max(1.0);
        let width = multiline.then_some(inner_w);
        let shown = self.shown_text(node, e.text());
        let (cx, cy, ch) = self.layout.caret_at(node, &shown, &font, width, e.caret());
        // (A document's is drawn with it, as far as it shows.)
        let sel: Vec<Value> = e
            .selection()
            .filter(|_| self.layout.flow(node).is_none())
            .map(|(a, b)| self.layout.selection_rects(node, &shown, &font, width, a, b))
            .unwrap_or_default()
            .into_iter()
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        let mut changes = json!({"_caret": [cx, cy, ch], "_sel": sel});
        if multiline {
            let inner_h = (rect.h - 8.0).max(1.0);
            let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll", 0.0);
            // A document's caret has a little of what's round it shown too, and one
            // that isn't laid out yet has no top to be scrolled past.
            let (cy, ch, inner_h) = match self.layout.flow(node) {
                Some(_) if rect.h < 3.0 * ch.min(TALL_ROW) => (0.0, 0.0, 1.0),
                Some(flow) => flow.round_caret(cy, ch, inner_h),
                None => (cy, ch, inner_h),
            };
            let to = if cy < scrolled {
                cy
            } else if cy + ch > scrolled + inner_h {
                cy + ch - inner_h
            } else {
                scrolled
            };
            changes["_scroll"] = json!(if self.fits(node) { 0.0 } else { to.max(0.0) });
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
        if multiline {
            self.show_document(node);
            self.show_gutter(node);
            self.show_tasks(node);
            self.show_brackets(node);
            self.show_words_caret(node, (cx + pad_l, cy + crate::draw::AREA_TOP, ch));
        }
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
        let ranges = self.marked(node, name);
        if ranges.is_empty() {
            return Some(Vec::new());
        }
        let rect = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node))?;
        let font = self.font_of(node);
        let (pad_l, pad_r) = self.text_pad(node);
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

    /// The stretches of text area `node` its app has marked (`marks`), in characters.
    fn marked(&self, node: NodeId, name: &str) -> Vec<(usize, usize)> {
        let marks = self.prop(node, name).and_then(Value::as_array).into_iter().flatten();
        let at = |r: &Value, i: usize| Some(r.as_array()?.get(i)?.as_u64()? as usize);
        marks.filter_map(|r| Some((at(r, 0)?, at(r, 1)?))).collect()
    }

    /// The mark at (`x`, `y`) in text area `node`, if its app has a menu for marks.
    pub(super) fn mark_at(&mut self, node: NodeId, x: f32, y: f32) -> Option<Mark> {
        self.prop(node, "mark_menu").filter(|v| !v.is_null())?;
        if self.read_only(node) {
            return None;
        }
        let rect = self.scene.screen_rects().get(&node)?.0;
        let (x, y) = self.local(node, x, y);
        let at = self.index_at(node, rect, x, y);
        // The nearest place may be past the letter that's under the pointer.
        let on = if self.before_index(node, rect, x, y, at) { at.checked_sub(1)? } else { at };
        let (from, to) = self.marked(node, "marks").into_iter().find(|&(a, b)| a <= on && on < b)?;
        Some(Mark { node, from, to })
    }

    /// The user's edit `s` of `node`'s document moves its marks along with their
    /// words, until its app says where they are now.
    pub(super) fn move_marks(&mut self, node: NodeId, s: &Splice) {
        let marks = self.marked(node, "marks");
        let (end, added) = (s.at + s.delete, s.insert.chars().count());
        let moved: Vec<(usize, usize)> = marks
            .iter()
            .filter(|&&(a, b)| b <= s.at || a >= end)
            .map(|&(a, b)| if a >= end { (a - s.delete + added, b - s.delete + added) } else { (a, b) })
            .collect();
        if moved != marks {
            self.set(node, json!({"marks": moved}));
        }
    }

    /// The room left and right of text widget `node`'s text (see `draw::text_pad`).
    pub(super) fn text_pad(&self, node: NodeId) -> (f32, f32) {
        let props = self.scene.node(node).map(|n| &n.props);
        crate::draw::text_pad(&self.scene.style(node), props.unwrap_or(&Props::new()))
    }

    /// Put text area `node`'s line numbers on screen, with `lineNumbers`: how
    /// wide they are, and the top and number of each paragraph that shows
    /// (`_gutter`, which the text moves right for). A wrapped paragraph shows
    /// one number, on its first row. The caret's is drawn brighter.
    pub(super) fn show_gutter(&mut self, node: NodeId) {
        let on = self.kind(node) == Some(NodeKind::TextArea)
            && self.prop(node, "lineNumbers").and_then(Value::as_bool) == Some(true);
        let gutter = if on { self.gutter(node) } else { None };
        let gutter = gutter.unwrap_or(Value::Null);
        if self.prop(node, "_gutter").cloned().unwrap_or(Value::Null) != gutter {
            self.set(node, json!({"_gutter": gutter}));
        }
    }

    /// What [`Desktop::show_gutter`] shows, or None before `node` is laid out.
    fn gutter(&mut self, node: NodeId) -> Option<Value> {
        let rect = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node))?;
        let text = self.text_value(node);
        let font = self.font_of(node);
        let lines = text.matches('\n').count() + 1;
        // Room for the longest number, two digits at least, and a gap before the text.
        let digits = lines.to_string().len().max(2) as f32;
        let w = (digits * self.layout.cell(&font).0 + 16.0).ceil();
        let (pad_l, pad_r) = crate::draw::field_pad(&self.scene.style(node));
        let width = Some((rect.w - pad_l - w - pad_r).max(1.0));
        let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll", 0.0);
        let view = (rect.h - 8.0).max(1.0);
        let rows: Vec<Value> = self
            .layout
            .paragraph_tops(node, &text, &font, width, scrolled - 2.0, scrolled + view)
            .into_iter()
            .map(|(i, top)| json!([top, i + 1]))
            .collect();
        let caret = self.edits.get(&node).map_or(0, Edit::caret);
        let at = text.chars().take(caret).filter(|&c| c == '\n').count() + 1;
        Some(json!({"w": w, "rows": rows, "at": at}))
    }

    /// Put checkboxes over the tasks that show in Markdown text area `node`
    /// (`_tasks`: each one's place, size, whether it's checked, and the character
    /// its `[ ]` starts at). There, empty or not, it has the text's own `- [ ]`
    /// drawn clear.
    pub(super) fn show_tasks(&mut self, node: NodeId) {
        let on = self.markdown(node) && self.layout.flow(node).is_none();
        let tasks = if on { self.tasks(node) } else { None };
        let tasks = tasks.map_or(Value::Null, Value::Array);
        if self.prop(node, "_tasks").cloned().unwrap_or(Value::Null) != tasks {
            self.set(node, json!({"_tasks": tasks}));
        }
    }

    /// What [`Desktop::show_tasks`] shows, or None before `node` is laid out.
    fn tasks(&mut self, node: NodeId) -> Option<Vec<Value>> {
        let rect = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node))?;
        let text = self.text_value(node);
        let font = self.font_of(node);
        let (pad_l, pad_r) = self.text_pad(node);
        let width = Some((rect.w - pad_l - pad_r).max(1.0));
        let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll", 0.0);
        let view = (scrolled - 2.0, scrolled + (rect.h - 8.0).max(1.0));
        let tasks = self.layout.tasks(node, &text, &font, width, view);
        let boxes = tasks.into_iter().map(|(r, at, checked)| {
            let size = (font.size * 1.15).min(r.h).round();
            json!([r.x + (r.w - size) / 2.0, r.y + (r.h - size) / 2.0, size, checked, at])
        });
        Some(boxes.collect())
    }

    /// Whether `node` is a text area of Markdown.
    fn markdown(&self, node: NodeId) -> bool {
        self.kind(node) == Some(NodeKind::TextArea)
            && self.prop(node, "secret").and_then(Value::as_bool) != Some(true)
            && self.scene.node(node).and_then(|n| Syntax::of(&n.props)) == Some(Syntax::Markdown)
    }

    /// The character the task whose checkbox is at (`x`, `y`) in text area `node`,
    /// at `rect`, has its `[ ]` at. None where it can't be changed.
    pub(super) fn task_at(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<usize> {
        let tasks = self.prop(node, "_tasks")?.as_array()?;
        if self.read_only(node) {
            return None;
        }
        let scrolled = num(&self.scene.node(node)?.props, "_scroll", 0.0);
        let (left, top) = (rect.x + self.text_pad(node).0, rect.y + 6.0 - scrolled);
        tasks.iter().find_map(|t| {
            let n = |i: usize| t.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let area = Rect { x: left + n(0), y: top + n(1), w: n(2), h: n(2) }.expand(3.0);
            area.contains(x, y).then(|| t.get(4)?.as_u64()).flatten().map(|at| at as usize)
        })
    }

    /// Check or uncheck the task in text area `node` whose `[ ]` is at character
    /// `at`, as a click on its checkbox does. The caret goes to its words.
    pub(super) fn press_task(&mut self, node: NodeId, at: usize) {
        self.set_focus(Some(node));
        self.edit(node, |e| e.toggle_task_at(at));
    }

    /// The focused text area, if it's Markdown that can be changed.
    pub(super) fn task_focus(&self) -> Option<NodeId> {
        self.focus.filter(|&n| self.scene.node(n).is_some() && self.markdown(n) && !self.read_only(n))
    }

    /// The font node `node`'s text is drawn in, from its style and props.
    pub(super) fn font_of(&self, node: NodeId) -> crate::style::Font {
        let props = self.scene.node(node).map(|n| &n.props);
        crate::draw::text_font(&self.scene.style(node), props.unwrap_or(&Props::new()))
    }

    /// A text widget's text as it's drawn and measured: one bullet per character
    /// in a `secret` field, so carets and clicks line up with what's shown.
    pub(super) fn shown_text(&self, node: NodeId, text: &str) -> String {
        if self.bulleted(node) { "•".repeat(text.chars().count()) } else { text.to_owned() }
    }

    /// Whether text widget `node` draws bullets for its text.
    fn bulleted(&self, node: NodeId) -> bool {
        self.scene.node(node).is_some_and(|n| crate::draw::bulleted(&n.props))
    }

    /// Whether (`x`, `y`) in text widget `node`, at `rect`, is on the button that shows
    /// a password.
    pub(super) fn on_show_button(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> bool {
        self.kind(node) == Some(NodeKind::TextField)
            && self
                .scene
                .node(node)
                .and_then(|n| crate::draw::show_button(rect, &n.props))
                .is_some_and(|b| b.contains(x, y))
    }

    /// Show what's typed in password field `node`, or hide it again. The caret stays by
    /// the character it was at. Its text is still kept off the clipboard.
    pub(super) fn press_show_button(&mut self, node: NodeId) {
        let show = self.bulleted(node);
        self.set(node, json!({"_shown": show}));
        self.set_focus(Some(node));
        self.show_caret(node);
    }

    /// The character under (`x`, `y`) in text widget `node`, which is at `rect`.
    pub(super) fn index_at(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) -> usize {
        let text = self.shown_text(node, &self.text_value(node));
        let font = self.font_of(node);
        let p = &self.scene.node(node).expect("exists").props;
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let (pad_l, pad_r) = self.text_pad(node);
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

    /// Undo, redo, cut, copy, paste or select all in text widget `node`.
    pub(super) fn text_edit(&mut self, node: NodeId, cmd: EditCmd) {
        match cmd {
            // Bound fields: db keeps their changes.
            EditCmd::Undo => self.undo_text(node, false),
            EditCmd::Redo => self.undo_text(node, true),
            EditCmd::SelectAll => self.edit(node, |e| {
                e.select_all();
                None
            }),
            // A secret field's text never goes on the clipboard.
            // Nor is there anything to take out of, or put in, text that's only shown.
            EditCmd::Cut | EditCmd::Paste if self.read_only(node) => {}
            EditCmd::Copy | EditCmd::Cut
                if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) => {}
            EditCmd::Copy => {
                let text = self.edits.get(&node).map(Edit::selected_text).unwrap_or_default();
                if !text.is_empty() {
                    self.copy(Clipboard::text(text), self.apps.app_of(node).map(str::to_owned).as_deref());
                }
            }
            EditCmd::Cut => {
                let mut cut = None;
                self.edit(node, |e| {
                    let (text, splice) = e.cut()?;
                    cut = Some(text);
                    Some(splice)
                });
                if let Some(text) = cut {
                    self.copy(Clipboard::text(text), self.apps.app_of(node).map(str::to_owned).as_deref());
                }
            }
            // A picture or files go to the app, if it takes pastes here (the
            // Editor puts a picture in the document): a text widget can't. So
            // does styled text, to a field that asks for it (`pasteHtml`: the
            // Editor, in Markdown).
            EditCmd::Paste
                if (self.clipboard.has_items()
                    || (self.clipboard.html.is_some()
                        && self.prop(node, "pasteHtml").and_then(Value::as_bool) == Some(true)))
                    && self.clip_event(Some(node), cmd) => {}
            EditCmd::Paste => {
                let mut text = self.clipboard.text.clone();
                if self.kind(node) != Some(NodeKind::TextArea) {
                    text = text.replace(['\n', '\r'], " ");
                }
                if !text.is_empty() {
                    self.edit(node, |e| Some(e.insert(&text)));
                }
            }
            // Not the widget's: see `speaking`.
            EditCmd::Speak => {}
        }
    }

    /// What Tab types in text area `node`, a level of indent, if it types
    /// indents (its `tabs`: a string, or `true` for a tab); None where Tab
    /// moves the focus.
    pub(super) fn tabs(&self, node: NodeId) -> Option<String> {
        // Read-only text can't be indented, so Tab moves on from it.
        if self.kind(node) != Some(NodeKind::TextArea) || self.read_only(node) {
            return None;
        }
        match self.prop(node, "tabs")? {
            Value::Bool(true) => Some("\t".to_owned()),
            Value::String(s) if !s.is_empty() && s.chars().all(|c| c == ' ' || c == '\t') => Some(s.clone()),
            _ => None,
        }
    }

    /// Whether Tab pressed on `node` goes to its app as a key: the nearest node
    /// listening for its keys says so with `tabKey`.
    pub(super) fn hears_tab(&self, node: NodeId) -> bool {
        self.kind(node) != Some(NodeKind::TextArea)
            && self
                .listener(Some(node), |d, n| d.apps.listens_for_key(n))
                .is_some_and(|n| self.prop(n, "tabKey") == Some(&Value::Bool(true)))
    }

    /// The focused text area, if it's code (it types indents, with `tabs`).
    pub(super) fn code_focus(&self) -> Option<NodeId> {
        self.focus.filter(|&n| self.scene.node(n).is_some() && self.tabs(n).is_some())
    }

    /// Do one of code's editing actions (comments, moving and copying lines,
    /// brackets) in the focused text area, if it's code, or check a task off in one
    /// that's Markdown. None elsewhere, so the
    /// keys go on as typing: Alt-Up is still by paragraphs in other text.
    pub(super) fn code_action(&mut self, action: Standard) -> Option<By> {
        if action == Standard::ToggleCheckbox {
            let node = self.task_focus()?;
            self.edit(node, Edit::toggle_tasks);
            return Some(By::Widget);
        }
        let node = self.code_focus()?;
        let syntax = self.scene.node(node).and_then(|n| Syntax::of(&n.props));
        match action {
            Standard::ToggleComment => {
                let (open, close) = syntax.and_then(Syntax::comment)?;
                self.edit(node, |e| e.toggle_comment(open, close));
            }
            Standard::MoveLineUp => self.edit(node, |e| e.move_lines(true)),
            Standard::MoveLineDown => self.edit(node, |e| e.move_lines(false)),
            Standard::DuplicateLine => self.edit(node, |e| Some(e.duplicate_lines())),
            Standard::GoToBracket => {
                let (_, to) = self.bracket_pair(node)?;
                self.edit(node, |e| {
                    e.select_range(to, to);
                    None
                });
            }
            _ => return None,
        }
        Some(By::Widget)
    }

    /// The bracket by the caret of code area `node` and the one that pairs with
    /// it, past strings and comments. None in a text too long to look through.
    fn bracket_pair(&self, node: NodeId) -> Option<(usize, usize)> {
        let e = self.edits.get(&node)?;
        if e.selection().is_some() || e.text().len() > MAX_BRACKET_SCAN {
            return None;
        }
        let chars: Vec<char> = e.text().chars().collect();
        let syntax = self.scene.node(node).and_then(|n| Syntax::of(&n.props));
        let quoted = syntax.and_then(|s| s.quoted(e.text())).unwrap_or_default();
        let skip = |i: usize| quoted.get(i).copied().unwrap_or(false);
        crate::textedit::bracket_pair(&chars, e.caret(), &skip)
    }

    /// Outline the bracket by code area `node`'s caret and the one it pairs
    /// with (`_brackets`, rectangles drawn round them), or nothing.
    fn show_brackets(&mut self, node: NodeId) {
        let rects = match self.tabs(node).and(self.bracket_pair(node)) {
            Some((a, b)) => self.bracket_rects(node, [a, b]),
            None => Value::Null,
        };
        if self.prop(node, "_brackets").cloned().unwrap_or(Value::Null) != rects {
            self.set(node, json!({"_brackets": rects}));
        }
    }

    fn bracket_rects(&mut self, node: NodeId, at: [usize; 2]) -> Value {
        let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else {
            return Value::Null;
        };
        let font = self.font_of(node);
        let (pad_l, pad_r) = self.text_pad(node);
        let width = Some((rect.w - pad_l - pad_r).max(1.0));
        let text = self.text_value(node);
        let rects: Vec<Value> = at
            .into_iter()
            .flat_map(|i| self.layout.selection_rects(node, &text, &font, width, i, i + 1))
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        Value::Array(rects)
    }

    pub(super) fn text_key(&mut self, node: NodeId, key: Key, typing: Typing) {
        if self.document_key(node, key, typing) {
            return;
        }
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let Typing { extend, word, line, .. } = typing;
        // Emacs keys, as macOS text fields take them.
        if typing.emacs
            && let Key::Char(c) = key
        {
            let moved = |m: Move| {
                move |e: &mut Edit| {
                    e.move_caret(m, extend);
                    None
                }
            };
            let arrow = Typing { extend, ..Typing::default() };
            match c.to_ascii_lowercase() {
                'a' => return self.edit(node, moved(Move::LineStart)),
                'e' => return self.edit(node, moved(Move::LineEnd)),
                'f' => return self.edit(node, moved(Move::Right)),
                'b' => return self.edit(node, moved(Move::Left)),
                'n' => return self.text_key(node, Key::Down, arrow),
                'p' => return self.text_key(node, Key::Up, arrow),
                'd' => return self.edit(node, Edit::delete),
                'h' => return self.edit(node, Edit::backspace),
                // Nothing's cut from read-only text, so nothing's kept either.
                'k' if self.read_only(node) => return,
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
            // Another letter with a command key types nothing (Option-letter types accents).
            Key::Char(_) if typing.command => {}
            Key::Char(c) => self.edit(node, |e| Some(e.insert(&c.to_string()))),
            // In code (`tabs`), Enter keeps the line's indent, and Tab and
            // Shift-Tab indent and outdent.
            Key::Enter if multiline => match self.tabs(node) {
                Some(unit) => {
                    let colon = self.prop(node, "syntax").and_then(Value::as_str) == Some("python");
                    self.edit(node, |e| Some(e.newline(&unit, colon)))
                }
                None => self.edit(node, |e| Some(e.insert("\n"))),
            },
            Key::Tab => {
                if let Some(unit) = self.tabs(node) {
                    self.edit(node, |e| if extend { e.outdent(&unit) } else { e.indent(&unit) });
                }
            }
            Key::Enter => {
                let text = self.text_value(node);
                self.event(node, "submit", json!(text));
            }
            // Command-Backspace deletes to the line's start; Option (or Ctrl) a word.
            Key::Backspace if line => self.edit(node, |e| e.delete_to(Move::LineStart)),
            Key::Backspace if word => self.edit(node, |e| e.delete_to(Move::WordLeft)),
            Key::Backspace => match self.tabs(node) {
                Some(unit) => self.edit(node, |e| e.outdent_back(&unit).or_else(|| e.backspace())),
                None => self.edit(node, Edit::backspace),
            },
            Key::Delete if line => self.edit(node, |e| e.delete_to(Move::LineEnd)),
            Key::Delete if word => self.edit(node, |e| e.delete_to(Move::WordRight)),
            Key::Delete => self.edit(node, Edit::delete),
            // Command-Left and -Right: the line's ends.
            Key::Left => self.edit(node, |e| {
                let m = if line {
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
                let m = if line {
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
                e.move_caret(if typing.whole { Move::Home } else { Move::LineStart }, extend);
                None
            }),
            Key::End => self.edit(node, |e| {
                e.move_caret(if typing.whole { Move::End } else { Move::LineEnd }, extend);
                None
            }),
            // Option-Up and -Down: by paragraph.
            Key::Up if typing.paragraph => self.edit(node, |e| {
                e.move_caret(Move::ParagraphUp, extend);
                None
            }),
            Key::Down if typing.paragraph => self.edit(node, |e| {
                e.move_caret(Move::ParagraphDown, extend);
                None
            }),
            // Command-Up and -Down: the start and end of the text.
            Key::Up if line => self.edit(node, |e| {
                e.move_caret(Move::Home, extend);
                None
            }),
            Key::Down if line => self.edit(node, |e| {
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
                let (pad_l, pad_r) = self.text_pad(node);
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
