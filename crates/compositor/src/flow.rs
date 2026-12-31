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
/// Text goes beside a thing where there's this much room or more, in px.
const NARROWEST: f32 = 96.0;
/// How many pieces' rows are kept before they're worked out anew.
const PIECES: usize = 512;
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
    /// The address it goes to.
    link: Option<Arc<str>>,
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
            link: m.get("link").and_then(Value::as_str).filter(|l| !l.is_empty()).map(Arc::from),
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
    /// The paper from it on, if that's another: it starts a page too.
    section: Option<Paper>,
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
            section: m.get("section").and_then(Paper::of),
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

    /// It from byte `from` on.
    fn rest(&self, from: usize) -> Para {
        let chars = self.text[..from].chars().count();
        let (text, runs) = (self.text[from..].to_owned(), self.cut(chars, usize::MAX));
        Para { id: self.id, text, runs, end: self.end.clone(), shape: self.shape.clone() }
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
        self.paras.get(self.place(at).0).is_some_and(|p| p.shape.breaks || p.shape.section.is_some())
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
        // The paper from there on stays.
        let shape = if j > i && from == 0 {
            Shape { section: first.shape.section.or(last.shape.section), ..last.shape.clone() }
        } else {
            first.shape.clone()
        };
        // A paragraph split off is as the one it's from, but for what's only once.
        let next = Shape { breaks: false, section: None, picture: None, ..shape.clone() };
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
    /// Pages face each other, as a book's: the left margin is the inside one, so it's
    /// on the right of every second page.
    pub facing: bool,
}

impl Paper {
    /// An area's `pages`, if it's a page to lay text out on.
    pub fn of(v: &Value) -> Option<Paper> {
        let n = |v: Option<&Value>| v.and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite());
        let (w, h) = (n(v.get("w"))?.clamp(48.0, 8000.0), n(v.get("h"))?.clamp(48.0, 8000.0));
        let m = v.get("margins").and_then(Value::as_array);
        let side = |i: usize, most: f32| n(m.and_then(|m| m.get(i))).unwrap_or(96.0).clamp(0.0, most * 0.4);
        Some(Paper {
            w,
            h,
            margins: [side(0, h), side(1, w), side(2, h), side(3, w)],
            numbers: v.get("numbers").and_then(Value::as_bool) == Some(true),
            least: v.get("least").and_then(Value::as_u64).unwrap_or(1).clamp(1, MOST_LEAST) as usize,
            bare: v.get("bare").and_then(Value::as_bool) == Some(true),
            facing: v.get("facing").and_then(Value::as_bool) == Some(true),
        })
    }

    fn room(&self) -> (f32, f32) {
        let [t, r, b, l] = self.margins;
        ((self.w - l - r).max(20.0), (self.h - t - b).max(20.0))
    }
}

/// The pages, down from the first: each's paper, its margins as they are on that page,
/// and where its top is.
#[derive(Debug, Clone, Default)]
struct Sheets {
    all: Vec<(Paper, f32)>,
}

impl Sheets {
    /// Have page `page`, those there aren't yet being `paper`.
    fn have(&mut self, page: usize, paper: Option<Paper>) {
        let Some(paper) = paper else { return };
        while self.all.len() <= page {
            let mut own = paper;
            if paper.facing && self.all.len() % 2 == 1 {
                own.margins.swap(1, 3);
            }
            self.all.push((own, self.height()));
        }
    }

    fn get(&self, page: usize) -> Option<(Paper, f32)> {
        self.all.get(page).copied()
    }

    /// The top of page `page`'s text.
    fn text_top(&self, page: usize) -> f32 {
        self.get(page).map_or(0.0, |(p, top)| top + p.margins[0])
    }

    /// The page at `y`, or over it in the gap between two.
    fn at(&self, y: f32) -> usize {
        self.all.partition_point(|s| s.1 <= y).saturating_sub(1)
    }

    /// Where the next would start, or the last ends with the room under it.
    fn height(&self) -> f32 {
        self.all.last().map_or(GAP, |(p, top)| top + p.h + GAP)
    }

    /// The left of page `page`, in the middle of `room` across if it's no wider.
    fn left(&self, page: usize, room: f32) -> f32 {
        self.get(page).map_or(0.0, |(p, _)| ((room - p.w) / 2.0).max(0.0))
    }
}

/// Part of a paragraph that's wrapped by itself: its text from byte `from` on, in rows
/// `wrap` wide and `left` across the text column. One with nothing beside it is one of
/// these; beside a thing, there's another wherever the room changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    from: usize,
    left: f32,
    wrap: f32,
}

/// A [`Piece`], to look it up by.
type PieceKey = (usize, u32, u32);

impl Piece {
    fn key(&self) -> PieceKey {
        (self.from, self.left.to_bits(), self.wrap.to_bits())
    }
}

/// A row of a paragraph: how tall it is, and the text across it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    piece: Piece,
    /// Which row of its piece it is, and how tall those above it there are.
    nth: usize,
    above: f32,
    h: f32,
    x: f32,
    w: f32,
    /// Its text, in bytes of the paragraph's.
    from: usize,
    to: usize,
}

/// How wide the text column of some paper is, and how tall.
type Room = (f32, f32);

/// Where a paragraph starts: its page, and how far down that page's text.
type Top = (usize, f32);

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

/// Room on the pages that no text goes in: from `y` down from `on`, `h` tall. Text goes
/// beside it if it says where it is `across` the paper: its left and right.
#[derive(Debug, Clone, PartialEq)]
struct Avoid {
    /// The object it's for.
    name: Option<Arc<str>>,
    on: On,
    y: f32,
    h: f32,
    across: Option<(f32, f32)>,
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
        let across = n("x").zip(n("w")).map(|(x, w)| (x, x + w.max(0.0)));
        Some(Avoid { name: word(v.get("object")), on, y: n("y")?, h: n("h").filter(|h| *h > 0.0)?, across })
    }
}

/// An [`Avoid`] on its page, from where the text there starts, down and across.
#[derive(Debug, Clone, Copy)]
struct Band {
    top: f32,
    bottom: f32,
    across: Option<(f32, f32)>,
}

/// The room for a row `h` tall from `y` down, past `bands`, in a column `wide`: how far
/// down, and its left and width. It's beside a thing if there's `least` across there, on
/// the side with more of it, or else below.
fn room_for(bands: &[Band], mut y: f32, h: f32, wide: f32, indent: f32, least: f32) -> (f32, f32, f32) {
    let all = (wide - indent).max(20.0);
    loop {
        let on: Vec<&Band> = bands.iter().filter(|b| y + 0.01 < b.bottom && y + h > b.top + 0.01).collect();
        if on.is_empty() {
            return (y, indent, all);
        }
        let Some(mut across) = on.iter().map(|b| b.across).collect::<Option<Vec<_>>>() else {
            let whole = on.iter().filter(|b| b.across.is_none());
            y = whole.map(|b| b.bottom).fold(y, f32::max);
            continue;
        };
        across.retain(|a| a.1 > 0.0 && a.0 < wide);
        if across.is_empty() {
            return (y, indent, all);
        }
        across.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut best, mut at) = ((0.0, 0.0), 0.0_f32);
        for (from, to) in across.into_iter().chain([(wide, wide)]) {
            if from - at > best.1 {
                best = (at, from - at);
            }
            at = at.max(to);
        }
        if best.1 - indent >= least.min(all) {
            return (y, best.0 + indent, best.1 - indent);
        }
        y = on.iter().map(|b| b.bottom).fold(f32::MAX, f32::min);
    }
}

/// The rows of a paragraph that fit on a page.
#[derive(Default)]
struct Fill {
    /// Each with how far down it is.
    rows: Vec<(Row, f32)>,
    /// The first that didn't fit, and how many there are from there on.
    next: Option<Row>,
    left: usize,
}

impl Fill {
    /// How many of them to put there: two or more on either side of the break. `start`
    /// is whether these are the paragraph's first.
    fn keep(&self, start: bool) -> usize {
        let fit = match self.left {
            0 => return self.rows.len(),
            1 => (self.rows.len() + 1).saturating_sub(2),
            _ => self.rows.len(),
        };
        if start && fit < 2 { 0 } else { fit }
    }
}

/// Where the rows go: see [`Flow::settle`].
#[derive(Debug, Default)]
struct Laid {
    placed: Vec<Placed>,
    firsts: Vec<usize>,
    /// The page each paragraph would start on, and how far down its text.
    tops: Vec<Top>,
    /// The rows of the paragraphs that aren't in one piece, by which they are.
    beside: HashMap<usize, Arc<[Row]>>,
    sheets: Sheets,
    height: f32,
}

/// A page to export: where it is as things are placed, and what's on it.
pub type Page = (Rect, Frame);

/// What of a document shows: see [`Flow::frame`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame(pub Value);

pub struct Flow {
    pub rich: Rich,
    font: Font,
    paper: Option<Paper>,
    /// The paragraphs that start on another paper, in order, and which.
    sections: Vec<(usize, Paper)>,
    sheets: Sheets,
    zoom: f32,
    /// The room across, at the document's size.
    width: f32,
    /// Each paragraph's rows, by its id, and the room on a page they're broken for.
    rows: HashMap<u32, (Room, Arc<[Row]>)>,
    /// The rows of pieces that aren't the whole of one, by its id too.
    pieces: HashMap<(u32, PieceKey), Arc<[Row]>>,
    /// The rows of the paragraphs that aren't in one piece, by which they are.
    beside: HashMap<usize, Arc<[Row]>>,
    /// The text of those looked at last, newest last.
    shaped: Vec<((u32, PieceKey), Paragraphs)>,
    placed: Vec<Placed>,
    /// Where each paragraph's first row is in `placed`.
    firsts: Vec<usize>,
    /// Where each paragraph would start if what goes with it took no room.
    tops: Arc<[Top]>,
    /// What its text makes room for.
    avoid: Vec<Avoid>,
    /// `tops` without the thing named, as last asked for.
    without: Option<(String, Arc<[Top]>)>,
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
            sections: Vec::new(),
            sheets: Sheets::default(),
            zoom: 1.0,
            width: 0.0,
            rows: HashMap::new(),
            pieces: HashMap::new(),
            beside: HashMap::new(),
            shaped: Vec::new(),
            placed: Vec::new(),
            firsts: Vec::new(),
            tops: Arc::from([]),
            avoid: Vec::new(),
            without: None,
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
    /// `y` down from what it's on. With `x` and `w` as well, across the paper, it goes
    /// beside it too.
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
        self.pieces.clear();
        self.shaped.clear();
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn pages(&self) -> usize {
        self.pages
    }

    /// The paper paragraph `i` is on.
    fn paper_of(&self, i: usize) -> Option<Paper> {
        let n = self.sections.partition_point(|s| s.0 <= i);
        n.checked_sub(1).map(|n| self.sections[n].1).or(self.paper)
    }

    /// How wide the column paragraph `i` is in is, and how tall.
    fn room(&self, i: usize) -> Room {
        self.paper_of(i).map_or((self.width, f32::MAX), |p| p.room())
    }

    /// The left of the text column of the page `y` down, `width` being the room across at
    /// the document's size.
    fn left(&self, y: f32) -> f32 {
        let page = self.sheets.at(y);
        self.sheets.get(page).map_or(0.0, |(p, _)| self.sheets.left(page, self.width) + p.margins[3])
    }

    /// Paragraph `i` with nothing beside it: as wide as its column.
    fn whole(&self, i: usize) -> Piece {
        let left = self.rich.paras[i].shape.indent;
        Piece { from: 0, left, wrap: (self.room(i).0 - left).max(20.0) }
    }

    /// `piece` of paragraph `i`'s text, shaped.
    fn shape(&mut self, fonts: &mut FontSystem, i: usize, piece: Piece) -> &mut Paragraphs {
        let p = self.rich.paras[i].clone();
        let key = (p.id, piece.key());
        if let Some(at) = self.shaped.iter().rposition(|s| s.0 == key) {
            let s = self.shaped.remove(at);
            self.shaped.push(s);
        } else {
            if self.shaped.len() >= SHAPED {
                self.shaped.remove(0);
            }
            let p = if piece.from > 0 { Arc::new(p.rest(piece.from)) } else { p };
            let runs = p.shaped(1.0, self.font.size);
            let align = text_align(p.shape.align);
            let made = Paragraphs::rich(fonts, &p.text, &self.font, Some(piece.wrap), align, runs);
            self.shaped.push((key, made));
        }
        &mut self.shaped.last_mut().expect("just pushed").1
    }

    fn rows_of(&mut self, fonts: &mut FontSystem, i: usize) -> Arc<[Row]> {
        let p = self.rich.paras[i].clone();
        let room = self.room(i);
        if let Some((_, rows)) = self.rows.get(&p.id).filter(|r| r.0 == room) {
            return rows.clone();
        }
        let rows = self.broken(fonts, i, self.whole(i));
        self.rows.insert(p.id, (room, rows.clone()));
        rows
    }

    /// The rows of `piece` of paragraph `i`, and which of them is its first: with all the
    /// room there is, they're the paragraph's own from there on.
    fn rows_from(&mut self, fonts: &mut FontSystem, i: usize, piece: Piece) -> (Arc<[Row]>, usize) {
        let p = self.rich.paras[i].clone();
        if piece == (Piece { from: piece.from, ..self.whole(i) }) {
            let rows = self.rows_of(fonts, i);
            if let Some(k) = rows.iter().position(|r| r.from == piece.from) {
                return (rows, k);
            }
        }
        let key = (p.id, piece.key());
        if let Some(rows) = self.pieces.get(&key) {
            return (rows.clone(), 0);
        }
        let rows = self.broken(fonts, i, piece);
        self.pieces.insert(key, rows.clone());
        (rows, 0)
    }

    /// `piece` of paragraph `i`, broken into rows.
    fn broken(&mut self, fonts: &mut FontSystem, i: usize, piece: Piece) -> Arc<[Row]> {
        let p = self.rich.paras[i].clone();
        let alone = |h: f32, w: f32| {
            let x = match p.shape.align {
                crate::scene::Align::Center => ((piece.wrap - w) / 2.0).max(0.0),
                crate::scene::Align::Right => (piece.wrap - w).max(0.0),
                _ => 0.0,
            };
            Arc::from([Row { piece, nth: 0, above: 0.0, h, x, w, from: piece.from, to: p.text.len() }])
        };
        if let Some((w, h)) = self.picture_size(i) {
            return alone(h, w);
        }
        if p.text.len() == piece.from {
            return alone(p.end.size.unwrap_or(self.font.size) * 1.3 * p.shape.line, 0.0);
        }
        let (_, rows) = self.shape(fonts, i, piece).rows(fonts, 0, 0);
        let mut above = 0.0;
        rows.enumerate()
            .map(|(nth, r)| {
                let x = r.glyphs.iter().map(|g| g.x).fold(f32::MAX, f32::min);
                let end = r.glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max);
                let x = if r.glyphs.is_empty() { 0.0 } else { x };
                above += r.line_height;
                Row {
                    piece,
                    nth,
                    above: above - r.line_height,
                    h: r.line_height,
                    x,
                    w: end - x,
                    from: piece.from + r.glyphs.iter().map(|g| g.start).min().unwrap_or(0),
                    to: piece.from + r.glyphs.iter().map(|g| g.end).max().unwrap_or(0),
                }
            })
            .collect()
    }

    /// The rows of paragraph `i` from byte `from` on that fit in `room`, from `y` down
    /// past `bands`.
    fn fill(
        &mut self,
        fonts: &mut FontSystem,
        i: usize,
        from: usize,
        bands: &[Band],
        mut y: f32,
        room: f32,
    ) -> Fill {
        let p = self.rich.paras[i].clone();
        let (wide, indent) = (self.room(i).0, p.shape.indent);
        let least = self.picture_size(i).map_or(NARROWEST, |s| s.0);
        let (mut rows, mut k) = self.rows_from(fonts, i, Piece { from, ..self.whole(i) });
        let mut fill = Fill::default();
        while let Some(mut row) = rows.get(k).copied() {
            let mut to = y;
            if !bands.is_empty() {
                // Broken for the room there, it may be taller, and that room another.
                for _ in 0..4 {
                    let (down, left, wrap) = room_for(bands, y, row.h, wide, indent, least);
                    to = down;
                    if (left, wrap) == (row.piece.left, row.piece.wrap) {
                        break;
                    }
                    (rows, k) = self.rows_from(fonts, i, Piece { from: row.from, left, wrap });
                    row = rows[k];
                }
            }
            if to + row.h > room + 0.01 {
                (fill.next, fill.left) = (Some(row), rows.len() - k);
                break;
            }
            fill.rows.push((row, to));
            y = to + row.h;
            k += 1;
        }
        fill
    }

    /// How big paragraph `i`'s picture is drawn: its size, or what fits.
    fn picture_size(&self, i: usize) -> Option<(f32, f32)> {
        let (_, w, h) = self.rich.paras[i].shape.picture.as_ref()?;
        let k = (self.whole(i).wrap / w).min(self.room(i).1 / h).min(1.0);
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
        self.sections.clear();
        if self.paper.is_some() {
            let own = self.rich.paras.iter().enumerate();
            self.sections.extend(own.filter_map(|(i, p)| Some((i, p.shape.section?))));
        }
        let all: Vec<Arc<[Row]>> = (0..n).map(|i| self.rows_of(fonts, i)).collect();
        if self.rows.len() > 2 * n + 64 {
            let live: std::collections::HashSet<u32> = self.rich.paras.iter().map(|p| p.id).collect();
            self.rows.retain(|id, _| live.contains(id));
        }
        if self.pieces.len() > PIECES {
            self.pieces.clear();
        }
        let mut laid = self.settle(fonts, &all, None);
        self.without = None;
        if let Some(p) = self.paper {
            laid.sheets.have(p.least - 1, self.paper_of(n.saturating_sub(1)));
        }
        self.pages = laid.sheets.all.len().max(1);
        self.height = if self.paper.is_some() { laid.sheets.height() } else { laid.height };
        self.sheets = laid.sheets;
        (self.placed, self.firsts, self.tops) = (laid.placed, laid.firsts, laid.tops.into());
        self.beside = laid.beside;
    }

    /// Where every row goes, `all` being each paragraph's. Rows go under what they're to
    /// avoid, or beside it, but for the thing named `without`.
    ///
    /// What stays on a page is known before any row is placed. What goes with a paragraph
    /// is known as that one is reached, and only rows from there on make room for it: it's
    /// measured from where the paragraph would start without it, so the two don't push
    /// each other about.
    fn settle(&mut self, fonts: &mut FontSystem, all: &[Arc<[Row]>], without: Option<&str>) -> Laid {
        let mut laid = Laid::default();
        let across = |a: &Avoid, aside: f32| a.across.map(|(l, r)| (l - aside, r - aside));
        let mut bands: HashMap<usize, Vec<Band>> = HashMap::new();
        let mut pinned: HashMap<usize, Vec<&Avoid>> = HashMap::new();
        let avoid = self.avoid.clone();
        let mut with: HashMap<&str, Vec<&Avoid>> = HashMap::new();
        for a in avoid.iter().filter(|a| without.is_none() || a.name.as_deref() != without) {
            match &a.on {
                On::Page(page) => pinned.entry(*page).or_default().push(a),
                On::Para(name) => with.entry(name).or_default().push(a),
            }
        }
        // What's to avoid on a page there is.
        let on = |bands: &HashMap<usize, Vec<Band>>, sheets: &Sheets, page: usize| {
            if let Some(there) = bands.get(&page) {
                return there.clone();
            }
            let [inset, _, _, aside] = sheets.get(page).map_or([0.0; 4], |s| s.0.margins);
            let these = pinned.get(&page).into_iter().flatten();
            these
                .map(|a| Band { top: a.y - inset, bottom: a.y - inset + a.h, across: across(a, aside) })
                .collect()
        };
        // The page, and how far down its text.
        let (mut page, mut y, mut gap) = (0_usize, 0.0_f32, 0.0_f32);
        for (i, rows) in all.iter().enumerate() {
            let para = self.rich.paras[i].clone();
            let s = &para.shape;
            let paper = self.paper_of(i);
            let (wide, room) = self.room(i);
            let starts = |s: &Shape| paper.is_some() && (s.breaks || s.section.is_some());
            if starts(s) && y > 0.0 {
                (page, y) = (page + 1, 0.0);
            }
            if y > 0.0 {
                y += gap.max(s.before);
            }
            let tall: f32 = rows.iter().map(|r| r.h).sum();
            // What has to be on this page with it: enough of the next.
            let next = match all.get(i + 1) {
                Some(next) if s.keep && !starts(&self.rich.paras[i + 1].shape) => {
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
            let least = self.picture_size(i).map_or(NARROWEST, |s| s.0);
            let clear = |here: &[Band], y| room_for(here, y, first, wide, s.indent, least).0;
            laid.sheets.have(page, paper);
            let mut here = on(&bands, &laid.sheets, page);
            y = clear(&here, y);
            let mine = s.name.as_deref().and_then(|n| with.get(n)).map_or(&[][..], |w| w);
            // It starts where enough of its rows fit, and what goes with it too: if there's
            // no room left on this page, both are on the next.
            let mut fill = loop {
                let fill = self.fill(fonts, i, 0, &here, y, room);
                let off = |a: &&Avoid| y > 0.0 && y + a.y + a.h > room && a.y + a.h <= room;
                let fits = fill.keep(true) > 0 && !mine.iter().any(off);
                if fits || (y == 0.0 && here.is_empty()) {
                    break fill;
                }
                page += 1;
                laid.sheets.have(page, paper);
                here = on(&bands, &laid.sheets, page);
                y = clear(&here, 0.0);
            };
            laid.tops.push((page, y));
            if !mine.is_empty() {
                let aside = laid.sheets.get(page).map_or(0.0, |s| s.0.margins[3]);
                let these = mine.iter().map(|a| Band {
                    top: y + a.y,
                    bottom: y + a.y + a.h,
                    across: across(a, aside),
                });
                here.extend(these);
                bands.insert(page, here.clone());
                fill = self.fill(fonts, i, 0, &here, y, room);
            }
            laid.firsts.push(laid.placed.len());
            let mut done: Vec<Row> = Vec::with_capacity(rows.len());
            loop {
                let mut fit = fill.keep(done.is_empty());
                if fit == 0 && y == 0.0 && here.is_empty() {
                    // A page to itself holds at least a row, however tall.
                    fit = 1;
                    if let Some(row) = fill.next.filter(|_| fill.rows.is_empty()) {
                        fill.rows.push((row, y));
                        (fill.next, fill.left) = (None, fill.left - 1);
                    }
                }
                let top = laid.sheets.text_top(page);
                for (row, to) in fill.rows.iter().take(fit) {
                    laid.placed.push(Placed { para: i, row: done.len(), y: top + to });
                    done.push(*row);
                    y = to + row.h;
                }
                let next = match fill.rows.get(fit).map(|r| r.0).or(fill.next) {
                    Some(row) => Some(row.from),
                    None if fill.left > 0 => done.last().map(|r| r.to),
                    None => None,
                };
                let Some(from) = next else { break };
                (page, y) = (page + 1, 0.0);
                laid.sheets.have(page, paper);
                here = on(&bands, &laid.sheets, page);
                fill = self.fill(fonts, i, from, &here, y, room);
            }
            if done.iter().any(|r| r.piece != rows[0].piece) {
                laid.beside.insert(i, done.into());
            }
            gap = s.after;
        }
        laid.sheets.have(page, self.paper_of(all.len().saturating_sub(1)));
        laid.height = y + gap;
        laid
    }

    /// Where each paragraph would start were there no thing named `without` on the pages.
    fn tops_without(&mut self, fonts: &mut FontSystem, without: &str) -> Arc<[Top]> {
        if !self.avoid.iter().any(|a| a.name.as_deref() == Some(without)) {
            return self.tops.clone();
        }
        if let Some((_, tops)) = self.without.as_ref().filter(|k| k.0 == without) {
            return tops.clone();
        }
        let all: Vec<_> = (0..self.rich.paras.len()).map(|i| self.rows_of(fonts, i)).collect();
        let tops: Arc<[Top]> = self.settle(fonts, &all, Some(without)).tops.into();
        self.without = Some((without.to_owned(), tops.clone()));
        tops
    }

    /// The top of page `page`'s text.
    fn page_top(&self, page: usize) -> f32 {
        self.sheets.text_top(page)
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
        self.row_holding(at).map_or(0, |i| self.page_at(self.placed[i].y))
    }

    /// What to have in view when the caret, `y` down and `h` tall as shown, is, in a view
    /// `room` tall: a little over and under it, and from the paper's top on a page's
    /// first row.
    pub fn round_caret(&self, y: f32, h: f32, room: f32) -> (f32, f32, f32) {
        let spare = ((room - h) / 3.0).max(0.0);
        let page = self.page_at(y / self.zoom);
        let page_top = self.page_top(page) * self.zoom;
        let margin = self.sheets.get(page).map_or(0.0, |(p, _)| p.margins[0] + GAP) * self.zoom;
        let over = if y - page_top < h { margin } else { h };
        let (over, under) = (over.min(spare), h.min(spare));
        ((y - over).max(0.0), h + over + under, room)
    }

    pub fn height(&self) -> f32 {
        self.height * self.zoom
    }

    fn row(&self, i: usize) -> Row {
        let p = self.placed[i];
        self.rows_at(p.para)[p.row]
    }

    /// Paragraph `para`'s rows, as they're placed.
    fn rows_at(&self, para: usize) -> &[Row] {
        self.beside.get(&para).unwrap_or_else(|| &self.rows[&self.rich.paras[para].id].1)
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
            let byte = byte - r.piece.from;
            let (_, mut rows) = self.shape(fonts, p.para, r.piece).rows(fonts, 0, 0);
            let Some(run) = rows.nth(r.nth) else { return r.piece.left + r.x };
            let at = run.glyphs.iter().find(|g| byte < g.end).map(|g| {
                // Inside a cluster: as far across as it is through its bytes.
                let k = byte.saturating_sub(g.start) as f32 / (g.end - g.start).max(1) as f32;
                g.x + g.w * k
            });
            at.unwrap_or(r.x + r.w)
        };
        r.piece.left + within
    }

    /// The caret at character `at`: x, y and height, as shown.
    pub fn caret(&mut self, fonts: &mut FontSystem, at: usize) -> (f32, f32, f32) {
        let Some(i) = self.row_holding(at) else { return (0.0, 0.0, 16.0) };
        let (_, byte) = self.byte(at);
        let x = self.left(self.placed[i].y) + self.x_of(fonts, i, byte);
        let z = self.zoom;
        (x * z, self.placed[i].y * z, self.row(i).h * z)
    }

    /// The last place in a row: its paragraph's end, or where it wraps, before the last
    /// space, as after that is the next row's start.
    fn last_place(&self, p: Placed) -> usize {
        let text = &self.rich.paras[p.para].text;
        match self.rows_at(p.para).get(p.row + 1) {
            Some(next) => text[..next.from].char_indices().next_back().map_or(0, |(b, _)| b),
            None => text.len(),
        }
    }

    /// The character of placed row `i` nearest `x`, from the text's left as shown.
    fn nearest(&mut self, fonts: &mut FontSystem, i: usize, x: f32) -> usize {
        let p = self.placed[i];
        let r = self.row(i);
        let para = self.rich.paras[p.para].clone();
        let x = x / self.zoom - self.left(p.y) - r.piece.left;
        let byte = if para.shape.picture.is_some() {
            if x < r.x + r.w / 2.0 { 0 } else { para.text.len() }
        } else if para.text.is_empty() {
            0
        } else {
            let hit = self.shape(fonts, p.para, r.piece).hit(fonts, x.max(0.0), r.above + r.h / 2.0);
            let byte = hit.map_or(r.to, |c| r.piece.from + c.index);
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
        let z = self.zoom;
        let mut out = Vec::new();
        for i in among {
            let (p, r) = (self.placed[i], self.row(i));
            if p.para < pa || p.para > pb {
                continue;
            }
            let from = if p.para == pa { ba.max(r.from) } else { r.from };
            let to = if p.para == pb { bb.min(r.to) } else { r.to };
            let last = p.row + 1 == self.rows_at(p.para).len();
            // A line break selected shows as a sliver.
            let sliver = if last && p.para < pb && from <= r.to { 5.0 } else { 0.0 };
            if from > to || (from == to && sliver == 0.0) {
                continue;
            }
            let (left, indent) = (self.left(p.y), r.piece.left);
            let x0 = if from == r.from { indent + r.x } else { self.x_of(fonts, i, from) };
            let x1 = if to == r.to { indent + r.x + r.w } else { self.x_of(fonts, i, to) };
            out.push(Rect { x: (left + x0) * z, y: p.y * z, w: (x1 - x0 + sliver) * z, h: r.h * z });
        }
        out
    }

    /// Whether placed row `i` goes on right below the one before, of its paragraph too.
    fn goes_on(&self, i: usize) -> bool {
        let (a, b) = (self.row(i - 1), self.row(i));
        a.piece == b.piece
            && a.nth + 1 == b.nth
            && (self.placed[i].y - self.placed[i - 1].y - a.h).abs() < 0.5
    }

    /// How many parts placed row `i`'s paragraph is in above it: across pages, or over,
    /// beside and under a thing, it's drawn once for each.
    fn pieces_above(&self, i: usize) -> u64 {
        let first = self.firsts[self.placed[i].para];
        (first + 1..i + 1).filter(|&k| !self.goes_on(k)).count() as u64
    }

    /// The rectangles over characters `a..b`, as shown.
    pub fn selection(&mut self, fonts: &mut FontSystem, a: usize, b: usize) -> Vec<Rect> {
        let row = |para: usize| self.firsts.get(para).copied().unwrap_or(self.placed.len());
        let rows = row(self.byte(a).0)..row(self.byte(b).0 + 1);
        self.rects(fonts, a, b, rows)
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
        if !self.sheets.all.is_empty() {
            for page in self.page_at(from)..=self.page_at(to) {
                let (p, y) = self.sheets.all[page];
                let x = self.sheets.left(page, self.width);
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
        let mut links = Vec::new();
        let mut chars: Option<(usize, usize)> = None;
        let mut i = start;
        while i < end {
            // The rows of one paragraph that are together: on one page, and as wide.
            let (p, row) = (self.placed[i], self.row(i));
            let mut bottom = p.y + row.h;
            let mut n = 1;
            while i + n < end && self.placed[i + n].para == p.para && self.goes_on(i + n) {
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
            let x = self.left(p.y) + row.piece.left;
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
                let part =
                    if row.piece.from > 0 { Arc::new(para.rest(row.piece.from)) } else { para.clone() };
                texts.push(json!({
                    "slot": para.id as u64 * SLOTS + self.pieces_above(i) % (SLOTS - 2),
                    "x": x * z, "y": (p.y - row.above) * z, "w": row.piece.wrap * z,
                    "top": p.y * z, "bottom": bottom * z, "size": self.font.size * z,
                    "text": part.text, "align": align_name(para.shape.align),
                    "runs": run_values(&part, z, self.font.size),
                }));
                let mut at = before;
                for (len, look) in &para.runs {
                    let (a, b) = (at, at + len);
                    at = b;
                    if !(look.underline || look.strike || look.highlight.is_some() || look.link.is_some()) {
                        continue;
                    }
                    let size = look.size.unwrap_or(self.font.size) * z;
                    let ink = look.color.map(hex);
                    for r in self.rects(fonts, a, b, i..i + n) {
                        if let Some(c) = look.highlight {
                            under.push(json!([r.x, r.y, r.w, r.h, hex(c)]));
                        }
                        if let Some(address) = &look.link {
                            links.push(json!([r.x, r.y, r.w, r.h, &**address]));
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
            "papers": papers, "under": under, "sel": sel, "texts": texts, "over": over, "pictures": pictures, "links": links,
        }))
    }

    /// Where things placed on its pages are measured from across: the first page's left
    /// edge, in px at the document's size from the text area's own left. Down, it's as
    /// rows are.
    pub fn paper_left(&self) -> f32 {
        self.sheets.left(0, self.width)
    }

    /// The left of page `page`, from [`Flow::paper_left`].
    fn page_left(&self, page: usize) -> f32 {
        self.sheets.left(page, self.width) - self.paper_left()
    }

    /// The paper of page `page`, and its margins' box, from [`Flow::paper_left`].
    pub fn sheet(&self, page: usize) -> Option<(Rect, Rect)> {
        let (p, y) = self.sheets.get(page)?;
        let paper = Rect { x: self.page_left(page), y, w: p.w, h: p.h };
        let [t, _, _, l] = p.margins;
        let (w, h) = p.room();
        Some((paper, Rect { x: paper.x + l, y: paper.y + t, w, h }))
    }

    /// The left of the paper, and the top, of page `page` or of the paragraph named, as `v`
    /// says: `{page}` (from 0) or `{para}`. A paragraph that's gone is the first page.
    pub fn anchor(&self, v: &Value) -> (f32, f32) {
        if let Some(name) = v.get("para").and_then(Value::as_str)
            && let Some(i) = self.rich.paras.iter().position(|p| p.shape.name.as_deref() == Some(name))
        {
            return self.para_top(i);
        }
        let page = v.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
        self.sheet(page.min(self.pages.saturating_sub(1))).map_or((0.0, 0.0), |s| (s.0.x, s.0.y))
    }

    /// The left of the paper paragraph `i` starts on, and where that is, or would be if
    /// what goes with it took no room.
    fn para_top(&self, i: usize) -> (f32, f32) {
        self.tops.get(i).map_or((0.0, 0.0), |&t| self.top_of(t))
    }

    fn top_of(&self, (page, y): Top) -> (f32, f32) {
        // Without the thing being moved there may be fewer pages, but not more.
        let page = page.min(self.pages.saturating_sub(1));
        (self.page_left(page), self.page_top(page) + y)
    }

    /// Where the paragraph named is: its page, and how far down that it starts.
    pub fn whereabouts(&self, name: &str) -> Option<(usize, f32)> {
        let i = self.rich.paras.iter().position(|p| p.shape.name.as_deref() == Some(name))?;
        let (page, y) = *self.tops.get(i)?;
        Some((page, y + self.sheets.get(page)?.0.margins[0]))
    }

    /// What `thing`, whose top is at `top` and middle at `middle`, would go with: the page
    /// its middle is on, and the paragraph that starts last above it there, or first on
    /// the page, with the left of its paper and where it starts. The text is as it would be without `thing`, so
    /// that put there it's where it was.
    pub fn near(
        &mut self,
        fonts: &mut FontSystem,
        thing: &str,
        top: f32,
        middle: f32,
    ) -> (usize, usize, (f32, f32)) {
        let page = self.page_at(middle).min(self.pages.saturating_sub(1));
        let tops = self.tops_without(fonts, thing);
        let on = |i: &usize| tops[*i].0 == page;
        // They're in order, so the ones that start above are the first of them.
        let above = tops.partition_point(|t| self.top_of(*t).1 <= top);
        let last = above.checked_sub(1).filter(on);
        let first = Some(above).filter(|&i| i < tops.len()).filter(on);
        // On a page no paragraph starts on, the one that's gone on onto it.
        let para = last.or(first).unwrap_or(above.saturating_sub(1));
        (page, para, tops.get(para).map_or((0.0, 0.0), |&t| self.top_of(t)))
    }

    /// Whether there are words, or a picture, at (`x`, `y`), from the paper's left.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        let end = self.placed.partition_point(|p| p.y <= y);
        let Some(i) = end.checked_sub(1) else { return false };
        let (p, row) = (self.placed[i], self.row(i));
        let left = self.left(p.y) - self.paper_left() + row.piece.left + row.x;
        y < p.y + row.h && row.w > 0.0 && (left..left + row.w).contains(&x)
    }

    fn page_at(&self, y: f32) -> usize {
        self.sheets.at(y)
    }

    /// Page `page`, at the document's own size, to export: its size, and what's on it
    /// as shown at that size, with where its top left is from [`Flow::paper_left`].
    pub fn page(
        &mut self,
        fonts: &mut FontSystem,
        page: usize,
        ready: &dyn Fn(&str) -> bool,
    ) -> Option<Page> {
        let paper = self.sheet(page)?.0;
        let zoom = std::mem::replace(&mut self.zoom, 1.0);
        // What's on this page alone: no row starts in the gap between them.
        let mut frame = self.frame(fonts, paper.y, paper.y + paper.h, None, ready);
        self.zoom = zoom;
        frame.0["papers"] = json!([]);
        Some((paper, frame))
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

    const PAPER: Paper = Paper {
        w: 400.0,
        h: 300.0,
        margins: [50.0; 4],
        numbers: false,
        least: 1,
        bare: false,
        facing: false,
    };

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
    fn a_page_can_be_as_small_as_a_label() {
        let label = Paper::of(&json!({"w": 252, "h": 96, "margins": [12, 12, 12, 12]})).unwrap();
        assert_eq!((label.w, label.h, label.margins), (252.0, 96.0, [12.0; 4]));
        assert_eq!(Paper::of(&json!({"w": 5, "h": 96})).unwrap().w, 48.0, "but not nothing");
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

    /// `text` starting pages `w` by `h`, 50 px in all round.
    fn section(text: &str, w: f32, h: f32) -> Value {
        let mut p = p(text);
        p["section"] = json!({"w": w, "h": h, "margins": [50, 50, 50, 50]});
        p
    }

    #[test]
    fn a_section_is_on_its_own_paper() {
        let long = "word ".repeat(30);
        let paras = json!([p(&long), section(&long, 600.0, 200.0), p(&long), section("back", 400.0, 300.0)]);
        let (mut f, mut fonts) = flow(paras, Some(PAPER));
        assert_eq!(f.sections.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 3]);
        // Each starts a page, and what follows it is on that paper too.
        let page_of = |f: &Flow, para: usize| f.page_at(f.placed[f.firsts[para]].y);
        assert_eq!((page_of(&f, 0), page_of(&f, 1)), (0, 1));
        assert_eq!(page_of(&f, 3), f.pages() - 1);
        assert_eq!((f.row(f.firsts[0]).piece.wrap, f.row(f.firsts[2]).piece.wrap), (300.0, 500.0));
        // Down, they're one after another; across, all in the middle of what they're in.
        let sheets: Vec<Rect> = (0..f.pages()).map(|i| f.sheet(i).unwrap().0).collect();
        assert_eq!(sheets[0], Rect { x: 0.0, y: GAP, w: 400.0, h: 300.0 });
        assert_eq!(sheets[1], Rect { x: -100.0, y: GAP * 2.0 + 300.0, w: 600.0, h: 200.0 });
        for (a, b) in sheets.iter().zip(&sheets[1..]) {
            assert_eq!(b.y, a.y + a.h + GAP);
            assert_eq!(b.x + b.w / 2.0, a.x + a.w / 2.0);
        }
        assert_eq!(f.height(), sheets.last().map(|s| s.y + s.h + GAP).unwrap());
        // No row leaves its page, and the caret is on it.
        for i in 0..f.placed.len() {
            let (at, h) = (f.placed[i].y, f.row(i).h);
            let text = f.sheet(f.page_at(at)).unwrap().1;
            assert!(at >= text.y && at + h <= text.y + text.h + 0.1, "row {i}");
        }
        let start = f.rich.paras[0].chars() + 1;
        assert_eq!(f.caret(&mut fonts, start).0, f.paper_left() - 100.0 + 50.0);
        assert_eq!(f.index_at(&mut fonts, 0.0, f.placed[f.firsts[1]].y + 2.0), start);
        // Exported, each is its own size, from its own corner.
        let (at, page) = f.page(&mut fonts, 1, &|_| true).unwrap();
        assert_eq!(at, sheets[1]);
        assert_eq!(page.0["texts"][0]["x"], json!(f.paper_left() - 50.0));
        assert_eq!(f.anchor(&json!({"page": 1})), (-100.0, sheets[1].y));
        // Back on one paper, rows are broken for it again.
        let same = json!([p(&long)]);
        assert!(f.rich.change(0, (1, 1), same.as_array().unwrap(), None));
        f.touch();
        f.lay_out(&mut fonts, &Font { size: 16.0, ..Font::default() }, 600.0);
        assert!((0..3).all(|i| f.row(f.firsts[i]).piece.wrap == 300.0));
    }

    #[test]
    fn a_heading_doesnt_follow_the_next_section() {
        let mut head = p("Heading");
        head["keep"] = json!(true);
        let (f, _) = flow(json!([p("one"), head, section("two", 600.0, 200.0)]), Some(PAPER));
        assert_eq!(starts(&f).iter().map(|s| s.1).collect::<Vec<_>>(), [0, 0, 1]);
    }

    #[test]
    fn a_section_goes_round_things_from_its_own_margins() {
        let mut wide = section("two", 600.0, 200.0);
        wide["section"]["margins"] = json!([20, 50, 20, 100]);
        let (mut f, mut fonts) = flow(json!([p("one"), wide]), Some(PAPER));
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 1}, "x": 0, "w": 200, "y": 0, "h": 60}]));
        let i = f.firsts[1];
        assert_eq!((starts(&f)[1], f.row(i).piece.left), ((1, 1, 0.0), 100.0));
    }

    #[test]
    fn facing_pages_have_the_inside_margin_in_the_middle() {
        let paper = Paper { margins: [50.0, 20.0, 50.0, 80.0], facing: true, ..PAPER };
        let mut next = p("two");
        next["break"] = json!(true);
        let (f, _) = flow(json!([p("one"), next.clone(), next]), Some(paper));
        let (lefts, wides): (Vec<f32>, Vec<f32>) =
            (0..3).map(|i| f.sheet(i).unwrap()).map(|(p, t)| (t.x - p.x, t.w)).unzip();
        assert_eq!((lefts, wides), (vec![80.0, 20.0, 80.0], vec![300.0; 3]));
        let xs: Vec<f32> = f.placed.iter().map(|p| f.left(p.y) - f.paper_left()).collect();
        assert_eq!(xs, [80.0, 20.0, 80.0]);
    }

    #[test]
    fn a_thing_that_goes_with_a_paragraph_is_where_that_would_start() {
        let (mut f, mut fonts) = flow(json!([p("one"), named("b", "two"), p("three")]), Some(PAPER));
        let h = f.row(0).h;
        let (top, pin) = (f.page_top(0), json!({"para": "b"}));
        avoiding(&mut f, &mut fonts, json!([{"object": "x", "on": pin, "y": 0, "h": 50}]));
        assert_eq!(f.anchor(&pin), (0.0, top + h), "it doesn't follow what it pushes down");
        assert_eq!(starts(&f)[1].2, h + 50.0);
        // Taken down to under "three", it goes with that, which will have moved up.
        let (page, para, starts_at) = f.near(&mut fonts, "x", top + h * 3.0 + 50.0, top + h * 3.0 + 75.0);
        assert_eq!((page, para, starts_at), (0, 2, (0.0, top + h * 2.0)));
        // With no room left for it, both go to the next page.
        let (mut f, mut fonts) = flow(json!([p("one"), p("two"), named("b", "three")]), Some(PAPER));
        avoiding(&mut f, &mut fonts, json!([{"object": "x", "on": pin, "y": 0, "h": 165}]));
        assert_eq!((f.anchor(&pin), starts(&f)[2]), ((0.0, f.page_top(1)), (2, 1, 165.0)));
        assert_eq!(f.whereabouts("b"), Some((1, 50.0)));
    }

    const LONG: &str = "The plot behind the boathouse has stood empty for three years, and it \
        drains well, and the wall keeps off the worst of the wind, so this spring we would like to \
        plant it with whatever the allotment committee can find.";

    /// Every word is in one row or another, in order.
    fn whole(f: &Flow, para: usize) {
        let rows = f.rows_at(para);
        let text = &f.rich.paras[para].text;
        let said: Vec<&str> = rows.iter().flat_map(|r| text[r.from..r.to].split_whitespace()).collect();
        assert_eq!(said, text.split_whitespace().collect::<Vec<_>>());
    }

    #[test]
    fn text_goes_down_the_wider_side_of_a_thing() {
        let (mut f, mut fonts) = flow(json!([p(LONG)]), Some(PAPER));
        let (h, plain) = (f.row(0).h, f.placed.len());
        // Over the second and third rows, 100 px into a 300 px column that starts at 50.
        let y = 50.0 + h * 1.2;
        let thing = json!([{"on": {"page": 0}, "y": y, "h": h * 1.6, "x": 50, "w": 100}]);
        avoiding(&mut f, &mut fonts, thing);
        let pieces: Vec<_> = f.rows_at(0).iter().map(|r| (r.piece.left, r.piece.wrap)).collect();
        assert_eq!(pieces[..4], [(0.0, 300.0), (100.0, 200.0), (100.0, 200.0), (0.0, 300.0)]);
        assert!(f.placed.len() > plain);
        whole(&f, 0);
        // The rows are still one under another.
        let ys: Vec<f32> = starts(&f).iter().map(|s| s.2).collect();
        assert!(ys.windows(2).all(|w| (w[1] - w[0] - h).abs() < 0.01), "{ys:?}");
        // On the right, they keep to the left; with no room on either side, they go under.
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 0}, "y": y, "h": h * 1.6, "x": 220, "w": 200}]));
        assert_eq!((f.row(1).piece.left, f.row(1).piece.wrap), (0.0, 170.0));
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 0}, "y": y, "h": h * 1.6, "x": 120, "w": 160}]));
        assert_eq!(f.row(1).piece, f.row(0).piece);
        assert!((starts(&f)[1].2 - h * 2.8).abs() < 0.01);
        // In the margin it's in nobody's way.
        avoiding(&mut f, &mut fonts, json!([{"on": {"page": 0}, "y": 0, "h": 300, "x": 0, "w": 45}]));
        assert_eq!(f.placed.len(), plain);
        assert!(f.beside.is_empty());
    }

    #[test]
    fn a_click_beside_a_thing_finds_its_character_and_each_part_is_drawn_once() {
        let (mut f, mut fonts) = flow(json!([p("one"), p(LONG)]), Some(PAPER));
        let h = f.row(0).h;
        let thing = json!([{"on": {"page": 0}, "y": 50.0 + h * 2.2, "h": h * 1.6, "x": 50, "w": 100}]);
        avoiding(&mut f, &mut fonts, thing);
        let n = 4 + LONG.chars().count();
        for at in 0..n {
            let (x, y, h) = f.caret(&mut fonts, at);
            assert_eq!(f.index_at(&mut fonts, x + 0.1, y + h / 2.0), at, "character {at}");
        }
        let shown = f.frame(&mut fonts, 0.0, 400.0, Some((0, n)), &|_| true).0;
        let texts = shown["texts"].as_array().unwrap();
        let slots: std::collections::HashSet<u64> =
            texts.iter().map(|t| t["slot"].as_u64().unwrap()).collect();
        assert_eq!((texts.len(), slots.len()), (4, 4));
        // What's selected beside it starts where the text does.
        let left = f.left(f.placed[0].y);
        let xs: Vec<f64> = shown["sel"].as_array().unwrap().iter().map(|r| r[0].as_f64().unwrap()).collect();
        assert_eq!((xs[1], xs[2]), (left as f64, left as f64 + 100.0));
    }

    #[test]
    fn text_beside_a_thing_goes_on_over_the_page() {
        let (mut f, mut fonts) = flow(json!([p(LONG), p(LONG), p(LONG)]), Some(PAPER));
        let thing = json!([{"on": {"page": 0}, "y": 50, "h": 200, "x": 50, "w": 120},
            {"on": {"page": 1}, "y": 50, "h": 60, "x": 230, "w": 120}]);
        avoiding(&mut f, &mut fonts, thing);
        for para in 0..3 {
            whole(&f, para);
        }
        for i in 0..f.placed.len() {
            let (page, y) = (f.page_at(f.placed[i].y), f.placed[i].y - f.page_top(f.page_at(f.placed[i].y)));
            let piece = f.row(i).piece;
            let expect = match page {
                0 => (120.0, 180.0),
                1 if y < 60.0 => (0.0, 180.0),
                _ => (0.0, 300.0),
            };
            assert_eq!((piece.left, piece.wrap), expect, "row {i} on page {page} at {y}");
            assert!(y + f.row(i).h <= 200.02);
        }
    }

    #[test]
    fn wherever_things_are_no_word_is_lost_or_under_one() {
        let paras: Vec<Value> = (0..6).map(|i| p(if i % 3 == 2 { "short" } else { LONG })).collect();
        let (mut f, mut fonts) = flow(json!(paras), Some(PAPER));
        let mut seed = 7_u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % n
        };
        for round in 0..200 {
            let things: Vec<[f32; 5]> = (0..=next(4))
                .map(|_| [next(4), next(260), 5 + next(120), next(380), 5 + next(250)].map(|n| n as f32))
                .collect();
            let avoid = |t: &[f32; 5]| json!({"on": {"page": t[0] as usize}, "y": t[1], "h": t[2], "x": t[3], "w": t[4]});
            avoiding(&mut f, &mut fonts, things.iter().map(avoid).collect());
            for para in 0..paras.len() {
                whole(&f, para);
            }
            for i in 0..f.placed.len() {
                let (row, y) = (f.row(i), f.placed[i].y);
                let page = f.page_at(y);
                let (top, left) = (50.0 + y - f.page_top(page), 50.0 + row.piece.left);
                for t in things.iter().filter(|t| t[0] == page as f32) {
                    let level = top + row.h > t[1] + 0.02 && top < t[1] + t[2] - 0.02;
                    let over = left + row.piece.wrap > t[3] + 0.02 && left < t[3] + t[4] - 0.02;
                    assert!(!(level && over), "round {round}: row {i} of page {page} at {top} is over {t:?}");
                }
            }
        }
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
