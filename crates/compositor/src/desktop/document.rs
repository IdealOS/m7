//! Text areas that hold a document (`rich`; see [`crate::flow`]): the app's changes to
//! it, the user's, and what of it shows.

use super::*;
use crate::export::{Sheet, Sizes};
use crate::flow::{Look, Paper};

/// Rows drawn past what's in view, so a scroll has them already.
const MARGIN: f32 = 60.0;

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
        if let Some(s) = splice {
            let look = flow.rich.splice(&s, typing);
            flow.touch();
            let said = json!({
                "at": s.at, "remove": s.delete, "insert": s.insert, "rev": flow.rich.rev, "seen": flow.rich.seen, "look": look.said,
            });
            self.set(node, json!({"_value": text}));
            self.event(node, "edit", said);
        }
        self.show_caret(node);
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
            Key::Enter if starts == Some((true, true)) => {
                self.event(node, "paragraph", asks("enter"));
                true
            }
            Key::Tab if extend || flow.rich.has_marker(at) || starts.is_some() => {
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
        let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else { return };
        let (font, width) = (self.font_of(node), self.document_width(node));
        let p = &self.scene.node(node).expect("exists").props;
        let paper = p.get("pages").and_then(Paper::of);
        let zoom = num(p, "zoom", 1.0);
        let scrolled = num(p, "_scroll", 0.0);
        let (caret, selected) = self.edits.get(&node).map_or((0, None), |e| (e.caret(), e.selection()));
        let selected = selected.filter(|_| self.focus == Some(node));
        let flow = self.layout.flow_mut(node).expect("checked");
        let before = flow.zoom();
        flow.set_paper(paper, zoom);
        let grown = flow.zoom() / before;
        let Some((fonts, flow)) = self.layout.laid_flow(node, &font, width) else { return };
        // What was at the top stays there as it's zoomed, and there's always some
        // of it in view.
        let most = (flow.height() + 12.0 - rect.h).max(0.0);
        let scroll = (scrolled * grown).clamp(0.0, most);
        let mut shown = flow.frame(fonts, scroll - MARGIN, scroll + rect.h + MARGIN, selected, &|_| false).0;
        let told = (flow.page_of(caret), flow.pages());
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
        if self.pages_told.insert(node, told) != Some(told) {
            self.event(node, "pages", json!({"page": told.0 + 1, "pages": told.1}));
        }
    }

    /// `node`'s document as pages to export, with the pictures of `sizes`.
    pub(super) fn document_sheets(&mut self, node: NodeId, sizes: &Sizes) -> Result<Vec<Sheet>, String> {
        let (font, width) = (self.font_of(node), self.document_width(node));
        let style = self.scene.style(node);
        let props = self.scene.node(node).map(|n| n.props.clone()).unwrap_or_default();
        let ready = |blob: &str| sizes.contains_key(blob);
        let (fonts, flow) = self.layout.laid_flow(node, &font, width).ok_or("not a document")?;
        (0..flow.pages())
            .map(|i| {
                let ((w, h), (x, y), frame) =
                    flow.page(fonts, i, &ready).ok_or("the document has no pages")?;
                let page = Rect { x: 0.0, y: 0.0, w, h };
                let layer = crate::draw::document_page(node, &frame.0, (-x, -y), page, &style, &props);
                Ok(Sheet { layers: vec![layer], page: Some(page), back: None })
            })
            .collect()
    }
}
