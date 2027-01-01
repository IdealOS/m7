//! Read-only text that the pointer selects and Command-C copies: an `html`
//! page's text, and a label (or text node) with `selectable: true`. The
//! selection is the desktop's (`read_sels`); the node shows it as `_sel`
//! rectangles from its top left, with `_sel_for` saying what they were measured
//! against, so a page laid out again or a label resized drops them rather than
//! highlighting the wrong words.

use super::*;
use crate::html::{Item, Join, TextFlow};
use crate::layout::Drawn;

/// How far the pointer moves, pressed on a link, before it selects instead of
/// following the link.
const SELECT_FROM_LINK: f32 = 4.0;

/// A place in read-only text: in a page, a run of its text (an index into the
/// laid-out page's items) and a character in it; in a label, a character of its
/// text (`item` 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) struct Spot {
    pub item: usize,
    pub at: usize,
}

/// What a press and drag selects by: characters, or after a double or triple
/// click, words or paragraphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unit {
    Char,
    Word,
    Paragraph,
}

/// Read-only text's selection: from `anchor` to `caret`, either way round, and
/// what it was measured against (see [`crate::html::selection`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ReadSel {
    pub anchor: Spot,
    pub caret: Spot,
    pub shape: [f64; 2],
}

impl ReadSel {
    fn ends(&self) -> (Spot, Spot) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.caret
    }
}

/// The last press on text (read-only, or a text field's or area's), for double
/// and triple clicks: the node, where, how many presses in a row, and when.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextClick {
    node: NodeId,
    at: (f32, f32),
    count: u8,
    pub when: Instant,
}

impl Desktop {
    /// Whether `node` is read-only text the pointer selects: a page, or a
    /// label or text node with `selectable: true` that isn't cut short.
    pub(super) fn reads(&self, node: NodeId) -> bool {
        match self.kind(node) {
            Some(NodeKind::Html) => true,
            Some(NodeKind::Label | NodeKind::Text) => {
                self.prop(node, "selectable") == Some(&Value::Bool(true))
                    && self.prop(node, "truncate") != Some(&Value::Bool(true))
            }
            _ => false,
        }
    }

    /// The selectable label (or text node) under (`x`, `y`) in `root`.
    pub(super) fn selectable_label_at(&self, root: NodeId, x: f32, y: f32) -> Option<NodeId> {
        self.scene.hit(root, x, y, |id| {
            matches!(self.kind(id), Some(NodeKind::Label | NodeKind::Text)) && self.reads(id)
        })
    }

    /// What a selection in `node` is measured against now: a page's width and
    /// number of items, a label's width and length.
    pub(super) fn read_shape(&self, node: NodeId) -> Option<[f64; 2]> {
        if self.kind(node)? == NodeKind::Html {
            let laid = self.scene.html_laid(node)?;
            return Some([laid.width as f64, laid.items.len() as f64]);
        }
        let rect = self.scene.screen_rects().get(&node)?.0;
        Some(crate::draw::label_shape(&self.scene.node(node)?.props, rect))
    }

    /// `node`'s selection, if it still fits what's drawn.
    pub(super) fn read_sel(&self, node: NodeId) -> Option<ReadSel> {
        let sel = *self.read_sels.get(&node)?;
        (self.read_shape(node) == Some(sel.shape)).then_some(sel)
    }

    /// Whether `node` has text selected.
    pub(super) fn has_read_selection(&self, node: NodeId) -> bool {
        self.read_sel(node).is_some_and(|s| !s.is_empty())
    }

    /// Label `node`'s text as it's drawn `width` wide.
    fn drawn_label(&self, node: NodeId, width: f32) -> Option<Drawn> {
        let p = &self.scene.node(node)?.props;
        let (text, runs) = match p.get("runs").and_then(|v| crate::rich::parse(v, |_| None)) {
            Some((text, runs)) => (text, Some(runs)),
            None => (crate::draw::label_text(p), None),
        };
        Some(Drawn {
            text,
            font: self.font_of(node),
            width: (width > 0.0).then_some(width),
            align: crate::draw::align_of(p),
            runs,
        })
    }

    /// The place in read-only text `node`, drawn at `rect`, nearest (`x`, `y`).
    fn spot_at(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<Spot> {
        let (x, y) = (x - rect.x, y - rect.y);
        if self.kind(node) != Some(NodeKind::Html) {
            let drawn = self.drawn_label(node, rect.w)?;
            return Some(Spot { item: 0, at: self.layout.drawn_index_at(&drawn, x, y) });
        }
        let laid = self.scene.html_laid(node)?;
        let item = nearest_run(&laid.items, x, y)?;
        let Item::Text { rect: r, text, font, .. } = &laid.items[item] else { return None };
        let drawn = run(text, font, r);
        let (rx, ry) = (x - r.x, r.h / 2.0);
        Some(Spot { item, at: self.layout.drawn_index_at(&drawn, rx, ry) })
    }

    /// The rectangles of `a..b` in read-only text `node`, drawn `width` wide,
    /// from its top left.
    pub(super) fn read_rects(&mut self, node: NodeId, width: f32, a: Spot, b: Spot) -> Vec<Rect> {
        if a >= b {
            return Vec::new();
        }
        if self.kind(node) != Some(NodeKind::Html) {
            let Some(drawn) = self.drawn_label(node, width) else { return Vec::new() };
            return self.layout.drawn_rects(&drawn, a.at, b.at);
        }
        let Some(laid) = self.scene.html_laid(node) else { return Vec::new() };
        let mut out: Vec<Rect> = Vec::new();
        for (i, item) in laid.items.iter().enumerate().take(b.item + 1).skip(a.item) {
            let Item::Text { rect: r, text, font, .. } = item else { continue };
            let len = text.chars().count();
            let from = if i == a.item { a.at } else { 0 };
            let to = if i == b.item { b.at.min(len) } else { len };
            if from >= to {
                continue;
            }
            let boxes = if from == 0 && to == len {
                // All of it: as wide as layout measured it, with no shaping.
                vec![Rect { w: (r.w - font.size).max(0.0), ..*r }]
            } else {
                let drawn = run(text, font, r);
                let boxes = self.layout.drawn_rects(&drawn, from, to);
                boxes.into_iter().map(|s| Rect { x: r.x + s.x, y: r.y + s.y, ..s }).collect()
            };
            // Runs on one line leave the spaces between them out: close the gap.
            if let (Some(last), Some(next)) = (out.last_mut(), boxes.first()) {
                let gap = next.x - (last.x + last.w);
                if (next.y - last.y).abs() < last.h / 2.0 && gap > 0.0 && gap < font.size * 1.5 {
                    last.w = next.x - last.x;
                }
            }
            out.extend(boxes);
        }
        out
    }

    /// The text from `a` to `b` in read-only text `node`: a page's runs joined
    /// with spaces where lines wrap and new lines between blocks.
    fn read_text(&self, node: NodeId, a: Spot, b: Spot) -> String {
        if a >= b {
            return String::new();
        }
        if self.kind(node) != Some(NodeKind::Html) {
            let p = self.scene.node(node).map(|n| &n.props);
            let text = p.map(crate::draw::label_text).unwrap_or_default();
            return text.chars().skip(a.at).take(b.at - a.at).collect();
        }
        let Some(laid) = self.scene.html_laid(node) else { return String::new() };
        let mut flow = None;
        let mut out = String::new();
        let mut last: Option<usize> = None;
        for (i, item) in laid.items.iter().enumerate().take(b.item + 1).skip(a.item) {
            let Item::Text { text, .. } = item else { continue };
            let Some(source) = laid.source(i) else { continue };
            // What layout adds (a list's bullets and numbers) isn't copied.
            let generated = laid.doc.nodes.get(source as usize).is_none_or(|n| {
                !matches!(n.kind, simplehtml::Kind::Text(_) | simplehtml::Kind::Placeholder(_))
            });
            let len = text.chars().count();
            let from = if i == a.item { a.at } else { 0 };
            let to = if i == b.item { b.at.min(len) } else { len };
            if from >= to || generated {
                continue;
            }
            if let Some(prev) = last {
                let flow = flow.get_or_insert_with(|| TextFlow::of(&laid.doc, laid.doc.band(laid.width)));
                match join(flow, laid, prev, i) {
                    Join::Line => {
                        let trimmed = out.trim_end_matches([' ', '\t']).len();
                        out.truncate(trimmed);
                        out.push('\n');
                    }
                    Join::Space
                        if !out.ends_with(char::is_whitespace) && !text.starts_with(char::is_whitespace) =>
                    {
                        out.push(' ')
                    }
                    _ => {}
                }
            }
            let piece: String = text.chars().skip(from).take(to - from).collect();
            if out.ends_with('\n') {
                out.push_str(piece.trim_start());
            } else {
                out.push_str(&piece);
            }
            last = Some(i);
        }
        out
    }

    /// The word, or with `paragraph`, the paragraph, round `spot` in `node`.
    fn unit_around(&self, node: NodeId, spot: Spot, unit: Unit) -> (Spot, Spot) {
        if unit == Unit::Char {
            return (spot, spot);
        }
        if self.kind(node) != Some(NodeKind::Html) {
            let p = self.scene.node(node).map(|n| &n.props);
            let text: Vec<char> = p.map(crate::draw::label_text).unwrap_or_default().chars().collect();
            let (a, b) = match unit {
                Unit::Word => word_around(&text, spot.at),
                _ => line_around(&text, spot.at),
            };
            return (Spot { item: 0, at: a }, Spot { item: 0, at: b });
        }
        let Some(laid) = self.scene.html_laid(node) else { return (spot, spot) };
        let Some(Item::Text { text, .. }) = laid.items.get(spot.item) else { return (spot, spot) };
        if unit == Unit::Word {
            let chars: Vec<char> = text.chars().collect();
            let (a, b) = word_around(&chars, spot.at);
            return (Spot { item: spot.item, at: a }, Spot { item: spot.item, at: b });
        }
        // A paragraph: the runs either side with no new line between them.
        let flow = TextFlow::of(&laid.doc, laid.doc.band(laid.width));
        let texts: Vec<usize> = laid
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| matches!(i, Item::Text { .. }))
            .map(|(n, _)| n)
            .collect();
        let Some(k) = texts.iter().position(|&n| n == spot.item) else { return (spot, spot) };
        let breaks = |k: usize| join(&flow, laid, texts[k], texts[k + 1]) == Join::Line;
        let mut first = k;
        while first > 0 && !breaks(first - 1) {
            first -= 1;
        }
        let mut last = k;
        while last + 1 < texts.len() && !breaks(last) {
            last += 1;
        }
        let len = match &laid.items[texts[last]] {
            Item::Text { text, .. } => text.chars().count(),
            _ => 0,
        };
        (Spot { item: texts[first], at: 0 }, Spot { item: texts[last], at: len })
    }

    /// Select `anchor` to `caret` in read-only text `node`, and show it.
    fn set_read_sel(&mut self, node: NodeId, anchor: Spot, caret: Spot) {
        let Some(shape) = self.read_shape(node) else { return };
        let sel = ReadSel { anchor, caret, shape };
        self.read_sels.insert(node, sel);
        let width = if self.kind(node) == Some(NodeKind::Html) {
            shape[0] as f32
        } else {
            self.scene.screen_rects().get(&node).map_or(0.0, |r| r.0.w)
        };
        let (a, b) = sel.ends();
        let rects: Vec<Value> =
            self.read_rects(node, width, a, b).into_iter().map(|r| json!([r.x, r.y, r.w, r.h])).collect();
        self.set(node, json!({"_sel": rects, "_sel_for": shape}));
    }

    /// What a press at (`x`, `y`) on text `node` selects by: words if it's the
    /// second there in a row, paragraphs if it's the third, else characters.
    pub(super) fn click_unit(&mut self, node: NodeId, x: f32, y: f32) -> Unit {
        let now = Instant::now();
        let count = match self.text_click {
            Some(c)
                if c.node == node
                    && now.duration_since(c.when) < DOUBLE_CLICK
                    && (c.at.0 - x).abs().max((c.at.1 - y).abs()) < SELECT_FROM_LINK =>
            {
                c.count % 3 + 1
            }
            _ => 1,
        };
        self.text_click = Some(TextClick { node, at: (x, y), count, when: now });
        match count {
            2 => Unit::Word,
            3 => Unit::Paragraph,
            _ => Unit::Char,
        }
    }

    /// A press at (`x`, `y`) on read-only text `node`, drawn at `rect`, on
    /// link `link` if it's on one: it puts the keyboard there and starts
    /// selecting (by words after a double click, paragraphs after a triple).
    /// Shift extends the selection there is. A press on a link that isn't
    /// dragged follows it when let go.
    pub(super) fn press_read(&mut self, node: NodeId, rect: Rect, x: f32, y: f32, link: Option<usize>) {
        self.set_focus(Some(node));
        if self.kind(node) == Some(NodeKind::Html) {
            self.set(node, json!({"_link": link}));
        }
        let Some(spot) = self.spot_at(node, rect, x, y) else { return };
        let unit = self.click_unit(node, x, y);
        self.read_goal = None;
        let held = self.read_sel(node).filter(|_| self.seat.mods().shift && unit == Unit::Char);
        let origin = match held {
            Some(s) => {
                self.set_read_sel(node, s.anchor, spot);
                (s.anchor, s.anchor)
            }
            None => {
                let (a, b) = self.unit_around(node, spot, unit);
                self.set_read_sel(node, a, b);
                (a, b)
            }
        };
        self.drag = Some(Drag::ReadText {
            node,
            link: link.filter(|_| unit == Unit::Char),
            from: (x, y),
            unit,
            origin,
        });
    }

    /// The pointer moved to (`x`, `y`) while selecting read-only text `node`.
    pub(super) fn drag_read(&mut self, node: NodeId, x: f32, y: f32, unit: Unit, origin: (Spot, Spot)) {
        let Some(rect) = self.scene.screen_rects().get(&node).map(|r| r.0) else { return };
        let (x, y) = self.local(node, x, y);
        let Some(spot) = self.spot_at(node, rect, x, y) else { return };
        // A drag isn't a click: a press after it starts afresh.
        self.text_click = None;
        let (a, b) = self.unit_around(node, spot, unit);
        if spot < origin.0 {
            self.set_read_sel(node, origin.1, a);
        } else {
            self.set_read_sel(node, origin.0, b.max(origin.1));
        }
    }

    /// Whether the pointer pressed at `from` and now at (`x`, `y`) has moved
    /// far enough off a link to select instead.
    pub(super) fn left_link(from: (f32, f32), x: f32, y: f32) -> bool {
        (x - from.0).abs().max((y - from.1).abs()) > SELECT_FROM_LINK
    }

    /// The text selected in read-only text `node`.
    pub(super) fn read_selected_text(&self, node: NodeId) -> Option<String> {
        let (a, b) = self.read_sel(node)?.ends();
        Some(self.read_text(node, a, b))
    }

    /// Put what's selected in read-only text `node` on the clipboard.
    pub(super) fn copy_read(&mut self, node: NodeId) {
        let Some(sel) = self.read_sel(node) else { return };
        let (a, b) = sel.ends();
        let text = self.read_text(node, a, b);
        if !text.is_empty() {
            // A page's text is styled: it goes as HTML too, for a target that
            // shows it (the Editor), with its plain text for the rest.
            let html = match self.kind(node) {
                Some(NodeKind::Html) => {
                    self.scene.html_laid(node).and_then(|laid| super::richcopy::selection_html(laid, a, b))
                }
                _ => None,
            };
            let clip = Clipboard { html, ..Clipboard::text(text) };
            self.copy(clip, self.apps.app_of(node).map(str::to_owned).as_deref());
        }
    }

    /// Select all of read-only text `node`.
    pub(super) fn select_all_read(&mut self, node: NodeId) {
        let ends = if self.kind(node) == Some(NodeKind::Html) {
            let Some(laid) = self.scene.html_laid(node) else { return };
            let is_text = |item: &Item| matches!(item, Item::Text { .. });
            let Some(first) = laid.items.iter().position(is_text) else { return };
            let last = laid.items.iter().rposition(is_text).unwrap_or(first);
            (Spot { item: first, at: 0 }, Spot { item: last, at: laid_len(&laid.items[last]) })
        } else {
            let p = self.scene.node(node).map(|n| &n.props);
            let len = p.map(crate::draw::label_text).unwrap_or_default().chars().count();
            (Spot::default(), Spot { item: 0, at: len })
        };
        self.set_read_sel(node, ends.0, ends.1);
        self.tell_selection(node);
    }

    /// Tells the app an `html` page `node` belongs to what's selected in it
    /// (`{"text": ...}`, or `null` for nothing), if it asked (its
    /// `selectEvents` prop, which the SDK sets for `onSelect`), once the
    /// selection settles:
    /// the pointer let go, all selected, the selection moved with the keys or
    /// dropped. Only when that's changed since it was last told.
    pub(super) fn tell_selection(&mut self, node: NodeId) {
        let asked = self.prop(node, "selectEvents").and_then(Value::as_bool) == Some(true);
        if self.kind(node) != Some(NodeKind::Html) || !asked {
            return;
        }
        let text = match self.read_sel(node) {
            Some(sel) if !sel.is_empty() => {
                let (a, b) = sel.ends();
                self.read_text(node, a, b)
            }
            _ => String::new(),
        };
        if self.told_selection.get(&node).map_or(text.is_empty(), |t| *t == text) {
            return;
        }
        let value = if text.is_empty() { Value::Null } else { json!({ "text": text }) };
        // Few pages are ever selected in: forget those that are gone here.
        let scene = &self.scene;
        self.told_selection.retain(|n, _| scene.node(*n).is_some());
        self.told_selection.insert(node, text);
        self.event(node, "select", value);
    }

    /// A key typed while read-only text `node` has the keyboard. Whether it was used.
    pub(super) fn read_key(&mut self, node: NodeId, key: Key, typing: Typing) -> bool {
        let used = typing.extend
            && matches!(key, Key::Left | Key::Right | Key::Up | Key::Down)
            && self.extend_read(node, key, typing.word);
        if used {
            self.tell_selection(node);
        }
        used
    }

    /// Shift and an arrow key in read-only text `node`: the selection's moving
    /// end (the caret a click leaves) goes a character left or right (a word,
    /// with `by_word`), or a line up or down, and stays in view. With nothing
    /// selected it starts from the top of a page. Whether it was used.
    fn extend_read(&mut self, node: NodeId, key: Key, by_word: bool) -> bool {
        let html = self.kind(node) == Some(NodeKind::Html);
        let (anchor, caret) = match self.read_sel(node) {
            Some(s) => (s.anchor, s.caret),
            None if html => {
                let Some(laid) = self.scene.html_laid(node) else { return false };
                let Some(first) = laid.items.iter().position(|i| matches!(i, Item::Text { .. })) else {
                    return false;
                };
                let start = Spot { item: first, at: 0 };
                (start, start)
            }
            None => (Spot::default(), Spot::default()),
        };
        if matches!(key, Key::Left | Key::Right) {
            self.read_goal = None;
        }
        let moved = if html {
            self.moved_in_page(node, caret, key, by_word)
        } else {
            let p = self.scene.node(node).map(|n| &n.props);
            let text: Vec<char> = p.map(crate::draw::label_text).unwrap_or_default().chars().collect();
            let at = match key {
                Key::Left if by_word => word_back(&text, caret.at),
                Key::Right if by_word => word_on(&text, caret.at),
                Key::Left => caret.at.saturating_sub(1),
                Key::Right => (caret.at + 1).min(text.len()),
                // A label's lines: up to the start, down to the end.
                Key::Up => 0,
                _ => text.len(),
            };
            Some(Spot { item: 0, at })
        };
        let Some(caret) = moved else { return true };
        self.set_read_sel(node, anchor, caret);
        if html && let Some(r) = self.caret_rect(node, caret) {
            self.reveal_in_scroll(node, r.y, r.y + r.h, false);
        }
        true
    }

    /// Where `caret` in page `node` goes for an arrow key: along its run of
    /// text and on to the next or last, or to the nearest place a line up or
    /// down.
    fn moved_in_page(&mut self, node: NodeId, caret: Spot, key: Key, by_word: bool) -> Option<Spot> {
        let laid = self.scene.html_laid(node)?.clone();
        let text_of = |i: usize| match &laid.items[i] {
            Item::Text { text, .. } => Some(text.chars().collect::<Vec<char>>()),
            _ => None,
        };
        let texts: Vec<usize> =
            (0..laid.items.len()).filter(|&i| matches!(laid.items[i], Item::Text { .. })).collect();
        let k = texts.iter().position(|&i| i == caret.item)?;
        let chars = text_of(caret.item)?;
        match key {
            Key::Right if caret.at < chars.len() => {
                let at = if by_word { word_on(&chars, caret.at) } else { caret.at + 1 };
                Some(Spot { item: caret.item, at })
            }
            Key::Right => texts.get(k + 1).map(|&i| Spot { item: i, at: 0 }).or(Some(caret)),
            Key::Left if caret.at > 0 => {
                let at = if by_word { word_back(&chars, caret.at) } else { caret.at - 1 };
                Some(Spot { item: caret.item, at })
            }
            Key::Left => match k.checked_sub(1) {
                Some(j) => Some(Spot { item: texts[j], at: text_of(texts[j])?.len() }),
                None => Some(caret),
            },
            _ => {
                // A line up or down, at the x the caret had before it went
                // up or down, as an editor keeps it.
                let r = self.caret_rect(node, caret)?;
                let x = match self.read_goal {
                    Some((n, x)) if n == node => x,
                    _ => r.x,
                };
                self.read_goal = Some((node, x));
                let y = if key == Key::Up { r.y - r.h / 2.0 } else { r.y + r.h * 1.5 };
                if y < 0.0 {
                    return Some(Spot { item: texts[0], at: 0 });
                }
                let page = Rect { x: 0.0, y: 0.0, w: laid.width, h: 0.0 };
                let spot = self.spot_at(node, page, x, y)?;
                // Past the last line: the end of the page.
                let last = *texts.last()?;
                match (&laid.items[last], key) {
                    (Item::Text { rect, .. }, Key::Down) if y > rect.y + rect.h => {
                        Some(Spot { item: last, at: text_of(last)?.len() })
                    }
                    _ => Some(spot),
                }
            }
        }
    }

    /// The caret's rectangle at `spot` in page `node`, from its top left: as
    /// high as its run, nothing wide.
    fn caret_rect(&mut self, node: NodeId, spot: Spot) -> Option<Rect> {
        let laid = self.scene.html_laid(node)?;
        let Item::Text { rect, .. } = laid.items.get(spot.item)? else { return None };
        let r = *rect;
        let width = laid.width;
        if spot.at == 0 {
            return Some(Rect { w: 0.0, ..r });
        }
        let before = self.read_rects(node, width, Spot { item: spot.item, at: 0 }, spot);
        let end = before.last().map_or(r.x, |b| b.x + b.w);
        Some(Rect { x: end, w: 0.0, ..r })
    }

    /// Whether (`x`, `y`) in `root` is over a link in a page that a click
    /// follows: not a `<details>`'s summary or a button, which are pressed.
    pub(super) fn over_link(&self, root: NodeId, x: f32, y: f32) -> bool {
        use simplehtml::layout::{COMMAND, TOGGLE};
        let Some(node) = self.scene.hit(root, x, y, |id| self.kind(id) == Some(NodeKind::Html)) else {
            return false;
        };
        let Some(rect) = self.scene.screen_rects().get(&node).map(|r| r.0) else { return false };
        let (x, y) = self.local(node, x, y);
        let laid = self.scene.html_laid(node);
        self.html_link_at(node, rect, x, y)
            .and_then(|i| laid?.links.get(i))
            .is_some_and(|l| l.link != TOGGLE && l.link != COMMAND)
    }

    /// Whether (`x`, `y`) in `root` is over text the pointer selects or edits
    /// (but not a page's link), for the I-beam.
    pub(super) fn over_text(&self, root: NodeId, x: f32, y: f32) -> bool {
        let Some(node) = self.scene.hit(root, x, y, |id| {
            matches!(self.kind(id), Some(NodeKind::TextField | NodeKind::TextArea)) || self.reads(id)
        }) else {
            return false;
        };
        if self.kind(node) != Some(NodeKind::Html) {
            return !self.is_bare(node);
        }
        let Some(rect) = self.scene.screen_rects().get(&node).map(|r| r.0) else { return false };
        let (x, y) = self.local(node, x, y);
        self.html_link_at(node, rect, x, y).is_none()
    }
}

/// An html page's run of text as it's drawn.
fn run(text: &str, font: &crate::style::Font, r: &Rect) -> Drawn {
    Drawn {
        text: text.to_owned(),
        font: font.clone(),
        width: (r.w > 0.0).then_some(r.w),
        align: crate::scene::Align::Left,
        runs: None,
    }
}

/// How many characters a page's item has (none but a run of text has any).
fn laid_len(item: &Item) -> usize {
    match item {
        Item::Text { text, .. } => text.chars().count(),
        _ => 0,
    }
}

/// The run of text in `items` nearest (`x`, `y`): on the line there, or the
/// nearest line, then the nearest along it.
fn nearest_run(items: &[Item], x: f32, y: f32) -> Option<usize> {
    let away = |from: f32, to: f32, v: f32| {
        if v < from {
            from - v
        } else if v > to {
            v - to
        } else {
            0.0
        }
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            Item::Text { rect: r, font, .. } => {
                let right = r.x + (r.w - font.size).max(0.0);
                Some((i, away(r.y, r.y + r.h, y), away(r.x, right, x)))
            }
            _ => None,
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
        .map(|(i, ..)| i)
}

/// What goes between items `a` and then `b` of page `laid`, both runs of text.
pub(super) fn join(flow: &TextFlow, laid: &crate::html::Laid, a: usize, b: usize) -> Join {
    let (Some(Item::Text { rect: ra, font: fa, .. }), Some(Item::Text { rect: rb, .. })) =
        (laid.items.get(a), laid.items.get(b))
    else {
        return Join::Line;
    };
    let same_line = rb.y < ra.y + ra.h / 2.0 && rb.x >= ra.x;
    let joined = match (laid.source(a), laid.source(b)) {
        (Some(na), Some(nb)) if na == nb => {
            if same_line {
                Join::Nothing
            } else {
                Join::Space
            }
        }
        (Some(na), Some(nb)) => flow.join(na, nb, same_line),
        _ => Join::Line,
    };
    // Runs on one line with a gap between them (table cells, say).
    let end = ra.x + (ra.w - fa.size).max(0.0);
    if joined == Join::Nothing && rb.x - end > fa.size * 0.2 { Join::Space } else { joined }
}

/// Where Alt-Right goes from `at` in `text`: past the spaces, then to the end
/// of the word.
fn word_on(text: &[char], at: usize) -> usize {
    let mut i = at;
    while i < text.len() && text[i].is_whitespace() {
        i += 1;
    }
    if i < text.len() {
        i = word_around(text, i).1.max(i + 1);
    }
    i.min(text.len())
}

/// Where Alt-Left goes from `at` in `text`: back over the spaces, then to the
/// start of the word.
fn word_back(text: &[char], at: usize) -> usize {
    let mut i = at.min(text.len());
    while i > 0 && text[i - 1].is_whitespace() {
        i -= 1;
    }
    if i > 0 {
        i = word_around(text, i - 1).0;
    }
    i
}

/// The word round character `at` of `text`: letters and digits together, a
/// run of spaces together, or one other character.
pub(super) fn word_around(text: &[char], at: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let i = at.min(text.len() - 1);
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' || c == '\'' || c == '’' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            3
        }
    };
    let k = class(text[i]);
    if k == 3 {
        return (i, i + 1);
    }
    let mut a = i;
    while a > 0 && class(text[a - 1]) == k {
        a -= 1;
    }
    let mut b = i + 1;
    while b < text.len() && class(text[b]) == k {
        b += 1;
    }
    (a, b)
}

/// The line (between new lines) round character `at` of `text`.
pub(super) fn line_around(text: &[char], at: usize) -> (usize, usize) {
    let at = at.min(text.len());
    let a = text[..at].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    let b = text[at..].iter().position(|&c| c == '\n').map_or(text.len(), |i| at + i);
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_letters_together_and_lines_end_at_new_lines() {
        let t: Vec<char> = "Hello, world's end\nnext".chars().collect();
        assert_eq!(word_around(&t, 1), (0, 5), "Hello");
        assert_eq!(word_around(&t, 5), (5, 6), "the comma alone");
        assert_eq!(word_around(&t, 9), (7, 14), "world's, its apostrophe in it");
        assert_eq!(word_around(&t, 99), (19, 23), "past the end: the last word");
        assert_eq!(line_around(&t, 3), (0, 18));
        assert_eq!(line_around(&t, 20), (19, 23));
        assert_eq!(word_around(&[], 0), (0, 0));
    }
}
