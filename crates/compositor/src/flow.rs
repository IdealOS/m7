//! A document as a text area shows it: styled paragraphs and pictures, on pages.
//!
//! A text area with a `rich` prop holds a [`Rich`]: paragraphs, each with a look of
//! its own (alignment, indent, spacing, a list's marker) and text in runs. Its text,
//! as every other part of the desktop sees it, is the paragraphs' with a line break
//! between, so carets, selections and edits work as they do in any text area.
//!
//! **Two copies, one document.** The app keeps the document too. An edit made here
//! is told to it as a splice, numbered, with the style what was typed got; the app
//! makes the same change. A change the app makes says the last splice it had heard
//! of, and is made to the document as it was then, with the later splices made again
//! over it: the app makes them after it too, so both end up with the same.
//!
//! [`Flow`] lays it out: each paragraph's rows, then where each row goes. On pages
//! a row that doesn't fit goes on the next; a paragraph leaves at least two rows on
//! either side of a break where it has them, and a heading (`keep`) goes with what's
//! under it. It works at the document's own size, in px from the text's top left,
//! and what it answers is at the zoom it's shown at.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use glyphon::FontSystem;
use glyphon::cosmic_text::Align as TextAlign;
use serde_json::{Map, Value, json};

use crate::paragraphs::Paragraphs;
use crate::rich::{Run, Runs};
use crate::scene::{Rect, Rgba};
use crate::style::Font;
use crate::textedit::Splice;

/// The one character of a picture's paragraph.
pub const PICTURE: char = '\u{fffc}';
/// How many edits back an app's change may start from.
const KEPT: usize = 64;
/// How many paragraphs' shaped text is kept: a few screens' worth.
const SHAPED: usize = 160;
/// The sizes its text may be, and how far it's zoomed: together, within what an app
/// may ask for ([`crate::theme::size`]).
const SIZES: (f32, f32) = (8.0, 100.0);
const ZOOMS: (f32, f32) = (0.5, 2.0);
/// How many names there are for what's drawn of a paragraph: its pieces, its marker and
/// a page's number.
const SLOTS: u64 = 64;
/// The gap between a list's marker and its text.
const MARKER_GAP: f32 = 8.0;
/// Between pages, and round them.
const GAP: f32 = 24.0;
/// The most pages an app may ask for past what the text needs.
const MOST_LEAST: u64 = 1000;

/// How some text looks: what it says over the area's own style.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    /// As the app gave it, to tell it back.
    pub said: Map<String, Value>,
    size: Option<f32>,
    family: Option<Arc<str>>,
    weight: Option<u16>,
    italic: Option<bool>,
    color: Option<Rgba>,
    underline: bool,
    strike: bool,
    highlight: Option<Rgba>,
}

impl Look {
    pub fn of(v: &Value) -> Look {
        let Some(m) = v.as_object() else { return Look::default() };
        let mut said = m.clone();
        said.remove("text");
        let on = |k: &str| m.get(k).and_then(Value::as_bool) == Some(true);
        let ink = |k: &str| m.get(k).and_then(Value::as_str).and_then(Rgba::parse);
        Look {
            size: m.get("size").and_then(Value::as_f64).map(|s| (s as f32).clamp(SIZES.0, SIZES.1)),
            family: m.get("font").and_then(Value::as_str).filter(|f| !f.is_empty()).map(Arc::from),
            weight: match m.get("weight") {
                Some(Value::String(w)) => Some(if w == "bold" { 700 } else { 400 }),
                Some(w) => w.as_f64().map(|w| w.clamp(100.0, 900.0) as u16),
                None => None,
            },
            italic: m.get("italic").and_then(Value::as_bool),
            color: ink("color"),
            underline: on("underline"),
            strike: on("strike"),
            highlight: ink("highlight"),
            said,
        }
    }
}

/// A paragraph's own look, but for its text's.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shape {
    align: crate::scene::Align,
    indent: f32,
    before: f32,
    after: f32,
    /// The height of its lines, over what its text needs.
    line: f32,
    /// A list's bullet or number, drawn left of it.
    marker: String,
    /// It stays on the page of what follows it.
    keep: bool,
    /// It starts a page.
    breaks: bool,
    /// A picture in place of text: its blob and size.
    picture: Option<(String, f32, f32)>,
    /// What things placed on its page know it by (see [`Flow::anchor`]).
    name: Option<Arc<str>>,
}

impl Shape {
    fn of(m: &Map<String, Value>) -> Shape {
        let n = |k: &str, d: f32, most: f32| {
            m.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32).clamp(0.0, most)
        };
        let on = |k: &str| m.get(k).and_then(Value::as_bool) == Some(true);
        let picture = m.get("picture").and_then(|p| {
            let side = |k: &str| p.get(k).and_then(Value::as_f64).map(|v| (v as f32).clamp(1.0, 4000.0));
            Some((p.get("blob")?.as_str()?.to_owned(), side("w")?, side("h")?))
        });
        Shape {
            align: match m.get("align").and_then(Value::as_str) {
                Some("center") => crate::scene::Align::Center,
                Some("right") => crate::scene::Align::Right,
                Some("justify") => crate::scene::Align::Justified,
                _ => crate::scene::Align::Left,
            },
            indent: n("indent", 0.0, 1000.0),
            before: n("before", 0.0, 1000.0),
            after: n("after", 0.0, 1000.0),
            line: m.get("line").and_then(Value::as_f64).map_or(1.0, |v| v as f32).clamp(0.5, 5.0),
            marker: m
                .get("marker")
                .and_then(Value::as_str)
                .map(|s| s.chars().take(16).collect())
                .unwrap_or_default(),
            keep: on("keep"),
            breaks: on("break"),
            picture,
            name: m.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(Arc::from),
        }
    }
}

/// One paragraph. They're never changed in place, so a document's copies share them.
#[derive(Debug, Clone, PartialEq)]
pub struct Para {
    /// Another for each paragraph made, so what's worked out for it can be kept.
    id: u32,
    text: String,
    /// How long each run of `text` is, in characters, and its look.
    runs: Vec<(usize, Arc<Look>)>,
    /// What's typed in it looks like when it has no text to go by.
    end: Arc<Look>,
    shape: Shape,
}

impl Para {
    fn chars(&self) -> usize {
        self.runs.iter().map(|r| r.0).sum()
    }

    /// The look of character `i`, or of what's typed at the end.
    fn look_at(&self, i: usize) -> &Arc<Look> {
        let mut at = 0;
        for (n, look) in &self.runs {
            at += n;
            if i < at {
                return look;
            }
        }
        &self.end
    }

    /// The runs of characters `from..to`.
    fn cut(&self, from: usize, to: usize) -> Vec<(usize, Arc<Look>)> {
        let mut at = 0;
        let mut out = Vec::new();
        for (n, look) in &self.runs {
            let (a, b) = (at.max(from), (at + n).min(to));
            if a < b {
                out.push((b - a, look.clone()));
            }
            at += n;
        }
        out
    }

    /// Its text's runs as they're shaped, with sizes times `zoom`.
    fn shaped(&self, zoom: f32, base: f32) -> Runs {
        let mut bytes = self.text.char_indices().map(|(i, _)| i).chain([self.text.len()]);
        let mut from = bytes.next().unwrap_or(0);
        self.runs
            .iter()
            .map(|(n, l)| {
                let to = bytes.nth(n - 1).unwrap_or(self.text.len());
                let len = to - from;
                from = to;
                Run {
                    len,
                    family: l.family.clone(),
                    size: Some(l.size.unwrap_or(base) * zoom),
                    weight: l.weight.or(Some(400)),
                    italic: l.italic,
                    color: l.color,
                    line: (self.shape.line != 1.0).then_some(self.shape.line),
                }
            })
            .collect()
    }
}

fn push(runs: &mut Vec<(usize, Arc<Look>)>, n: usize, look: Arc<Look>) {
    match runs.last_mut() {
        _ if n == 0 => {}
        Some(last) if last.1 == look => last.0 += n,
        _ => runs.push((n, look)),
    }
}

fn sliced(s: &str, from: usize, to: usize) -> String {
    s.chars().skip(from).take(to.saturating_sub(from)).collect()
}

/// Text `at` to `at + remove` gone, and `insert` characters come.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shift {
    at: isize,
    remove: isize,
    insert: isize,
}

impl Shift {
    /// What changing `gone` of a document's paragraphs, the first starting at `start`,
    /// to `come` does to its text. None if that's the same.
    fn of(start: usize, gone: &[Arc<Para>], come: &[Arc<Para>]) -> Option<Shift> {
        // Each with the break before it, so none and one differ.
        let text = |list: &[Arc<Para>]| -> Vec<char> {
            list.iter().flat_map(|p| std::iter::once('\n').chain(p.text.chars())).collect()
        };
        let (a, b) = (text(gone), text(come));
        let head = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
        let room = a.len().min(b.len()) - head;
        let tail = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        let (remove, insert) = (a.len() - head - tail, b.len() - head - tail);
        let at = start as isize - 1 + head as isize;
        (remove + insert > 0).then_some(Shift { at, remove: remove as isize, insert: insert as isize })
    }

    fn by(s: &Splice) -> Shift {
        let insert = s.insert.chars().count() as isize;
        Shift { at: s.at as isize, remove: s.delete as isize, insert }
    }

    /// Where `at` is after it: what's put in right there comes before it.
    fn moved(&self, at: usize) -> usize {
        self.shifted(at as isize) as usize
    }

    fn shifted(&self, at: isize) -> isize {
        let to = match at {
            _ if at >= self.at + self.remove => at + self.insert - self.remove,
            _ if at > self.at => self.at + self.insert,
            _ => at,
        };
        to.max(0)
    }

    /// `s`, made without knowing of this, as it is after it; and this as it is after
    /// `s`. Writer's model.ts does the same (`crossed`), so both have the same text.
    fn cross(&self, s: &mut Splice) -> Shift {
        let by = Shift::by(s);
        // A splice right where it is comes after it.
        let past = |at: isize| if at <= by.at { at } else { by.shifted(at) };
        let (from, to) = (past(self.at), past(self.at + self.remove));
        let end = self.moved(s.at + s.delete);
        s.at = self.moved(s.at);
        s.delete = end.saturating_sub(s.at);
        // What it takes out of what this put in isn't there any more.
        let (at, end) = (s.at as isize, (s.at + s.delete) as isize);
        let lost = end.min(self.at + self.insert) - at.max(self.at);
        // Typed in what this takes away, it's part of what's there in its place.
        let within = if by.at > self.at && by.at < self.at + self.remove { by.insert } else { 0 };
        Shift { at: from, remove: (to - from).max(0), insert: self.insert - lost.max(0) + within }
    }
}

/// A document, and enough of how it got here to take a change made to it a moment ago.
#[derive(Debug, Clone, Default)]
pub struct Rich {
    paras: Vec<Arc<Para>>,
    /// The number of the last splice made here.
    pub rev: u64,
    /// How many changes of the app's it's had.
    pub seen: u64,
    /// The splices made lately, each with the document before it.
    past: VecDeque<(Vec<Arc<Para>>, Splice, Arc<Look>)>,
    /// What's typed next looks like this, whatever is before it.
    pub typing: Option<Arc<Look>>,
    next: u32,
}

impl Rich {
    fn make(
        &mut self,
        text: String,
        runs: Vec<(usize, Arc<Look>)>,
        end: Arc<Look>,
        shape: Shape,
    ) -> Arc<Para> {
        self.next = self.next.wrapping_add(1);
        Arc::new(Para { id: self.next, text, runs, end, shape })
    }

    fn read(&mut self, v: &Value) -> Option<Arc<Para>> {
        let m = v.as_object()?;
        let shape = Shape::of(m);
        let (mut text, mut runs) = (String::new(), Vec::new());
        for r in m.get("runs").and_then(Value::as_array).into_iter().flatten() {
            let s = r.get("text").and_then(Value::as_str).unwrap_or_default().replace(['\n', '\r'], " ");
            push(&mut runs, s.chars().count(), Arc::new(Look::of(r)));
            text.push_str(&s);
        }
        if shape.picture.is_some() {
            text = PICTURE.to_string();
            runs = vec![(1, Arc::default())];
        }
        let end = match m.get("end") {
            Some(e) => Arc::new(Look::of(e)),
            None => runs.last().map(|r| r.1.clone()).unwrap_or_default(),
        };
        Some(self.make(text, runs, end, shape))
    }

    /// Take the app's change: at paragraph `at`, `remove` of them go and `insert`
    /// come, in the document as it was after splice `rev`. Later splices are made again
    /// over it, moved along by what it did to the text, and so are the places in
    /// `select`. Whether it could be made.
    pub fn change(
        &mut self,
        rev: u64,
        (at, remove): (usize, usize),
        insert: &[Value],
        mut select: Option<&mut [usize; 2]>,
    ) -> bool {
        self.seen += 1;
        let behind = self.rev.saturating_sub(rev) as usize;
        if behind > self.past.len() {
            return false;
        }
        let later: Vec<_> = self.past.drain(self.past.len() - behind..).collect();
        if let Some((was, ..)) = later.first() {
            self.paras = was.clone();
        }
        let new: Vec<Arc<Para>> = insert.iter().filter_map(|v| self.read(v)).collect();
        let at = at.min(self.paras.len());
        let to = at.saturating_add(remove).min(self.paras.len());
        let start: usize = self.paras[..at].iter().map(|p| p.chars() + 1).sum();
        let mut shift = Shift::of(start, &self.paras[at..to], &new).filter(|_| behind > 0);
        self.paras.splice(at..to, new);
        if self.paras.is_empty() {
            let empty = self.make(String::new(), Vec::new(), Arc::default(), Shape::default());
            self.paras.push(empty);
        }
        // What went before was made to another document.
        self.past.clear();
        self.rev -= later.len() as u64;
        for (_, mut s, look) in later {
            if let Some(by) = &mut shift {
                *by = by.cross(&mut s);
            }
            if let Some(places) = select.as_deref_mut() {
                let by = Shift::by(&s);
                places.iter_mut().for_each(|at| *at = by.moved(*at));
            }
            self.splice(&s, Some(look));
        }
        true
    }

    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.paras.iter().map(|p| p.text.len() + 1).sum());
        for (i, p) in self.paras.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&p.text);
        }
        out
    }

    /// The paragraph character `at` is in, and how far in; the end, past it.
    fn place(&self, at: usize) -> (usize, usize) {
        let mut left = at;
        for (i, p) in self.paras.iter().enumerate() {
            let n = p.chars();
            if left <= n {
                return (i, left);
            }
            left -= n + 1;
        }
        let last = self.paras.len().saturating_sub(1);
        (last, self.paras.last().map_or(0, |p| p.chars()))
    }

    /// What's typed at `at` looks like: as the character before it, or at a
    /// paragraph's start, the one after.
    fn look_for(&self, at: usize) -> Arc<Look> {
        if let Some(l) = &self.typing {
            return l.clone();
        }
        let (i, off) = self.place(at);
        self.paras.get(i).map(|p| p.look_at(off.saturating_sub(1)).clone()).unwrap_or_default()
    }

    /// Whether the caret at `at` is by a picture: on its left, or its right.
    pub fn by_picture(&self, at: usize) -> Option<bool> {
        let (i, off) = self.place(at);
        self.paras.get(i)?.shape.picture.is_some().then_some(off == 0)
    }

    /// The paragraph at `at` starts there, and whether it's empty and has a list's
    /// marker or an indent: where Backspace, Return and Tab mean something else.
    pub fn starts_at(&self, at: usize) -> Option<(bool, bool)> {
        let (i, off) = self.place(at);
        let p = self.paras.get(i)?;
        (off == 0).then_some((p.text.is_empty(), !p.shape.marker.is_empty() || p.shape.indent > 0.0))
    }

    /// Whether the paragraph at `at` starts a page because it's asked to.
    pub fn breaks_at(&self, at: usize) -> bool {
        self.paras.get(self.place(at).0).is_some_and(|p| p.shape.breaks)
    }

    pub fn has_marker(&self, at: usize) -> bool {
        self.paras.get(self.place(at).0).is_some_and(|p| !p.shape.marker.is_empty())
    }

    /// Make edit `s`, what it types looking like `look` if given. Returns the look
    /// it got.
    pub fn splice(&mut self, s: &Splice, look: Option<Arc<Look>>) -> Arc<Look> {
        let look = look.unwrap_or_else(|| self.look_for(s.at));
        self.past.push_back((self.paras.clone(), s.clone(), look.clone()));
        if self.past.len() > KEPT {
            self.past.pop_front();
        }
        self.rev += 1;
        let (i, from) = self.place(s.at);
        let (j, to) = self.place(s.at + s.delete);
        let (Some(first), Some(last)) = (self.paras.get(i).cloned(), self.paras.get(j).cloned()) else {
            return look;
        };
        let lines: Vec<&str> = s.insert.split('\n').collect();
        // Joined, an empty paragraph takes the look of the one that comes into it.
        let shape = if j > i && from == 0 { &last.shape } else { &first.shape };
        // A paragraph split off is as the one it's from, but for what's only once.
        let next = Shape { breaks: false, picture: None, ..shape.clone() };
        let mut made = Vec::with_capacity(lines.len());
        for (k, line) in lines.iter().enumerate() {
            let (is_first, is_last) = (k == 0, k + 1 == lines.len());
            let (mut text, mut runs) = (String::new(), Vec::new());
            if is_first {
                text = sliced(&first.text, 0, from);
                runs = first.cut(0, from);
            }
            text.push_str(line);
            push(&mut runs, line.chars().count(), look.clone());
            let mut end = look.clone();
            if is_last {
                let n = last.chars();
                text.push_str(&sliced(&last.text, to, n));
                for (n, l) in last.cut(to, n) {
                    push(&mut runs, n, l);
                }
                if lines.len() == 1 && s.insert.is_empty() {
                    end = last.end.clone();
                }
            }
            let mut shape = if is_first { shape.clone() } else { next.clone() };
            // The picture is where its character is.
            let firsts = first.shape.picture.as_ref().filter(|_| is_first && from > 0);
            let picture = firsts.or(last.shape.picture.as_ref().filter(|_| is_last && to == 0)).cloned();
            shape.picture = picture.filter(|_| text.contains(PICTURE));
            made.push(self.make(text, runs, end, shape));
        }
        self.paras.splice(i..=j, made);
        look
    }

    /// The pictures in it, by blob.
    pub fn pictures(&self) -> impl Iterator<Item = &str> {
        self.paras.iter().filter_map(|p| p.shape.picture.as_ref().map(|p| p.0.as_str()))
    }
}

/// The paper a document is on, at its own size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub w: f32,
    pub h: f32,
    /// Top, right, bottom, left.
    pub margins: [f32; 4],
    /// Each page has its number at the bottom.
    pub numbers: bool,
    /// How many pages there are at least, whatever the text needs.
    pub least: usize,
    /// It's for the things placed on it alone: no text is typed on it.
    pub bare: bool,
}

impl Paper {
    /// An area's `pages`, if it's a page to lay text out on.
    pub fn of(v: &Value) -> Option<Paper> {
        let n = |v: Option<&Value>| v.and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite());
        let (w, h) = (n(v.get("w"))?.clamp(100.0, 8000.0), n(v.get("h"))?.clamp(100.0, 8000.0));
        let m = v.get("margins").and_then(Value::as_array);
        let side = |i: usize, most: f32| n(m.and_then(|m| m.get(i))).unwrap_or(96.0).clamp(0.0, most * 0.4);
        Some(Paper {
            w,
            h,
            margins: [side(0, h), side(1, w), side(2, h), side(3, w)],
            numbers: v.get("numbers").and_then(Value::as_bool) == Some(true),
            least: v.get("least").and_then(Value::as_u64).unwrap_or(1).clamp(1, MOST_LEAST) as usize,
            bare: v.get("bare").and_then(Value::as_bool) == Some(true),
        })
    }

    fn room(&self) -> (f32, f32) {
        let [t, r, b, l] = self.margins;
        ((self.w - l - r).max(20.0), (self.h - t - b).max(20.0))
    }
}

/// A row of a paragraph: how tall it is, and the text across it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    h: f32,
    x: f32,
    w: f32,
    /// Its text, in bytes of the paragraph's.
    from: usize,
    to: usize,
}

/// A row where it goes: paragraph, row, and its top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    para: usize,
    row: usize,
    y: f32,
}

/// What a thing on the pages is placed from: the top of a page, or of a paragraph.
#[derive(Debug, Clone, PartialEq)]
enum On {
    Page(usize),
    Para(Arc<str>),
}

/// Room on the pages that no text goes in: from `y` down from `on`, `h` tall.
#[derive(Debug, Clone, PartialEq)]
struct Avoid {
    /// The object it's for.
    name: Option<Arc<str>>,
    on: On,
    y: f32,
    h: f32,
}

impl Avoid {
    fn of(v: &Value) -> Option<Avoid> {
        let n = |k: &str| v.get(k).and_then(Value::as_f64).map(|v| (v as f32).clamp(-20_000.0, 20_000.0));
        let word = |v: Option<&Value>| v.and_then(Value::as_str).map(Arc::from);
        let on = v.get("on")?;
        let on = match word(on.get("para")) {
            Some(name) => On::Para(name),
            None => On::Page(on.get("page")?.as_u64()?.min(MOST_LEAST) as usize),
        };
        Some(Avoid { name: word(v.get("object")), on, y: n("y")?, h: n("h").filter(|h| *h > 0.0)? })
    }
}

/// Where the rows go: see [`Flow::settle`].
#[derive(Debug, Default)]
struct Laid {
    placed: Vec<Placed>,
    firsts: Vec<usize>,
    tops: Vec<f32>,
    pages: usize,
    height: f32,
}

/// A page to export: its size, where its text's top left is, and what's on it.
pub type Page = ((f32, f32), (f32, f32), Frame);

/// What of a document shows: see [`Flow::frame`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame(pub Value);

pub struct Flow {
    pub rich: Rich,
    font: Font,
    paper: Option<Paper>,
    zoom: f32,
    /// The room across, at the document's size.
    width: f32,
    /// Each paragraph's rows, by its id.
    rows: HashMap<u32, Arc<[Row]>>,
    /// The text of those looked at last, newest last.
    shaped: Vec<(u32, Paragraphs)>,
    placed: Vec<Placed>,
    /// Where each paragraph's first row is in `placed`.
    firsts: Vec<usize>,
    /// Where each paragraph would start if what goes with it took no room.
    tops: Vec<f32>,
    /// What its text makes room for.
    avoid: Vec<Avoid>,
    /// `tops` without the thing named, as last asked for.
    without: RefCell<Option<(String, Vec<f32>)>>,
    pages: usize,
    /// Its height, at the document's size.
    height: f32,
    stale: bool,
}

impl Default for Flow {
    fn default() -> Flow {
        Flow {
            rich: Rich::default(),
            font: Font::default(),
            paper: None,
            zoom: 1.0,
            width: 0.0,
            rows: HashMap::new(),
            shaped: Vec::new(),
            placed: Vec::new(),
            firsts: Vec::new(),
            tops: Vec::new(),
            avoid: Vec::new(),
            without: RefCell::default(),
            pages: 1,
            height: 0.0,
            stale: true,
        }
    }
}

impl Flow {
    /// The document changed.
    pub fn touch(&mut self) {
        self.stale = true;
    }

    /// Show it on `paper` (or none: one long page as wide as there's room), `zoom`
    /// times its size.
    pub fn set_paper(&mut self, paper: Option<Paper>, zoom: f32) {
        let zoom = if zoom.is_finite() { zoom.clamp(ZOOMS.0, ZOOMS.1) } else { 1.0 };
        let same_room = self.paper.map(|p| p.room().0) == paper.map(|p| p.room().0);
        if self.paper != paper || (paper.is_none() && self.zoom != zoom) {
            self.stale = true;
            if !same_room || paper.is_none() {
                self.forget();
            }
        }
        (self.paper, self.zoom) = (paper, zoom);
    }

    /// Its text goes above and below each of `list`: `{object, on: {page} or {para}, y, h}`,
    /// `y` down from what it's on.
    pub fn set_avoid(&mut self, list: Option<&Value>) {
        let list = list.and_then(Value::as_array).into_iter().flatten().filter_map(Avoid::of);
        let avoid: Vec<Avoid> = list.collect();
        if self.avoid != avoid {
            self.avoid = avoid;
            self.stale = true;
        }
    }

    fn forget(&mut self) {
        self.rows.clear();
        self.shaped.clear();
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn pages(&self) -> usize {
        self.pages
    }

    /// Where a paragraph's text goes across: from the column's left, and how wide.
    fn column(&self) -> f32 {
        self.paper.map_or(self.width, |p| p.room().0)
    }

    /// The left of the text column, `width` being the room across at the
    /// document's size.
    fn left(&self) -> f32 {
        self.paper.map_or(0.0, |p| ((self.width - p.w) / 2.0).max(0.0) + p.margins[3])
    }

    fn wrap(&self, p: &Para) -> f32 {
        (self.column() - p.shape.indent).max(20.0)
    }

    /// Paragraph `i`'s text, shaped.
    fn shape(&mut self, fonts: &mut FontSystem, i: usize) -> &mut Paragraphs {
        let p = self.rich.paras[i].clone();
        if let Some(at) = self.shaped.iter().rposition(|s| s.0 == p.id) {
            let s = self.shaped.remove(at);
            self.shaped.push(s);
        } else {
            if self.shaped.len() >= SHAPED {
                self.shaped.remove(0);
            }
            let runs = p.shaped(1.0, self.font.size);
            let made = Paragraphs::rich(
                fonts,
                &p.text,
                &self.font,
                Some(self.wrap(&p)),
                text_align(p.shape.align),
                runs,
            );
            self.shaped.push((p.id, made));
        }
        &mut self.shaped.last_mut().expect("just pushed").1
    }

    fn rows_of(&mut self, fonts: &mut FontSystem, i: usize) -> Arc<[Row]> {
        let p = self.rich.paras[i].clone();
        if let Some(r) = self.rows.get(&p.id) {
            return r.clone();
        }
        let wrap = self.wrap(&p);
        let alone = |h: f32, w: f32| {
            let x = match p.shape.align {
                crate::scene::Align::Center => ((wrap - w) / 2.0).max(0.0),
                crate::scene::Align::Right => (wrap - w).max(0.0),
                _ => 0.0,
            };
            Arc::from([Row { h, x, w, from: 0, to: p.text.len() }])
        };
        let rows: Arc<[Row]> = if let Some((w, h)) = self.picture_size(&p) {
            alone(h, w)
        } else if p.text.is_empty() {
            alone(p.end.size.unwrap_or(self.font.size) * 1.3 * p.shape.line, 0.0)
        } else {
            let (_, rows) = self.shape(fonts, i).rows(fonts, 0, 0);
            rows.map(|r| {
                let x = r.glyphs.iter().map(|g| g.x).fold(f32::MAX, f32::min);
                let end = r.glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max);
                let x = if r.glyphs.is_empty() { 0.0 } else { x };
                Row {
                    h: r.line_height,
                    x,
                    w: end - x,
                    from: r.glyphs.iter().map(|g| g.start).min().unwrap_or(0),
                    to: r.glyphs.iter().map(|g| g.end).max().unwrap_or(0),
                }
            })
            .collect()
        };
        self.rows.insert(p.id, rows.clone());
        rows
    }

    /// How big paragraph `p`'s picture is drawn: its size, or what fits.
    fn picture_size(&self, p: &Para) -> Option<(f32, f32)> {
        let (_, w, h) = p.shape.picture.as_ref()?;
        let tall = self.paper.map_or(f32::MAX, |p| p.room().1);
        let k = (self.wrap(p) / w).min(tall / h).min(1.0);
        Some((w * k, h * k))
    }

    /// Lay it out for `width` px across, in `font`, as far as it isn't already.
    pub fn lay_out(&mut self, fonts: &mut FontSystem, font: &Font, width: f32) {
        let width = width / self.zoom;
        if self.font != *font {
            self.font = font.clone();
            self.forget();
            self.stale = true;
        }
        if self.width != width {
            self.width = width;
            if self.paper.is_none() {
                self.forget();
                self.stale = true;
            }
        }
        if !self.stale {
            return;
        }
        self.stale = false;
        let n = self.rich.paras.len();
        let all: Vec<Arc<[Row]>> = (0..n).map(|i| self.rows_of(fonts, i)).collect();
        if self.rows.len() > 2 * n + 64 {
            let live: std::collections::HashSet<u32> = self.rich.paras.iter().map(|p| p.id).collect();
            self.rows.retain(|id, _| live.contains(id));
        }
        let laid = self.settle(&all, None);
        self.without.take();
        self.pages = laid.pages.max(self.paper.map_or(1, |p| p.least));
        self.height = match self.paper {
            Some(p) => GAP + self.pages as f32 * (p.h + GAP),
            None => laid.height,
        };
        (self.placed, self.firsts, self.tops) = (laid.placed, laid.firsts, laid.tops);
    }

    /// Where every row goes, `all` being each paragraph's. Rows go under what they're to
    /// avoid, but for the thing named `without`.
    ///
    /// What stays on a page is known before any row is placed. What goes with a paragraph
    /// is known as that one is reached, and only rows from there on make room for it: it's
    /// measured from where the paragraph would start without it, so the two don't push
    /// each other about.
    fn settle(&self, all: &[Arc<[Row]>], without: Option<&str>) -> Laid {
        let room = self.paper.map_or(f32::MAX, |p| p.room().1);
        let mut laid = Laid::default();
        // What's on each page, from where its text starts: top and bottom.
        let mut bands: HashMap<usize, Vec<(f32, f32)>> = HashMap::new();
        let mut with: HashMap<&str, Vec<&Avoid>> = HashMap::new();
        for a in self.avoid.iter().filter(|a| without.is_none() || a.name.as_deref() != without) {
            match &a.on {
                On::Page(page) => {
                    let top = a.y - self.paper.map_or(0.0, |p| p.margins[0]);
                    bands.entry(*page).or_default().push((top, top + a.h));
                }
                On::Para(name) => with.entry(name).or_default().push(a),
            }
        }
        // The first place from `y` down for a row `h` tall.
        let clear = |bands: &HashMap<usize, Vec<(f32, f32)>>, page: usize, mut y: f32, h: f32| {
            let Some(on) = bands.get(&page) else { return y };
            while let Some(b) = on.iter().find(|b| y + 0.01 < b.1 && y + h > b.0 + 0.01) {
                y = b.1;
            }
            y
        };
        // The page, and how far down its text.
        let (mut page, mut y, mut gap) = (0_usize, 0.0_f32, 0.0_f32);
        for (i, rows) in all.iter().enumerate() {
            let s = &self.rich.paras[i].shape;
            if s.breaks && y > 0.0 {
                (page, y) = (page + 1, 0.0);
            }
            if y > 0.0 {
                y += gap.max(s.before);
            }
            let tall: f32 = rows.iter().map(|r| r.h).sum();
            // What has to be on this page with it: enough of the next.
            let next = match all.get(i + 1) {
                Some(next) if s.keep => {
                    let least = if next.len() <= 3 { next.len() } else { 2 };
                    s.after.max(self.rich.paras[i + 1].shape.before)
                        + next[..least].iter().map(|r| r.h).sum::<f32>()
                }
                _ => 0.0,
            };
            if y > 0.0 && s.keep && y + tall + next > room && tall + next <= room {
                (page, y) = (page + 1, 0.0);
            }
            let first = rows.first().map_or(0.0, |r| r.h);
            y = clear(&bands, page, y, first);
            let mine = s.name.as_deref().and_then(|n| with.get(n)).map_or(&[][..], |w| w);
            // It starts where enough of its rows fit, and what goes with it too: if there's
            // no room left on this page, both are on the next.
            let start = if rows.len() <= 3 { rows } else { &rows[..2] };
            let used = |bands: &HashMap<usize, Vec<_>>, page, y: f32| y > 0.0 || bands.contains_key(&page);
            let fits = |bands: &HashMap<usize, Vec<(f32, f32)>>, page, y: f32| {
                let end = start.iter().fold(y, |y, r| clear(bands, page, y, r.h) + r.h);
                let off = |a: &&Avoid| y > 0.0 && y + a.y + a.h > room && a.y + a.h <= room;
                end <= room + 0.01 && !mine.iter().any(off)
            };
            while used(&bands, page, y) && !fits(&bands, page, y) {
                page += 1;
                y = clear(&bands, page, 0.0, first);
            }
            laid.tops.push(self.page_top(page) + y);
            if !mine.is_empty() {
                let these = mine.iter().map(|a| (y + a.y, y + a.y + a.h));
                bands.entry(page).or_default().extend(these);
            }
            laid.firsts.push(laid.placed.len());
            let mut k = 0;
            while k < rows.len() {
                // As many as fit, two or more on either side of the break.
                let (mut at, mut down) = (Vec::new(), y);
                for r in &rows[k..] {
                    let to = clear(&bands, page, down, r.h);
                    if to + r.h > room + 0.01 {
                        break;
                    }
                    at.push(to);
                    down = to + r.h;
                }
                let left = rows.len() - k;
                let mut fit = at.len();
                if fit < left {
                    if left - fit < 2 {
                        fit = left.saturating_sub(2);
                    }
                    if k == 0 && fit < 2 {
                        fit = 0;
                    }
                    if y == 0.0 && fit == 0 && !bands.contains_key(&page) {
                        // A page to itself holds at least a row, however tall.
                        fit = 1;
                        at = vec![y];
                    }
                }
                let top = self.page_top(page);
                for (row, (r, to)) in rows[k..].iter().zip(&at).take(fit).enumerate() {
                    laid.placed.push(Placed { para: i, row: k + row, y: top + to });
                    y = to + r.h;
                }
                k += fit;
                if k < rows.len() {
                    (page, y) = (page + 1, 0.0);
                }
            }
            gap = s.after;
        }
        (laid.pages, laid.height) = (page + 1, y + gap);
        laid
    }

    /// Where paragraph `i` would start were there no thing named `without` on the pages.
    fn top_without(&self, without: &str, i: usize) -> f32 {
        if !self.avoid.iter().any(|a| a.name.as_deref() == Some(without)) {
            return self.para_top(i);
        }
        let mut kept = self.without.borrow_mut();
        if kept.as_ref().is_none_or(|k| k.0 != without) {
            let all: Option<Vec<_>> = self.rich.paras.iter().map(|p| self.rows.get(&p.id).cloned()).collect();
            let Some(all) = all else { return self.para_top(i) };
            *kept = Some((without.to_owned(), self.settle(&all, Some(without)).tops));
        }
        kept.as_ref().and_then(|k| k.1.get(i)).copied().unwrap_or(0.0)
    }

    /// The top of page `page`'s text.
    fn page_top(&self, page: usize) -> f32 {
        self.paper.map_or(0.0, |p| GAP + page as f32 * (p.h + GAP) + p.margins[0])
    }

    /// The page `y` down, as shown, from 0, and how far down the paper that is.
    pub fn page_down(&self, y: f32) -> (usize, f32) {
        let y = y / self.zoom;
        let page = self.page_at(y).min(self.pages.saturating_sub(1));
        let (top, tall) = self.sheet(page).map_or((0.0, 0.0), |s| (s.0.y, s.0.h));
        (page, (y - top).clamp(0.0, tall))
    }

    pub fn is_bare(&self) -> bool {
        self.paper.is_some_and(|p| p.bare)
    }

    /// The page the row holding character `at` is on, from 0.
    pub fn page_of(&self, at: usize) -> usize {
        let (Some(p), Some(i)) = (self.paper, self.row_holding(at)) else { return 0 };
        ((self.placed[i].y - GAP) / (p.h + GAP)).max(0.0) as usize
    }

    /// What to have in view when the caret, `y` down and `h` tall as shown, is, in a view
    /// `room` tall: a little over and under it, and from the paper's top on a page's
    /// first row.
    pub fn round_caret(&self, y: f32, h: f32, room: f32) -> (f32, f32, f32) {
        let spare = ((room - h) / 3.0).max(0.0);
        let page_top = self.page_top(self.page_at(y / self.zoom)) * self.zoom;
        let margin = self.paper.map_or(0.0, |p| p.margins[0] + GAP) * self.zoom;
        let over = if y - page_top < h { margin } else { h };
        let (over, under) = (over.min(spare), h.min(spare));
        ((y - over).max(0.0), h + over + under, room)
    }

    pub fn height(&self) -> f32 {
        self.height * self.zoom
    }

    fn row(&self, i: usize) -> Row {
        let p = self.placed[i];
        self.rows[&self.rich.paras[p.para].id][p.row]
    }

    /// Character `at` as a paragraph and a byte in it.
    fn byte(&self, at: usize) -> (usize, usize) {
        let (i, off) = self.rich.place(at);
        let text = &self.rich.paras[i].text;
        (i, text.char_indices().nth(off).map_or(text.len(), |(b, _)| b))
    }

    /// Which placed row holds character `at`: at a wrap, the row it starts.
    fn row_holding(&self, at: usize) -> Option<usize> {
        let (para, byte) = self.byte(at);
        let first = *self.firsts.get(para)?;
        let next = self.firsts.get(para + 1).copied().unwrap_or(self.placed.len());
        (first..next).rev().find(|&i| self.row(i).from <= byte).or(Some(first))
    }

    /// The x of `byte` in placed row `i`, from the column's left.
    fn x_of(&mut self, fonts: &mut FontSystem, i: usize, byte: usize) -> f32 {
        let (p, r) = (self.placed[i], self.row(i));
        let para = self.rich.paras[p.para].clone();
        let within = if para.shape.picture.is_some() {
            if byte == 0 { r.x } else { r.x + r.w }
        } else if para.text.is_empty() || byte <= r.from {
            r.x
        } else {
            let (_, mut rows) = self.shape(fonts, p.para).rows(fonts, 0, 0);
            let Some(run) = rows.nth(p.row) else { return para.shape.indent + r.x };
            let at = run.glyphs.iter().find(|g| byte < g.end).map(|g| {
                // Inside a cluster: as far across as it is through its bytes.
                let k = byte.saturating_sub(g.start) as f32 / (g.end - g.start).max(1) as f32;
                g.x + g.w * k
            });
            at.unwrap_or(r.x + r.w)
        };
        para.shape.indent + within
    }

    /// The caret at character `at`: x, y and height, as shown.
    pub fn caret(&mut self, fonts: &mut FontSystem, at: usize) -> (f32, f32, f32) {
        let Some(i) = self.row_holding(at) else { return (0.0, 0.0, 16.0) };
        let (_, byte) = self.byte(at);
        let x = self.left() + self.x_of(fonts, i, byte);
        let z = self.zoom;
        (x * z, self.placed[i].y * z, self.row(i).h * z)
    }

    /// The last place in a row: its paragraph's end, or where it wraps, before the last
    /// space, as after that is the next row's start.
    fn last_place(&self, p: Placed) -> usize {
        let text = &self.rich.paras[p.para].text;
        match self.rows[&self.rich.paras[p.para].id].get(p.row + 1) {
            Some(next) => text[..next.from].char_indices().next_back().map_or(0, |(b, _)| b),
            None => text.len(),
        }
    }

    /// The character of placed row `i` nearest `x`, from the text's left as shown.
    fn nearest(&mut self, fonts: &mut FontSystem, i: usize, x: f32) -> usize {
        let p = self.placed[i];
        let r = self.row(i);
        let para = self.rich.paras[p.para].clone();
        let x = x / self.zoom - self.left() - para.shape.indent;
        let byte = if para.shape.picture.is_some() {
            if x < r.x + r.w / 2.0 { 0 } else { para.text.len() }
        } else if para.text.is_empty() {
            0
        } else {
            let tops: f32 = self.rows[&para.id][..p.row].iter().map(|r| r.h).sum();
            let hit = self.shape(fonts, p.para).hit(fonts, x.max(0.0), tops + r.h / 2.0);
            let byte = hit.map_or(r.to, |c| c.index);
            byte.min(self.last_place(p))
        };
        let before: usize = self.rich.paras[..p.para].iter().map(|p| p.chars() + 1).sum();
        before + para.text[..byte.min(para.text.len())].chars().count()
    }

    /// The character nearest (`x`, `y`), from the text's top left as shown.
    pub fn index_at(&mut self, fonts: &mut FontSystem, x: f32, y: f32) -> usize {
        let y = y / self.zoom;
        // The row it's on, or between rows, the nearer.
        let below = self.placed.partition_point(|p| p.y <= y);
        let on = below.saturating_sub(1);
        let i = match self.placed.get(below) {
            Some(next) if below > 0 && next.y - y < y - (self.placed[on].y + self.row(on).h) => below,
            _ => on,
        };
        if self.placed.is_empty() { 0 } else { self.nearest(fonts, i, x) }
    }

    /// Where the caret goes from `at` by `by` rows down (or up): the place there
    /// nearest where it is across. At the first and last, the text's ends.
    pub fn row_step(&mut self, fonts: &mut FontSystem, at: usize, by: isize) -> usize {
        let Some(i) = self.row_holding(at) else { return at };
        let to = i as isize + by;
        if to < 0 {
            return 0;
        }
        if to as usize >= self.placed.len() {
            return self.rich.paras.iter().map(|p| p.chars() + 1).sum::<usize>() - 1;
        }
        let (x, ..) = self.caret(fonts, at);
        self.nearest(fonts, to as usize, x)
    }

    /// How many rows `view` px of the document, as shown, is about, from `at`.
    pub fn rows_in(&self, at: usize, view: f32) -> isize {
        let h = self.row_holding(at).map_or(18.0, |i| self.row(i).h) * self.zoom;
        ((view / h.max(1.0)) as isize - 1).max(1)
    }

    /// The start and end of the row `at` is on.
    pub fn row_ends(&self, at: usize) -> Option<(usize, usize)> {
        let i = self.row_holding(at)?;
        let (p, r) = (self.placed[i], self.row(i));
        let para = &self.rich.paras[p.para];
        let before: usize = self.rich.paras[..p.para].iter().map(|p| p.chars() + 1).sum();
        let to = para.text[..self.last_place(p)].chars().count();
        Some((before + para.text[..r.from.min(r.to)].chars().count(), before + to))
    }

    /// Rectangles over characters `a..b`, a row each, among placed rows `among`.
    fn rects(
        &mut self,
        fonts: &mut FontSystem,
        a: usize,
        b: usize,
        among: std::ops::Range<usize>,
    ) -> Vec<Rect> {
        if a >= b || self.placed.is_empty() {
            return Vec::new();
        }
        let ((pa, ba), (pb, bb)) = (self.byte(a), self.byte(b));
        let (left, z) = (self.left(), self.zoom);
        let mut out = Vec::new();
        for i in among {
            let (p, r) = (self.placed[i], self.row(i));
            if p.para < pa || p.para > pb {
                continue;
            }
            let from = if p.para == pa { ba.max(r.from) } else { r.from };
            let to = if p.para == pb { bb.min(r.to) } else { r.to };
            let last = p.row + 1 == self.rows[&self.rich.paras[p.para].id].len();
            // A line break selected shows as a sliver.
            let sliver = if last && p.para < pb && from <= r.to { 5.0 } else { 0.0 };
            if from > to || (from == to && sliver == 0.0) {
                continue;
            }
            let indent = self.rich.paras[p.para].shape.indent;
            let x0 = if from == r.from { indent + r.x } else { self.x_of(fonts, i, from) };
            let x1 = if to == r.to { indent + r.x + r.w } else { self.x_of(fonts, i, to) };
            out.push(Rect { x: (left + x0) * z, y: p.y * z, w: (x1 - x0 + sliver) * z, h: r.h * z });
        }
        out
    }

    /// How many pieces placed row `i`'s paragraph is in above it: across pages, or over
    /// and under a thing, it's drawn once for each.
    fn pieces_above(&self, i: usize) -> u64 {
        let first = self.firsts[self.placed[i].para];
        let parts = |k: &usize| self.placed[*k].y - (self.placed[k - 1].y + self.row(k - 1).h) > 0.5;
        (first + 1..i + 1).filter(parts).count() as u64
    }

    /// The rectangles over characters `a..b`, as shown.
    pub fn selection(&mut self, fonts: &mut FontSystem, a: usize, b: usize) -> Vec<Rect> {
        let all = 0..self.placed.len();
        self.rects(fonts, a, b, all)
    }

    /// What shows between `from` and `to` px down, as shown, with `selected` marked:
    /// for [`crate::draw`], in px from the text's top left. `ready` says which
    /// pictures can be drawn.
    pub fn frame(
        &mut self,
        fonts: &mut FontSystem,
        from: f32,
        to: f32,
        selected: Option<(usize, usize)>,
        ready: &dyn Fn(&str) -> bool,
    ) -> Frame {
        let z = self.zoom;
        let left = self.left();
        let (from, to) = (from / z, to / z);
        let first = self.placed.partition_point(|p| p.y < from);
        // The row before may reach into it, tall as a picture is.
        let mut start = first;
        while start > 0 && self.placed[start - 1].y + self.row(start - 1).h > from {
            start -= 1;
        }
        let end = self.placed.partition_point(|p| p.y < to);
        let mut papers = Vec::new();
        let mut texts = Vec::new();
        if let Some(p) = self.paper {
            let tall = p.h + GAP;
            let shown =
                ((from / tall).max(0.0) as usize)..((to / tall).max(0.0) as usize + 1).min(self.pages);
            for page in shown {
                let (x, y) = (left - p.margins[3], GAP + page as f32 * tall);
                papers.push(json!([x * z, y * z, p.w * z, p.h * z]));
                if p.numbers {
                    let size = 12.0_f32;
                    let at = y + p.h - (p.margins[2] + size * 1.3) / 2.0;
                    texts.push(json!({
                        "slot": page as u64 * SLOTS + SLOTS - 1, "x": x * z, "y": at * z, "w": p.w * z,
                        "top": at * z, "bottom": (at + size * 1.3) * z, "size": size * z,
                        "text": (page + 1).to_string(), "align": "center",
                    }));
                }
            }
        }
        let (mut under, mut over, mut pictures) = (Vec::new(), Vec::new(), Vec::new());
        let mut chars: Option<(usize, usize)> = None;
        let mut i = start;
        while i < end {
            // The rows of one paragraph that are together: on one page.
            let (p, row) = (self.placed[i], self.row(i));
            let mut bottom = p.y + row.h;
            let mut n = 1;
            while i + n < end
                && self.placed[i + n].para == p.para
                && (self.placed[i + n].y - bottom).abs() < 0.5
            {
                bottom += self.row(i + n).h;
                n += 1;
            }
            let para = self.rich.paras[p.para].clone();
            let before = match chars {
                Some((at, c)) if at == p.para => c,
                Some((at, c)) => c + self.rich.paras[at..p.para].iter().map(|p| p.chars() + 1).sum::<usize>(),
                None => self.rich.paras[..p.para].iter().map(|p| p.chars() + 1).sum(),
            };
            chars = Some((p.para, before));
            let x = left + para.shape.indent;
            let wrap = self.wrap(&para);
            if !para.shape.marker.is_empty() && p.row == 0 {
                let look = para.look_at(0);
                let size = look.size.unwrap_or(self.font.size);
                // Level with the text of its row, whose tallest may be another.
                let y = p.y + (row.h - size * 1.3 * para.shape.line) / 2.0;
                let mut said = json!({
                    "slot": para.id as u64 * SLOTS + SLOTS - 2, "x": (x - 200.0 - MARKER_GAP) * z, "y": y * z, "w": 200.0 * z,
                    "top": p.y * z, "bottom": (p.y + row.h) * z, "size": size * z,
                    "text": para.shape.marker, "align": "right", "line": para.shape.line,
                });
                if let Some(f) = &look.family {
                    said["font"] = json!(&**f);
                }
                if let Some(c) = look.color {
                    said["color"] = json!(hex(c));
                }
                texts.push(said);
            }
            if let Some((blob, ..)) = &para.shape.picture {
                pictures.push(json!({
                    "blob": blob, "ready": ready(blob),
                    "x": (x + row.x) * z, "y": p.y * z, "w": row.w * z, "h": row.h * z,
                }));
            } else if !para.text.is_empty() {
                let above: f32 = self.rows[&para.id][..p.row].iter().map(|r| r.h).sum();
                texts.push(json!({
                    "slot": para.id as u64 * SLOTS + self.pieces_above(i) % (SLOTS - 2),
                    "x": x * z, "y": (p.y - above) * z, "w": wrap * z,
                    "top": p.y * z, "bottom": bottom * z, "size": self.font.size * z,
                    "text": para.text, "align": align_name(para.shape.align),
                    "runs": run_values(&para, z, self.font.size),
                }));
                let mut at = before;
                for (len, look) in &para.runs {
                    let (a, b) = (at, at + len);
                    at = b;
                    if !(look.underline || look.strike || look.highlight.is_some()) {
                        continue;
                    }
                    let size = look.size.unwrap_or(self.font.size) * z;
                    let ink = look.color.map(hex);
                    for r in self.rects(fonts, a, b, i..i + n) {
                        if let Some(c) = look.highlight {
                            under.push(json!([r.x, r.y, r.w, r.h, hex(c)]));
                        }
                        let thick = (size / 16.0).max(1.0);
                        // From the baseline, about a third of an em under the middle.
                        let base = r.y + r.h / 2.0 + size * 0.36;
                        if look.underline {
                            over.push(json!([r.x, base + size * 0.09, r.w, thick, ink]));
                        }
                        if look.strike {
                            over.push(json!([r.x, base - size * 0.3, r.w, thick, ink]));
                        }
                    }
                }
            }
            i += n;
        }
        let sel: Vec<Value> = selected
            .map(|(a, b)| self.rects(fonts, a, b, start..end))
            .unwrap_or_default()
            .into_iter()
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        Frame(json!({
            "papers": papers, "under": under, "sel": sel, "texts": texts, "over": over, "pictures": pictures,
        }))
    }

    /// Where things placed on its pages are measured from across: the paper's left edge,
    /// in px at the document's size from the text area's own left. Down, it's as rows are.
    pub fn paper_left(&self) -> f32 {
        self.paper.map_or(0.0, |p| self.left() - p.margins[3])
    }

    /// The paper of page `page`, and its margins' box, from [`Flow::paper_left`].
    pub fn sheet(&self, page: usize) -> Option<(Rect, Rect)> {
        let p = self.paper?;
        let paper = Rect { x: 0.0, y: GAP + page as f32 * (p.h + GAP), w: p.w, h: p.h };
        let [t, _, _, l] = p.margins;
        let (w, h) = p.room();
        Some((paper, Rect { x: l, y: paper.y + t, w, h }))
    }

    /// The top of page `page` or of the paragraph named, as `v` says: `{page}` (from 0)
    /// or `{para}`. A paragraph that's gone is the first page.
    pub fn anchor(&self, v: &Value) -> f32 {
        if let Some(name) = v.get("para").and_then(Value::as_str)
            && let Some(i) = self.rich.paras.iter().position(|p| p.shape.name.as_deref() == Some(name))
        {
            return self.para_top(i);
        }
        let page = v.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
        self.sheet(page.min(self.pages.saturating_sub(1))).map_or(0.0, |s| s.0.y)
    }

    /// Where paragraph `i` starts, or would if what goes with it took no room.
    fn para_top(&self, i: usize) -> f32 {
        self.tops.get(i).copied().unwrap_or(0.0)
    }

    /// Where the paragraph named is: its page, and how far down that it starts.
    pub fn whereabouts(&self, name: &str) -> Option<(usize, f32)> {
        let i = self.rich.paras.iter().position(|p| p.shape.name.as_deref() == Some(name))?;
        let y = self.para_top(i);
        let page = self.page_at(y);
        Some((page, y - self.sheet(page)?.0.y))
    }

    /// What `thing`, whose top is at `top` and middle at `middle`, would go with: the page
    /// its middle is on, and the paragraph that starts last above it there, or first on
    /// the page, with where that starts. The text is as it would be without `thing`, so
    /// that put there it's where it was.
    pub fn near(&self, thing: &str, top: f32, middle: f32) -> (usize, usize, f32) {
        let page = self.page_at(middle).min(self.pages.saturating_sub(1));
        let starts = |i: usize| self.top_without(thing, i);
        let on = |i: &usize| self.page_at(starts(*i)) == page;
        // They're in order, so the ones that start above are the first of them.
        let (mut above, mut end) = (0, self.tops.len());
        while above < end {
            let half = (above + end) / 2;
            if starts(half) <= top { above = half + 1 } else { end = half }
        }
        let last = above.checked_sub(1).filter(on);
        let first = Some(above).filter(|&i| i < self.tops.len()).filter(on);
        // On a page no paragraph starts on, the one that's gone on onto it.
        let para = last.or(first).unwrap_or(above.saturating_sub(1));
        (page, para, starts(para))
    }

    /// Whether there are words, or a picture, at (`x`, `y`), from the paper's left.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        let end = self.placed.partition_point(|p| p.y <= y);
        let Some(i) = end.checked_sub(1) else { return false };
        let (p, row) = (self.placed[i], self.row(i));
        let left = self.left() - self.paper_left() + self.rich.paras[p.para].shape.indent + row.x;
        y < p.y + row.h && row.w > 0.0 && (left..left + row.w).contains(&x)
    }

    fn page_at(&self, y: f32) -> usize {
        self.paper.map_or(0, |p| ((y - GAP) / (p.h + GAP)).max(0.0) as usize)
    }

    /// Page `page`, at the document's own size, to export: its size, and what's on it
    /// from its top left corner less `at`, where its text's top left is.
    pub fn page(
        &mut self,
        fonts: &mut FontSystem,
        page: usize,
        ready: &dyn Fn(&str) -> bool,
    ) -> Option<Page> {
        let paper = self.paper?;
        let zoom = std::mem::replace(&mut self.zoom, 1.0);
        let top = GAP + page as f32 * (paper.h + GAP);
        // What's on this page alone: no row starts in the gap between them.
        let mut frame = self.frame(fonts, top, top + paper.h, None, ready);
        self.zoom = zoom;
        frame.0["papers"] = json!([]);
        let left = self.left() - paper.margins[3];
        Some(((paper.w, paper.h), (left, top), frame))
    }
}

fn hex(c: Rgba) -> String {
    let [r, g, b, a] = c.0;
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn text_align(a: crate::scene::Align) -> Option<TextAlign> {
    use crate::scene::Align as A;
    match a {
        A::Left => None,
        A::FlushLeft => Some(TextAlign::Left),
        A::Center => Some(TextAlign::Center),
        A::Right => Some(TextAlign::Right),
        A::Justified => Some(TextAlign::Justified),
    }
}

fn align_name(a: crate::scene::Align) -> &'static str {
    use crate::scene::Align as A;
    match a {
        A::Left | A::FlushLeft => "left",
        A::Center => "center",
        A::Right => "right",
        A::Justified => "justify",
    }
}

/// Paragraph `p`'s runs as a label's `runs` say them, `zoom` times their size.
fn run_values(p: &Para, zoom: f32, base: f32) -> Vec<Value> {
    let mut chars = p.text.chars();
    p.runs
        .iter()
        .map(|(n, l)| {
            let text: String = chars.by_ref().take(*n).collect();
            let mut v = json!({"text": text, "size": l.size.unwrap_or(base) * zoom});
            if let Some(f) = &l.family {
                v["font"] = json!(&**f);
            }
            v["weight"] = json!(l.weight.unwrap_or(400));
            if let Some(i) = l.italic {
                v["italic"] = json!(i);
            }
            if let Some(c) = l.color {
                v["color"] = json!(hex(c));
            }
            if p.shape.line != 1.0 {
                v["line"] = json!(p.shape.line);
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: Paper =
        Paper { w: 400.0, h: 300.0, margins: [50.0; 4], numbers: false, least: 1, bare: false };

    fn rich(paras: Value) -> Rich {
        let mut r = Rich::default();
        assert!(r.change(0, (0, 0), paras.as_array().unwrap(), None));
        r
    }

    fn p(text: &str) -> Value {
        json!({"runs": [{"text": text, "size": 16}]})
    }

    fn flow(paras: Value, paper: Option<Paper>) -> (Flow, FontSystem) {
        let mut fonts = crate::fonts::ui_only();
        let mut f = Flow { rich: rich(paras), ..Flow::default() };
        f.set_paper(paper, 1.0);
        f.lay_out(&mut fonts, &Font { size: 16.0, ..Font::default() }, 600.0);
        (f, fonts)
    }

    fn typed(at: usize, delete: usize, insert: &str) -> Splice {
        Splice { at, delete, insert: insert.into() }
    }

    fn looks(r: &Rich) -> Vec<Vec<(usize, Option<u16>)>> {
        r.paras.iter().map(|p| p.runs.iter().map(|(n, l)| (*n, l.weight)).collect()).collect()
    }

    /// Where each row starts, from its page's text top, with the page.
    fn starts(f: &Flow) -> Vec<(usize, usize, f32)> {
        f.placed.iter().map(|p| (p.para, f.page_at(p.y), p.y - f.page_top(f.page_at(p.y)))).collect()
    }

    fn avoiding(f: &mut Flow, fonts: &mut FontSystem, list: Value) {
        f.set_avoid(Some(&list));
        f.lay_out(fonts, &Font { size: 16.0, ..Font::default() }, 600.0);
    }

    fn named(name: &str, text: &str) -> Value {
        json!({"name": name, "runs": [{"text": text, "size": 16}]})
    }

    #[test]
    fn text_goes_above_and_below_a_thing_on_a_page() {
        let (mut f, mut fonts) = flow(json!([p("one"), p("two"), p("three")]), Some(PAPER));
        let h = f.row(0).h;
        // From half way down the second row, less the margin, 60 tall.
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 0}, "y": 50.0 + h * 1.5, "h": 60}]));
        let got: Vec<f32> = starts(&f).iter().map(|s| s.2).collect();
        assert_eq!(got, [0.0, h * 1.5 + 60.0, h * 2.5 + 60.0]);
        // One that fills a page leaves it to the thing.
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 0}, "y": 0, "h": 300}]));
        assert!(starts(&f).iter().all(|s| s.1 == 1), "{:?}", starts(&f));
        avoiding(&mut f, &mut fonts, json!([]));
        assert_eq!(starts(&f)[2], (2, 0, h * 2.0));
    }

    #[test]
    fn a_thing_that_goes_with_a_paragraph_is_where_that_would_start() {
        let (mut f, mut fonts) = flow(json!([p("one"), named("b", "two"), p("three")]), Some(PAPER));
        let h = f.row(0).h;
        let (top, pin) = (f.page_top(0), json!({"para": "b"}));
        avoiding(&mut f, &mut fonts, json!([{"object": "x", "on": pin, "y": 0, "h": 50}]));
        assert_eq!(f.anchor(&pin), top + h, "it doesn't follow what it pushes down");
        assert_eq!(starts(&f)[1].2, h + 50.0);
        // Taken down to under "three", it goes with that, which will have moved up.
        let (page, para, starts_at) = f.near("x", top + h * 3.0 + 50.0, top + h * 3.0 + 75.0);
        assert_eq!((page, para, starts_at), (0, 2, top + h * 2.0));
        // With no room left for it, both go to the next page.
        let (mut f, mut fonts) = flow(json!([p("one"), p("two"), named("b", "three")]), Some(PAPER));
        avoiding(&mut f, &mut fonts, json!([{"object": "x", "on": pin, "y": 0, "h": 165}]));
        assert_eq!((f.anchor(&pin), starts(&f)[2]), (f.page_top(1), (2, 1, 165.0)));
        assert_eq!(f.whereabouts("b"), Some((1, 50.0)));
    }

    #[test]
    fn typing_takes_the_look_before_it_and_at_a_start_the_look_after() {
        let mut r =
            rich(json!([{"runs": [{"text": "one "}, {"text": "bold", "weight": "bold"}, {"text": " end"}]}]));
        r.splice(&typed(8, 0, "er"), None);
        assert_eq!(r.text(), "one bolder end");
        assert_eq!(looks(&r), [[(4, None), (6, Some(700)), (4, None)]]);
        r.splice(&typed(0, 0, "x"), None);
        assert_eq!(looks(&r)[0][0], (5, None));
        // A look asked for wins.
        r.typing = Some(Arc::new(Look::of(&json!({"weight": "bold"}))));
        let look = r.splice(&typed(0, 0, "y"), None);
        assert_eq!(look.said, *json!({"weight": "bold"}).as_object().unwrap());
        assert_eq!(looks(&r)[0][0], (1, Some(700)));
    }

    /// Writer's model.ts makes them too: the two must come to the same.
    #[test]
    fn the_app_and_the_area_make_the_same_edit_the_same_way() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("splices.json")).unwrap();
        let look = |v: &Value| json!({"own": v.as_str().unwrap_or_default()});
        for c in &cases {
            let read = |side: &str| {
                let paras: Vec<Value> = (c[side].as_array().unwrap().iter())
                    .map(|p| {
                        let mut made = p.clone();
                        let runs = p["runs"].as_array().unwrap();
                        let run = |r: &Value| json!({"text": r[0], "own": r[1]});
                        made["runs"] = runs.iter().map(run).collect();
                        let end = p.get("end").or(runs.last().map(|r| &r[1])).unwrap_or(&Value::Null);
                        made["end"] = look(end);
                        made
                    })
                    .collect();
                rich(json!(paras))
            };
            let (mut was, now) = (read("was"), read("now"));
            let n = |k: &str| c[k].as_u64().unwrap() as usize;
            let s = typed(n("at"), n("remove"), c["insert"].as_str().unwrap());
            was.splice(&s, Some(Arc::new(Look::of(&look(&c["look"])))));
            let all = |r: &Rich| -> Vec<_> {
                let one = |p: &Arc<Para>| (p.text.clone(), p.runs.clone(), p.end.clone(), p.shape.clone());
                r.paras.iter().map(one).collect()
            };
            assert_eq!(all(&was), all(&now), "{}", c["says"]);
        }
    }

    #[test]
    fn return_splits_a_paragraph_and_deleting_the_break_joins_it() {
        let mut r = rich(json!([{"align": "center", "break": true, "runs": [{"text": "héllo"}]}, p("two")]));
        r.splice(&typed(2, 0, "\n"), None);
        assert_eq!(r.text(), "hé\nllo\ntwo");
        let align: Vec<_> = r.paras.iter().map(|p| (p.shape.align, p.shape.breaks)).collect();
        use crate::scene::Align::{Center, Left};
        assert_eq!(align, [(Center, true), (Center, false), (Left, false)], "a page break is the first's");
        r.splice(&typed(2, 1, ""), None);
        assert_eq!(r.text(), "héllo\ntwo");
        // An empty paragraph gives way to what comes into it.
        let mut r = rich(json!([p(""), {"align": "right", "runs": [{"text": "x"}]}]));
        r.splice(&typed(0, 1, ""), None);
        assert_eq!(r.paras[0].shape.align, crate::scene::Align::Right);
    }

    #[test]
    fn a_change_made_to_an_older_document_keeps_what_was_typed_since() {
        let mut r = rich(json!([p("one"), p("two")]));
        r.splice(&typed(3, 0, "!"), None);
        assert_eq!(r.rev, 1);
        // The app had not heard of the "!" yet.
        r.splice(&typed(4, 0, "?"), None);
        let heading = json!([{"align": "center", "runs": [{"text": "one!", "weight": "bold"}]}]);
        assert!(r.change(1, (0, 1), heading.as_array().unwrap(), None));
        assert_eq!((r.text().as_str(), r.rev), ("one!?\ntwo", 2));
        // What was typed since looks as the app was told it does.
        assert_eq!(looks(&r)[0], [(4, Some(700)), (1, None)]);
        // Too far back to know what it was.
        let mut r = rich(json!([p("")]));
        for i in 0..100 {
            r.splice(&typed(i, 0, "a"), None);
        }
        assert!(!r.change(2, (0, 1), &[p("b")], None));
        assert_eq!(r.text().len(), 100, "left as it was");
    }

    /// Writer's tests make these too.
    #[test]
    fn what_was_typed_while_a_change_came_goes_where_it_was_meant() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("crossings.json")).unwrap();
        for c in &cases {
            let paras = |k: &str| {
                json!(c[k].as_array().unwrap().iter().map(|t| p(t.as_str().unwrap())).collect::<Vec<_>>())
            };
            let mut r = rich(paras("was"));
            for e in c["typed"].as_array().unwrap() {
                let n = |i: usize| e[i].as_u64().unwrap() as usize;
                r.splice(&typed(n(0), n(1), e[2].as_str().unwrap()), None);
            }
            let n = |k: &str| c[k].as_u64().unwrap() as usize;
            let mut select = [n("select"); 2];
            let change = paras("insert");
            assert!(r.change(0, (n("at"), n("remove")), change.as_array().unwrap(), Some(&mut select)));
            assert_eq!(r.text(), c["now"].as_str().unwrap(), "{}", c["says"]);
            assert_eq!(select[0], n("selected"), "{}", c["says"]);
        }
    }

    #[test]
    fn a_picture_goes_with_its_character() {
        let picture = json!({"picture": {"blob": "b", "w": 600, "h": 300}});
        let mut r = rich(json!([p("a"), picture, p("b")]));
        assert_eq!(r.text(), "a\n\u{fffc}\nb");
        assert_eq!((r.by_picture(2), r.by_picture(3), r.by_picture(1)), (Some(true), Some(false), None));
        r.splice(&typed(2, 1, ""), None);
        assert_eq!(r.pictures().count(), 0);
        // Drawn as big as there's room for.
        let (f, _) = flow(json!([picture]), Some(PAPER));
        assert_eq!((f.row(0).w, f.row(0).h), (300.0, 150.0));
    }

    #[test]
    fn rows_that_dont_fit_go_on_the_next_page_two_or_more_together() {
        // 200 px of page holds nine rows of 20.8.
        let many = "word ".repeat(400);
        let (f, _) = flow(json!([p(&many)]), Some(PAPER));
        assert!(f.pages() > 2);
        let bottoms = f.placed.iter().enumerate().map(|(i, p)| p.y + f.row(i).h);
        for (at, bottom) in f.placed.iter().zip(bottoms) {
            let page = f.page_at(at.y);
            let top = f.page_top(page);
            assert!(at.y >= top && bottom <= top + 200.1, "{at:?} is on page {page}");
        }
        let rows = |f: &Flow, page: usize| f.placed.iter().filter(|p| f.page_at(p.y) == page).count();
        assert_eq!(rows(&f, 0), 9);
        // Eight rows, then a paragraph of a few: its first isn't left alone at the foot.
        let mut paras: Vec<Value> = (0..8).map(|_| p("x")).collect();
        paras.push(p(&"word ".repeat(30)));
        let (f, _) = flow(json!(paras), Some(PAPER));
        assert!(f.placed.len() >= 11);
        assert_eq!(rows(&f, 0), 8);
    }

    #[test]
    fn a_heading_goes_with_what_it_heads_and_a_break_starts_a_page() {
        let mut paras: Vec<Value> = (0..8).map(|_| p("x")).collect();
        paras.push(json!({"keep": true, "runs": [{"text": "Heading", "size": 16}]}));
        paras.push(p("under it"));
        let (f, _) = flow(json!(paras), Some(PAPER));
        assert_eq!(f.page_at(f.placed[8].y), 1, "not alone at the foot of the first");
        assert_eq!(f.page_at(f.placed[7].y), 0);
        let (f, _) = flow(json!([p("a"), {"break": true, "runs": [{"text": "b"}]}]), Some(PAPER));
        assert_eq!((f.pages(), f.page_of(0), f.page_of(2)), (2, 0, 1));
    }

    #[test]
    fn a_click_where_a_caret_is_finds_its_character_at_any_zoom() {
        let text = "Some words that are long enough to go over more than one row of the page, and on.";
        let paras = json!([
            {"align": "center", "runs": [{"text": "Title", "size": 30}]},
            {"indent": 24, "marker": "•", "before": 10, "runs": [{"text": text, "size": 16}]},
            {"align": "justify", "runs": [{"text": text, "size": 16}, {"text": " É!", "size": 20}]},
            p(""),
        ]);
        for zoom in [1.0, 1.5] {
            let (mut f, mut fonts) = flow(paras.clone(), Some(PAPER));
            f.set_paper(Some(PAPER), zoom);
            f.lay_out(&mut fonts, &Font { size: 16.0, ..Font::default() }, 600.0 * zoom);
            let n = f.rich.text().chars().count();
            for at in 0..=n {
                let (x, y, h) = f.caret(&mut fonts, at);
                assert_eq!(f.index_at(&mut fonts, x + 0.1, y + h / 2.0), at, "at {zoom}");
            }
            // Down from the top gets to the bottom, a row at a time, and up again.
            let (mut at, mut steps) = (0, 0);
            while at < n && steps < 50 {
                at = f.row_step(&mut fonts, at, 1);
                steps += 1;
            }
            assert_eq!(steps, f.placed.len() - 1);
        }
    }

    #[test]
    fn what_shows_is_only_whats_in_view() {
        let paras: Vec<Value> = (0..200).map(|i| p(&format!("Paragraph {i}"))).collect();
        let (mut f, mut fonts) = flow(json!(paras), Some(PAPER));
        let shown = f.frame(&mut fonts, 0.0, 300.0, Some((0, 1500)), &|_| true).0;
        let texts = shown["texts"].as_array().unwrap();
        assert!((5..12).contains(&texts.len()), "{}", texts.len());
        assert_eq!(shown["sel"].as_array().unwrap().len(), texts.len());
        assert_eq!(shown["papers"].as_array().unwrap().len(), 1);
        // With no pages it's one long one, as wide as there's room.
        let (f, _) = flow(json!([p("a"), p("b")]), None);
        assert_eq!((f.pages(), f.placed[1].y), (1, 16.0 * 1.3));
    }
}
