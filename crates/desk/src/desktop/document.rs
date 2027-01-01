//! Text areas that hold a document (`rich`; see [`crate::flow`]): the app's changes to
//! it, the user's, and what of it shows.

use super::*;
use crate::export::{Sheet, Sizes};
use crate::flow::{ColumnEdge, Look, Paper};
use crate::objects;
use crate::scene::Layer;

/// Rows drawn past what's in view, so a scroll has them already.
const MARGIN: f32 = 60.0;
/// How closely where pages with no text are looked at is told, in px.
const LOOKED: f32 = 40.0;

/// The pictures in what shows of a document (a text area's `_document`).
pub(super) fn pictures(shown: Option<&Value>) -> impl Iterator<Item = &str> {
    let list = shown.and_then(|d| d.get("pictures")).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(|p| p.get("blob").and_then(Value::as_str))
}

impl Desktop {
    /// Whether `cmd` in text area `node` is its app's to do: all but selecting, in one
    /// that holds a document.
    pub(super) fn app_edits(&self, node: NodeId, cmd: EditCmd) -> bool {
        self.layout.flow(node).is_some() && !matches!(cmd, EditCmd::SelectAll | EditCmd::Speak)
    }

    /// Whether text area `node` is to be as tall as its document (`fits`): it never
    /// scrolls, and its app hears how tall that is.
    pub(super) fn fits(&self, node: NodeId) -> bool {
        self.prop(node, "fits") == Some(&Value::Bool(true)) && self.layout.flow(node).is_some()
    }

    /// Whether `node` holds pages with no text on them, only what's placed there.
    pub(super) fn is_bare(&self, node: NodeId) -> bool {
        self.layout.flow(node).is_some_and(|f| f.is_bare())
    }

    /// Whether `node` holds a document that can be typed in.
    pub(super) fn edits_document(&self, node: NodeId) -> bool {
        self.layout.flow(node).is_some() && !self.read_only(node)
    }

    /// The app changed `node`'s document: `{rev, at, remove, insert, select}`, as
    /// [`crate::flow::Rich::change`] takes it, and what to select after.
    pub(super) fn change_document(&mut self, node: NodeId, v: &Value) {
        if self.kind(node) != Some(NodeKind::TextArea) {
            return;
        }
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
        let none = Vec::new();
        let insert = v.get("insert").and_then(Value::as_array).unwrap_or(&none);
        let mut select = v.get("select").and_then(Value::as_array).map(|s| {
            let at = |i: usize| s.get(i).and_then(Value::as_u64).unwrap_or(0) as usize;
            [at(0), at(1)]
        });
        let flow = self.layout.flow_or_new(node);
        if !flow.rich.change(n("rev") as u64, (n("at"), n("remove")), insert, select.as_mut()) {
            log::warn!("a document's change came too late to make");
            // The app has made it: it's asked to say the whole again.
            let rev = flow.rich.rev;
            return self.event(node, "lost", json!(rev));
        }
        flow.touch();
        let text = flow.rich.text();
        let e = self.edits.entry(node).or_insert_with(|| {
            let mut e = Edit::new(&text);
            e.select_range(0, 0);
            e
        });
        e.follow(&text);
        if let Some([anchor, caret]) = select {
            e.select_range(anchor, caret);
        }
        self.set(node, json!({"_value": text}));
        if select.is_some() {
            self.show_caret(node);
        } else {
            self.show_document(node);
        }
    }

    /// The address of the link at (`x`, `y`) in `node`'s document, which is at `rect`.
    pub(super) fn document_link(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<String> {
        let links = self.prop(node, "_document")?.get("links")?.as_array()?;
        let scrolled = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let (x, y) = (x - rect.x - self.text_pad(node).0, y - rect.y - crate::draw::AREA_TOP + scrolled);
        let n = |l: &Value, i: usize| l.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let at =
            links.iter().find(|l| Rect { x: n(l, 0), y: n(l, 1), w: n(l, 2), h: n(l, 3) }.contains(x, y))?;
        at.get(4)?.as_str().map(str::to_owned)
    }

    /// The line between a table's columns at (`x`, `y`) in `node`'s document, which is at
    /// `rect`, if it's one to move.
    pub(super) fn table_edge(&self, node: NodeId, rect: Rect, x: f32, y: f32) -> Option<ColumnEdge> {
        let flow = self.layout.flow(node).filter(|_| !self.read_only(node))?;
        let scrolled = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        flow.edge_at(x - rect.x - self.text_pad(node).0, y - rect.y - crate::draw::AREA_TOP + scrolled)
    }

    /// Show `edge` in `node`'s document moved `by` px, until its app says how wide the columns
    /// are; None puts it back.
    pub(super) fn move_table_edge(&mut self, node: NodeId, edge: &ColumnEdge, by: Option<f32>) {
        let zoom = self.layout.flow(node).map_or(1.0, |f| f.zoom());
        let was = self.prop(node, "tables").and_then(|t| t.get(&*edge.table)?.get("columns")).cloned();
        let widths = by
            .zip(was)
            .map(|(by, was)| json!({"table": &*edge.table, "was": was, "columns": edge.moved(by / zoom)}));
        self.set(node, json!({"_table": widths}));
        self.show_document(node);
    }

    /// What's typed next in `node`'s document looks like `look`.
    pub(super) fn type_as(&mut self, node: NodeId, look: &Value) {
        if let Some(flow) = self.layout.flow_mut(node) {
            flow.rich.typing = look.is_object().then(|| std::sync::Arc::new(Look::of(look)));
        }
    }

    /// The user edited `node`'s document, `text` its text now, or with no `splice`
    /// moved about in it.
    pub(super) fn edited_document(&mut self, node: NodeId, splice: Option<Splice>, text: String) {
        let flow = self.layout.flow_mut(node).expect("checked");
        // A look chosen for the next letter is for the one typed there.
        let typing = flow.rich.typing.take();
        // One over a table's cells is one in each.
        if let Some(s) = &splice
            && let Some(each) = flow.rich.apart(s)
        {
            let caret = s.at + s.insert.chars().count();
            let last = each.len();
            for (k, s) in each.into_iter().enumerate() {
                self.spliced(node, &s, typing.clone().filter(|_| k + 1 == last), k + 1 < last, None);
            }
            let text = self.layout.flow_mut(node).expect("checked").rich.text();
            if let Some(e) = self.edits.get_mut(&node) {
                e.set_text(&text);
                e.select_range(caret, caret);
            }
            self.set(node, json!({"_value": text}));
        } else if let Some(s) = splice {
            self.spliced(node, &s, typing, false, Some(text));
        } else if let Some(e) = self.edits.get_mut(&node)
            && e.selection().is_some()
        {
            let (anchor, caret) = (e.anchor(), e.caret());
            let to = flow.rich.widened(anchor, caret);
            if to != (anchor, caret) {
                e.select_range(to.0, to.1);
            }
        }
        self.show_caret(node);
    }

    /// Make edit `s` in `node`'s document and tell its app, which hears if there's `more` of
    /// the same one. `text` is the document's after it, if that's known.
    fn spliced(
        &mut self,
        node: NodeId,
        s: &Splice,
        typing: Option<std::sync::Arc<Look>>,
        more: bool,
        text: Option<String>,
    ) {
        let flow = self.layout.flow_mut(node).expect("checked");
        {
            let look = flow.rich.splice(s, typing);
            flow.touch();
            let text = text.unwrap_or_else(|| flow.rich.text());
            let mut said = json!({
                "at": s.at, "remove": s.delete, "insert": s.insert, "rev": flow.rich.rev, "seen": flow.rich.seen, "look": look.said,
            });
            if more {
                said["more"] = json!(true);
            }
            self.set(node, json!({"_value": text}));
            self.move_marks(node, s);
            self.event(node, "edit", said);
        }
    }

    /// The keys that do something else in a document than in plain text. Whether
    /// `key` was one.
    pub(super) fn document_key(&mut self, node: NodeId, key: Key, typing: Typing) -> bool {
        let Some(flow) = self.layout.flow(node) else { return false };
        let e = self.edits.get(&node).cloned().unwrap_or_default();
        let (at, alone) = (e.caret(), e.selection().is_none());
        let starts = flow.rich.starts_at(at).filter(|_| alone);
        let asks = |key: &str| json!({"key": key, "at": at});
        let extend = typing.extend;
        match key {
            _ if self.read_only(node) && !matches!(key, Key::Up | Key::Down | Key::Home | Key::End) => false,
            // Lists, indents and page breaks are the app's: it says what a level is.
            Key::Backspace if starts.is_some_and(|(_, listed)| listed || flow.rich.breaks_at(at)) => {
                self.event(node, "paragraph", asks("backspace"));
                true
            }
            // A table's cells stay apart.
            Key::Backspace if alone && flow.rich.at_edge(at, false) => true,
            Key::Delete if alone && flow.rich.at_edge(at, true) => true,
            Key::Enter if starts == Some((true, true)) => {
                self.event(node, "paragraph", asks("enter"));
                true
            }
            Key::Tab if extend || flow.rich.has_marker(at) || flow.rich.in_cell(at) || starts.is_some() => {
                self.event(node, "paragraph", asks(if extend { "outdent" } else { "indent" }));
                true
            }
            Key::Tab => {
                self.edit(node, |e| Some(e.insert("\t")));
                true
            }
            // Under a picture, Backspace selects it first.
            Key::Backspace if starts.is_some() && at > 1 && flow.rich.by_picture(at - 1).is_some() => {
                self.edit(node, |e| {
                    e.select_range(at - 2, at - 1);
                    None
                });
                true
            }
            // Text beside a picture goes in a paragraph of its own.
            Key::Char(c) if !typing.command && !typing.emacs && alone => match flow.rich.by_picture(at) {
                Some(true) => {
                    self.edit(node, |e| Some(e.insert(&format!("{c}\n"))));
                    self.edit(node, |e| {
                        e.select_range(at + 1, at + 1);
                        None
                    });
                    true
                }
                Some(false) => {
                    self.edit(node, |e| Some(e.insert(&format!("\n{c}"))));
                    true
                }
                None => false,
            },
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if !typing.line && !typing.paragraph => {
                let view = self.scene.layout_rect(node).map_or(400.0, |r| r.h);
                let page = flow.rows_in(at, view);
                let by = match key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -page,
                    _ => page,
                };
                let (font, width) = (self.font_of(node), self.document_width(node));
                let to = (self.layout.laid_flow(node, &font, width))
                    .map_or(at, |(fonts, flow)| flow.row_step(fonts, at, by));
                self.edit(node, |e| {
                    e.move_caret(Move::To(to), extend);
                    None
                });
                true
            }
            // The row's ends, not the paragraph's.
            Key::Home | Key::End | Key::Left | Key::Right
                if (typing.line || matches!(key, Key::Home | Key::End)) && !typing.whole =>
            {
                let Some((from, to)) = flow.row_ends(at) else { return false };
                let to = if matches!(key, Key::Home | Key::Left) { from } else { to };
                self.edit(node, |e| {
                    e.move_caret(Move::To(to), extend);
                    None
                });
                true
            }
            _ => false,
        }
    }

    fn document_width(&self, node: NodeId) -> Option<f32> {
        let rect = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node))?;
        let (l, r) = self.text_pad(node);
        Some((rect.w - l - r).max(1.0))
    }

    /// Put what shows of `node`'s document on screen, if it holds one (`_document`),
    /// and tell its app which page that is.
    pub(super) fn show_document(&mut self, node: NodeId) {
        if self.layout.flow(node).is_none() {
            return;
        }
        let Some(mut rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else {
            return;
        };
        let fits = self.fits(node);
        let (font, width) = (self.font_of(node), self.document_width(node));
        let p = &self.scene.node(node).expect("exists").props;
        let paper = p.get("pages").and_then(Paper::of);
        let avoid = p.get("avoid").cloned();
        let mut tables = p.get("tables").cloned();
        let mut done = false;
        if let Some(to) = p.get("_table").filter(|t| t.is_object()) {
            let table = to["table"].as_str().unwrap_or_default();
            match tables.as_mut().and_then(|t| t.get_mut(table)) {
                Some(t) if t.get("columns") == to.get("was") => t["columns"] = to["columns"].clone(),
                // Its app has said since.
                _ => done = true,
            }
        }
        let zoom = num(p, "zoom", 1.0);
        let scrolled = num(p, "_scroll", 0.0);
        let (caret, selected) = self.edits.get(&node).map_or((0, None), |e| (e.caret(), e.selection()));
        let selected = selected.filter(|_| self.focus == Some(node));
        let flow = self.layout.flow_mut(node).expect("checked");
        let before = flow.zoom();
        flow.set_paper(paper, zoom);
        flow.set_avoid(avoid.as_ref());
        flow.set_tables(tables.as_ref());
        let grown = flow.zoom() / before;
        if done {
            self.set(node, json!({"_table": Value::Null}));
        }
        let Some((fonts, flow)) = self.layout.laid_flow(node, &font, width) else { return };
        let tall = objects::round(flow.height() + 2.0 * crate::draw::AREA_TOP);
        if fits {
            // All of it shows, before its app has made it as tall.
            rect.h = tall as f32;
        }
        // What was at the top stays there as it's zoomed, and there's always some
        // of it in view.
        let most = (flow.height() + 12.0 - rect.h).max(0.0);
        let scroll = (scrolled * grown).clamp(0.0, most);
        let mut shown = flow.frame(fonts, scroll - MARGIN, scroll + rect.h + MARGIN, selected, &|_| false).0;
        // With no text there's no caret: the page looked at, and about where on it, so that
        // scrolling isn't told all the time.
        let (page, down) = if flow.is_bare() {
            let (page, y) = flow.page_down(scroll + rect.h / 2.0);
            (page, Some((y / LOOKED).round() as usize * LOOKED as usize))
        } else {
            (flow.page_of(caret), None)
        };
        let told = (page, flow.pages(), down);
        if grown != 1.0 && self.focus == Some(node) {
            let (x, y, h) = flow.caret(fonts, caret);
            self.set(node, json!({"_caret": [x, y, h]}));
        }
        if let Some(pictures) = shown["pictures"].as_array_mut() {
            for p in pictures {
                let Some(hash) = p["blob"].as_str().map(str::to_owned) else { continue };
                p["ready"] = json!(self.want_blob(node, hash).is_some());
            }
        }
        if scroll != scrolled {
            self.set(node, json!({"_scroll": scroll}));
        }
        if self.prop(node, "_document") != Some(&shown) {
            self.set(node, json!({"_document": shown}));
        }
        self.place_things(node);
        if fits && self.prop(node, "_tall") != Some(&json!(tall)) {
            self.set(node, json!({"_tall": tall}));
            self.event(node, "tall", json!(tall));
        }
        if self.pages_told.insert(node, told) != Some(told) {
            let mut pages = json!({"page": told.0 + 1, "pages": told.1});
            if let Some(y) = told.2 {
                pages["y"] = json!(y);
            }
            self.event(node, "pages", pages);
        }
    }

    /// The canvases of things on `node`'s pages: those behind its words, then in front.
    pub(super) fn canvases_on(&self, node: NodeId) -> Vec<NodeId> {
        let children = self.scene.node(node).map(|n| n.children.clone()).unwrap_or_default();
        children.into_iter().filter(|&c| self.scene.on_document(c) == Some(node)).collect()
    }

    /// Put the things on `node`'s pages where the document is now: the canvases they're
    /// on look where it does, and each `anchor` is at its page or paragraph.
    pub(super) fn place_things(&mut self, node: NodeId) {
        let canvases = self.canvases_on(node);
        let Some(flow) = self.layout.flow(node).filter(|_| !canvases.is_empty()) else { return };
        let zoom = flow.zoom();
        let scroll = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let left = self.text_pad(node).0;
        let view = crate::canvas::View {
            x: -(left / zoom + flow.paper_left()),
            y: (scroll - crate::draw::AREA_TOP) / zoom,
            zoom,
        };
        let mut moved = Vec::new();
        let mut paras = serde_json::Map::new();
        for &c in &canvases {
            for &pin in &self.scene.node(c).expect("in the scene").children {
                if let Some(to) = self.prop(pin, "anchor") {
                    if let Some(name) = to.get("para").and_then(Value::as_str)
                        && let Some((page, y)) = flow.whereabouts(name)
                    {
                        paras.insert(name.to_owned(), json!({"page": page, "y": objects::round(y)}));
                    }
                    moved.push((pin, to.clone(), flow.anchor(to)));
                }
            }
        }
        let view = view.to_value();
        for &c in &canvases {
            if self.prop(c, "_view") != Some(&view) {
                self.set(c, json!({"_view": view}));
            }
        }
        for (pin, to, at) in moved {
            // Given another, what's in it was told where it is from there: what was
            // shown since a drag, from the old one, is done with.
            if self.prop(pin, "_anchored").is_some_and(|was| *was != to) {
                let held = self.scene.node(pin).map(|n| n.children.clone()).unwrap_or_default();
                self.put_down(held);
            }
            let (x, y) = (json!(at.0), json!(at.1));
            if self.prop(pin, "_anchored") != Some(&to)
                || self.prop(pin, "x") != Some(&x)
                || self.prop(pin, "y") != Some(&y)
            {
                self.set(pin, json!({"_anchored": to, "x": x, "y": y}));
            }
        }
        for c in canvases {
            self.tell_places(c);
        }
        let paras = Value::Object(paras);
        if self.prop(node, "_paras").unwrap_or(&json!({})) != &paras {
            self.set(node, json!({"_paras": paras}));
            self.event(node, "paras", paras);
        }
    }

    /// Where `object`, on `canvas`, could be pinned: the page it's on (from 0) and the
    /// paragraph it's by, each with how far across its paper is, and how far down it starts,
    /// from where it's pinned now.
    pub(super) fn place_on(&mut self, canvas: NodeId, object: NodeId) -> Option<Value> {
        let area = self.scene.on_document(canvas)?;
        let (pose, at) = self.scene.pose(object)?;
        let (top, middle) = (pose.rect.y, pose.centre().1);
        // What it's in isn't scaled or turned, so its rect is the pages' but for the
        // canvas's corner.
        let corner = self.scene.placed(canvas)?.rect;
        let corner = (corner.x, corner.y);
        let name = self.prop(object, "object").and_then(Value::as_str).unwrap_or_default().to_owned();
        let (fonts, flow) = self.layout.flow_and_fonts(area)?;
        let (page, para, starts) = flow.near(fonts, &name, top - corner.1, middle - corner.1);
        let pin = (at.corner.0 - corner.0, at.corner.1 - corner.1);
        let from = |(x, y): (f32, f32)| (objects::round(x - pin.0), objects::round(y - pin.1));
        let (on_page, by_para) = (from(flow.anchor(&json!({"page": page}))), from(starts));
        Some(json!({
            "page": page, "page_x": on_page.0, "page_y": on_page.1,
            "para": para, "para_x": by_para.0, "para_y": by_para.1,
        }))
    }

    /// Tell `canvas`'s app where what's selected on it could be pinned, if that's news.
    pub(super) fn tell_places(&mut self, canvas: NodeId) {
        let places: serde_json::Map<String, Value> = (self.scene.selected_objects(canvas).into_iter())
            .filter_map(|(name, node)| Some((name, self.place_on(canvas, node)?)))
            .collect();
        let places = Value::Object(places);
        if self.prop(canvas, "_places").unwrap_or(&json!({})) != &places {
            self.set(canvas, json!({"_places": places}));
            self.event(canvas, "places", places);
        }
    }

    /// Whether a press at (`x`, `y`) is for what's on `canvas`, of things on a
    /// document's pages, and not for what's under it: on a handle or an object, but
    /// one behind the words only where there are none, or if it's selected.
    pub(super) fn takes_press(&self, canvas: NodeId, x: f32, y: f32) -> bool {
        let Some(area) = self.scene.on_document(canvas) else { return true };
        if self.on_handle(canvas, x, y) {
            return true;
        }
        let Some((name, _)) = self.object_at(canvas, x, y) else { return false };
        let behind = self.canvases_on(area).last() != Some(&canvas);
        if !behind || self.scene.selected_objects(canvas).iter().any(|(n, _)| *n == name) {
            return true;
        }
        let at = self.scene.placed(canvas);
        let doc = at.map(|at| objects::document(&self.scene.node(canvas).expect("placed").props, &at));
        let to = doc.and_then(|d| d.inverse()).map(|i| i.apply(x, y));
        !to.is_some_and(|(x, y)| self.layout.flow(area).is_some_and(|f| f.covers(x, y)))
    }

    /// `node`'s document as pages to export, with the pictures of `sizes`.
    pub(super) fn document_sheets(&mut self, node: NodeId, sizes: &Sizes) -> Result<Vec<Sheet>, String> {
        let (font, width) = (self.font_of(node), self.document_width(node));
        let style = self.scene.style(node);
        let props = self.scene.node(node).map(|n| n.props.clone()).unwrap_or_default();
        let ready = |blob: &str| sizes.contains_key(blob);
        // What's behind the words, and in front of them.
        let mut things: Vec<Vec<Layer>> = Vec::new();
        for canvas in self.canvases_on(node) {
            let mut layers = self.scene.canvas_layers(canvas, sizes);
            layers.retain(|l| l.items() > 0);
            things.push(layers);
        }
        let front = if things.len() > 1 { things.pop() } else { None }.unwrap_or_default();
        let behind: Vec<Layer> = things.into_iter().flatten().collect();
        let (fonts, flow) = self.layout.laid_flow(node, &font, width).ok_or("not a document")?;
        (0..flow.pages())
            .map(|i| {
                // Where it is among the pages, as things are placed on them.
                let (page, frame) = flow.page(fonts, i, &ready).ok_or("the document has no pages")?;
                let at = (-flow.paper_left(), 0.0);
                let words = crate::draw::document_page(node, &frame.0, at, page, &style, &props);
                let mut layers = vec![crate::draw::blank_page(node, page)];
                layers.extend(behind.iter().cloned());
                layers.push(words);
                layers.extend(front.iter().cloned());
                Ok(Sheet { layers, page: Some(page), back: None })
            })
            .collect()
    }
}
