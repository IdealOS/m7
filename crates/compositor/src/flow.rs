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
/// Round the text of a table's cell: at its sides, and over and under it.
const CELL_PAD: (f32, f32) = (7.0, 4.0);
/// How near a line between columns takes the pointer, and how narrow dragging one makes a
/// column.
const EDGE: f32 = 4.0;
const NARROW_COLUMN: f32 = 28.0;
/// Over and under a table, at least.
const TABLE_GAP: f32 = 8.0;
/// A table's lines, and what's behind its heading row.
const TABLE_LINES: &str = "#a9b0b8ff";
const TABLE_HEAD: &str = "#eef0f3ff";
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
    /// The cell it's in, if it's in a table.
    cell: Option<Cell>,
}

/// Which cell of a table a paragraph is in, by the ids of its table, row and column. A
/// cell's paragraphs are together, as are a row's, its columns in order.
#[derive(Debug, Clone, PartialEq)]
struct Cell {
    table: Arc<str>,
    row: Arc<str>,
    col: Arc<str>,
}

impl Cell {
    fn of(v: &Value) -> Option<Cell> {
        let id = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(Arc::from);
        Some(Cell { table: id("table")?, row: id("row")?, col: id("column")? })
    }

    fn same_row(&self, other: &Cell) -> bool {
        self.table == other.table && self.row == other.row
    }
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
        let cell = m.get("cell").and_then(Cell::of);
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
            // A page starts before a table or after it, not in it.
            breaks: on("break") && cell.is_none(),
            section: m.get("section").and_then(Paper::of).filter(|_| cell.is_none()),
            picture,
            name: m.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(Arc::from),
            cell,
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

    fn cell(&self, i: usize) -> Option<&Cell> {
        self.paras.get(i)?.shape.cell.as_ref()
    }

    fn start_of(&self, i: usize) -> usize {
        self.paras[..i].iter().map(|p| p.chars() + 1).sum()
    }

    /// Whether `at` is in a table's cell.
    pub fn in_cell(&self, at: usize) -> bool {
        self.cell(self.place(at).0).is_some()
    }

    /// Whether the break before `at`, or after it, is the edge of a table's cell: it isn't
    /// one to take out.
    pub fn at_edge(&self, at: usize, after: bool) -> bool {
        let (i, off) = self.place(at);
        let other = if after { Some(i + 1) } else { i.checked_sub(1) };
        let there = if after { off == self.paras.get(i).map_or(0, |p| p.chars()) } else { off == 0 };
        there && other.is_some_and(|o| o < self.paras.len() && self.cell(o) != self.cell(i))
    }

    /// Edit `s` as edits that each leave a table's cells apart, in the order to make them,
    /// the last being the one that types. A cell it's all of is left empty, and a table goes
    /// only if it's all of that. None if it's one of those as it is.
    pub fn apart(&self, s: &Splice) -> Option<Vec<Splice>> {
        let (from, to) = (s.at, s.at + s.delete);
        let ((i, _), (j, end)) = (self.place(from), self.place(to));
        if self.paras.get(i..=j)?.iter().all(|p| p.shape.cell == self.paras[i].shape.cell) {
            return None;
        }
        // The table a cell is in, if some of it is left.
        let whole = |k: usize| {
            let table = &self.cell(k)?.table;
            let of = |k: usize| self.cell(k).is_some_and(|c| c.table == *table);
            let first = (0..k).rev().take_while(|&k| of(k)).last().unwrap_or(k);
            let last = (k..self.paras.len()).take_while(|&k| of(k)).last().unwrap_or(k);
            Some(first > i || (first == i && from == self.start_of(i))).filter(|w| *w && last < j)
        };
        let mut out: Vec<(Option<&Cell>, usize, usize)> = Vec::new();
        let (mut at, mut known) = (self.start_of(i), None::<(&str, bool)>);
        for k in i..=j {
            let cell = self.cell(k).filter(|c| match known {
                Some((table, goes)) if *table == *c.table => !goes,
                _ => {
                    let goes = whole(k).is_some();
                    known = Some((&c.table, goes));
                    !goes
                }
            });
            let n = self.paras[k].chars();
            let (a, b) = (at.max(from), if k == j { at + end } else { at + n });
            match out.last_mut() {
                Some(last) if last.0 == cell => last.2 = b,
                _ => out.push((cell, a, b)),
            }
            at += n + 1;
        }
        let mut made: Vec<Splice> = out
            .iter()
            .enumerate()
            .map(|(k, &(_, a, b))| Splice {
                at: a,
                delete: b - a,
                insert: if k == 0 { s.insert.clone() } else { String::new() },
            })
            .filter(|s| s.delete > 0 || !s.insert.is_empty())
            .collect();
        made.reverse();
        Some(made)
    }

    /// A selection from `anchor` to `caret` with all of each table row it's in, if it's in
    /// more than one cell.
    pub fn widened(&self, anchor: usize, caret: usize) -> (usize, usize) {
        let (from, to) = (anchor.min(caret), anchor.max(caret));
        let ((i, _), (j, _)) = (self.place(from), self.place(to));
        if self.cell(i) == self.cell(j) {
            return (anchor, caret);
        }
        let beside =
            |a: &usize, b: usize| self.cell(*a).zip(self.cell(b)).is_some_and(|(a, b)| a.same_row(b));
        let from = match self.cell(i) {
            Some(_) => self.start_of((0..=i).rev().take_while(|k| beside(k, i)).last().unwrap_or(i)),
            None => from,
        };
        let to = match self.cell(j) {
            Some(_) => {
                let last = (j..self.paras.len()).take_while(|k| beside(k, j)).last().unwrap_or(j);
                self.start_of(last) + self.paras[last].chars()
            }
            None => to,
        };
        if anchor <= caret { (from, to) } else { (to, from) }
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
/// A paragraph with nothing beside it, and the room it's in: what its rows go by.
type Whole = (Piece, Room);

/// Where a paragraph starts: its page, and how far down that page's text.
type Top = (usize, f32);

/// A row where it goes: paragraph, row, and its top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    para: usize,
    row: usize,
    y: f32,
    /// From where to where down nothing outside of what it's in is: a table's row, or only
    /// it. These are in order all through a document, as `y` isn't in a table's row.
    span: (f32, f32),
}

/// How a table looks, as its app says: `{columns: [{id, w}], head, lines}`.
#[derive(Debug, Clone, PartialEq)]
struct TableLook {
    /// Each column's id, and its left and width as shares of the room across.
    columns: Vec<(Arc<str>, f32, f32)>,
    /// Its first row is a heading, on each page it's on.
    head: bool,
    lines: bool,
}

impl TableLook {
    fn of(v: &Value) -> Option<TableLook> {
        let said: Vec<(Arc<str>, f32)> = v
            .get("columns")?
            .as_array()?
            .iter()
            .filter_map(|c| {
                let w = c.get("w").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                Some((c.get("id")?.as_str()?.into(), if w.is_finite() { w.clamp(0.001, 1e6) } else { 1.0 }))
            })
            .collect();
        let all: f32 = said.iter().map(|c| c.1).sum();
        let mut left = 0.0;
        let columns: Vec<_> = said
            .into_iter()
            .map(|(id, w)| {
                left += w / all;
                (id, left - w / all, w / all)
            })
            .collect();
        let on = |k: &str| v.get(k).and_then(Value::as_bool);
        (!columns.is_empty()).then(|| TableLook {
            columns,
            head: on("head") == Some(true),
            lines: on("lines") != Some(false),
        })
    }
}

/// The line between columns `left` and the next of a table, and each one's id and width.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnEdge {
    pub table: Arc<str>,
    pub left: usize,
    pub widths: Vec<(Arc<str>, f32)>,
}

impl ColumnEdge {
    /// The columns, as an app says them, with the line `by` px further right: the two
    /// beside it share the room they had.
    pub fn moved(&self, by: f32) -> Value {
        let (a, b) = (self.widths[self.left].1, self.widths[self.left + 1].1);
        // Neither gets narrower than that, unless it was.
        let least = NARROW_COLUMN.min(a).min(b);
        let to = (a + by).clamp(least, a + b - least);
        let wide = |i: usize, w: f32| match i {
            _ if i == self.left => to,
            _ if i == self.left + 1 => a + b - to,
            _ => w,
        };
        let round = |w: f32| f64::from((w * 10.0).round()) / 10.0;
        let columns = self.widths.iter().enumerate();
        columns.map(|(i, (id, w))| json!({"id": &**id, "w": round(wide(i, *w))})).collect()
    }
}

/// A table where it goes.
#[derive(Debug, Clone, Default)]
struct Grid {
    paras: std::ops::Range<usize>,
    rows: Vec<GridRow>,
    /// The lines between its columns, across the text column, its sides too.
    edges: Vec<f32>,
    head: bool,
    lines: bool,
    /// Where its heading row is again, down the pages after its first.
    again: Vec<f32>,
}

/// A row of a table: its cells' paragraphs, and where it is, a part for each page.
#[derive(Debug, Clone, Default)]
struct GridRow {
    paras: std::ops::Range<usize>,
    /// Each with its left and width, padding and all.
    cells: Vec<(std::ops::Range<usize>, f32, f32)>,
    parts: Vec<(f32, f32)>,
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
    grids: Vec<Grid>,
}

/// A page to export: where it is as things are placed, and what's on it.
pub type Page = (Rect, Frame);

/// What of a document shows: see [`Flow::frame`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame(pub Value);

/// What's drawn of a document, as [`crate::draw`] takes it.
#[derive(Default)]
struct Drawn {
    texts: Vec<Value>,
    under: Vec<Value>,
    /// A table's, which go over the rest of what's under the text.
    lines: Vec<Value>,
    over: Vec<Value>,
    pictures: Vec<Value>,
    links: Vec<Value>,
}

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
    rows: HashMap<u32, (Whole, Arc<[Row]>)>,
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
    /// How its tables look, by their ids, and where they are.
    tables: HashMap<Arc<str>, TableLook>,
    grids: Vec<Grid>,
    /// The left and width of the cell each paragraph is in, padding and all; none at all if
    /// there are no tables.
    cells: Vec<Option<(f32, f32)>>,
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
            tables: HashMap::new(),
            grids: Vec::new(),
            cells: Vec::new(),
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

    /// How the tables look, by id: `{columns: [{id, w}], head, lines}`, a column's `w` being
    /// its share of the room across. A paragraph in one that isn't here is as any other.
    pub fn set_tables(&mut self, all: Option<&Value>) {
        let all = all.and_then(Value::as_object).into_iter().flatten();
        let tables = all.filter_map(|(id, v)| Some((Arc::from(id.as_str()), TableLook::of(v)?))).collect();
        if self.tables != tables {
            self.tables = tables;
            self.stale = true;
        }
    }

    /// The line between two columns of a table at (`x`, `y`), from the text's top left as
    /// shown: the table, the column left of it, and how wide each is, in px.
    pub fn edge_at(&self, x: f32, y: f32) -> Option<ColumnEdge> {
        let (x, y) = (x / self.zoom, y / self.zoom);
        let at = self.placed.partition_point(|p| p.span.0 <= y).checked_sub(1)?;
        let (grid, row) = self.grid_of(self.placed[at].para)?;
        let is = |p: &&(f32, f32)| (p.0..p.1).contains(&y);
        let part = grid.rows[row].parts.iter().find(is)?;
        let x = x - self.left(part.0);
        let near = EDGE / self.zoom;
        let inner = 1..grid.edges.len().saturating_sub(1);
        let left = inner.min_by(|&a, &b| (grid.edges[a] - x).abs().total_cmp(&(grid.edges[b] - x).abs()))?;
        let table = self.rich.cell(grid.paras.start)?.table.clone();
        let ids = self.tables.get(&table)?.columns.iter().map(|c| c.0.clone());
        let widths = ids.zip(grid.edges.windows(2).map(|e| e[1] - e[0])).collect();
        ((grid.edges[left] - x).abs() <= near).then_some(ColumnEdge { table, left: left - 1, widths })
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

    /// How wide the column paragraph `i` is in is, and how tall: its page's, or its cell's.
    fn room(&self, i: usize) -> Room {
        let (wide, tall) = self.page_room(i);
        match self.cells.get(i).copied().flatten() {
            Some((_, w)) => ((w - 2.0 * CELL_PAD.0).max(20.0), tall - 2.0 * CELL_PAD.1),
            None => (wide, tall),
        }
    }

    fn page_room(&self, i: usize) -> Room {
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
        let indent = self.rich.paras[i].shape.indent;
        let cell = self.cells.get(i).copied().flatten().map_or(0.0, |c| c.0 + CELL_PAD.0);
        Piece { from: 0, left: cell + indent, wrap: (self.room(i).0 - indent).max(20.0) }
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
        let whole = (self.whole(i), self.room(i));
        if let Some((_, rows)) = self.rows.get(&p.id).filter(|r| r.0 == whole) {
            return rows.clone();
        }
        let rows = self.broken(fonts, i, whole.0);
        self.rows.insert(p.id, (whole, rows.clone()));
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
        let grids = self.find_tables();
        let all: Vec<Arc<[Row]>> = (0..n).map(|i| self.rows_of(fonts, i)).collect();
        self.grids = grids;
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
        self.grids = laid.grids;
    }

    /// The tables there are, but for where they are, and with that, each cell's room across.
    fn find_tables(&mut self) -> Vec<Grid> {
        self.cells.clear();
        let mut grids: Vec<Grid> = Vec::new();
        if self.tables.is_empty() {
            return grids;
        }
        let n = self.rich.paras.len();
        let mut i = 0;
        while i < n {
            let found = self.rich.cell(i).and_then(|c| Some((c.clone(), self.tables.get(&c.table)?)));
            let Some((first, look)) = found else {
                i += 1;
                continue;
            };
            let wide = self.page_room(i).0;
            let mut grid = Grid { head: look.head, lines: look.lines, ..Grid::default() };
            grid.edges = look.columns.iter().map(|c| c.1 * wide).chain([wide]).collect();
            self.cells.resize(n, None);
            let start = i;
            while let Some(cell) = self.rich.cell(i).filter(|c| c.table == first.table) {
                let new = i == start || !self.rich.cell(i - 1).is_some_and(|c| c.same_row(cell));
                if new {
                    grid.rows.push(GridRow { paras: i..i, ..GridRow::default() });
                }
                let row = grid.rows.last_mut().expect("just pushed");
                // One that isn't in the table is as its last.
                let col = look.columns.iter().find(|c| c.0 == cell.col).or(look.columns.last());
                let (left, w) = col.map_or((0.0, wide), |c| (c.1 * wide, c.2 * wide));
                self.cells[i] = Some((left, w));
                match row.cells.last_mut().filter(|c| c.1 == left) {
                    Some(c) => c.0.end = i + 1,
                    None => row.cells.push((i..i + 1, left, w)),
                }
                row.paras.end = i + 1;
                i += 1;
            }
            grid.paras = start..i;
            grids.push(grid);
        }
        grids
    }

    /// Each row of the text in cell `paras` with how far down the cell's text it is, and how
    /// tall that is.
    fn in_cell(&self, all: &[Arc<[Row]>], paras: std::ops::Range<usize>) -> (Vec<(usize, usize, f32)>, f32) {
        let (mut y, mut out) = (0.0_f32, Vec::new());
        for i in paras.clone() {
            if i > paras.start {
                y += self.rich.paras[i - 1].shape.after.max(self.rich.paras[i].shape.before);
            }
            for (k, r) in all[i].iter().enumerate() {
                out.push((i, k, y));
                y += r.h;
            }
        }
        (out, y)
    }

    /// The table paragraph `i` is in, and which of its rows.
    fn grid_of(&self, i: usize) -> Option<(&Grid, usize)> {
        let g = self.grids.partition_point(|g| g.paras.end <= i);
        let g = self.grids.get(g).filter(|g| g.paras.contains(&i))?;
        Some((g, g.rows.partition_point(|r| r.paras.end <= i)))
    }

    /// Which placed rows paragraphs `paras` have.
    fn placed_of(&self, paras: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let at = |i: usize| self.firsts.get(i).copied().unwrap_or(self.placed.len());
        at(paras.start)..at(paras.end)
    }

    /// Of the cells of a table's row, the paragraphs of the one at `x`, from the column's
    /// left.
    fn cell_at(row: &GridRow, x: f32) -> std::ops::Range<usize> {
        let k = row.cells.partition_point(|c| c.1 <= x).saturating_sub(1);
        row.cells.get(k).map_or(row.paras.clone(), |c| c.0.clone())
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
        let mut grids = std::mem::take(&mut self.grids).into_iter().peekable();
        for (i, rows) in all.iter().enumerate() {
            if laid.grids.last().is_some_and(|g| i < g.paras.end) {
                continue;
            }
            if let Some(mut grid) = grids.next_if(|g| g.paras.start == i) {
                let (paper, room) = (self.paper_of(i), self.page_room(i).1);
                if y > 0.0 {
                    y += gap.max(TABLE_GAP);
                }
                laid.sheets.have(page, paper);
                let mut here = on(&bands, &laid.sheets, page);
                let mut places: Vec<(usize, usize, f32, (f32, f32))> = Vec::new();
                grid.again.clear();
                let mut head = 0.0;
                let more = grid.rows.len() > 1;
                for (nth, row) in grid.rows.iter_mut().enumerate() {
                    row.parts.clear();
                    let cells: Vec<_> = row.cells.iter().map(|c| self.in_cell(all, c.0.clone())).collect();
                    let tall = cells.iter().map(|c| c.1).fold(0.0, f32::max) + 2.0 * CELL_PAD.1;
                    let clear = |here: &[Band], y: f32, h: f32| {
                        let whole: Vec<Band> = here.iter().map(|b| Band { across: None, ..*b }).collect();
                        room_for(&whole, y, h, 1.0, 0.0, 0.0).0
                    };
                    // A heading comes with the row under it, if it can: one line's worth.
                    let under = if nth == 0 && grid.head && more { tall.min(40.0) } else { 0.0 };
                    let mut to = clear(&here, y, tall);
                    let fresh = |y: f32, here: &[Band]| y <= head && here.is_empty();
                    // It's broken over pages only if it's too tall for one of its own.
                    while to + tall + under > room && head + tall <= room && !fresh(y, &here) {
                        page += 1;
                        laid.sheets.have(page, paper);
                        here = on(&bands, &laid.sheets, page);
                        y = clear(&here, 0.0, head + tall);
                        if head > 0.0 {
                            grid.again.push(laid.sheets.text_top(page) + y);
                            y += head;
                        }
                        to = clear(&here, y, tall);
                    }
                    y = to;
                    let start = places.len();
                    // How far each cell has got.
                    let mut done = vec![0; cells.len()];
                    loop {
                        // Down to what's to avoid there, if anything is.
                        let under = here.iter().map(|b| b.top).filter(|t| *t > y).fold(room, f32::min);
                        let most = (under - y - 2.0 * CELL_PAD.1).max(0.0);
                        let (mut used, mut left) = (0.0_f32, false);
                        let top = laid.sheets.text_top(page);
                        for ((rows, _), done) in cells.iter().zip(&mut done) {
                            let from = rows.get(*done).map_or(0.0, |r| r.2);
                            while let Some(&(p, k, at)) = rows.get(*done) {
                                let h = all[p][k].h;
                                // A page to itself holds at least a line, however tall.
                                if at - from + h > most + 0.01 && !(at == from && y <= head) {
                                    left = true;
                                    break;
                                }
                                places.push((p, k, top + y + CELL_PAD.1 + at - from, (0.0, 0.0)));
                                used = used.max(at - from + h);
                                *done += 1;
                            }
                        }
                        if used > 0.0 || !left {
                            let h = used + 2.0 * CELL_PAD.1;
                            row.parts.push((top + y, top + y + h));
                            y += h;
                        }
                        if !left {
                            break;
                        }
                        page += 1;
                        laid.sheets.have(page, paper);
                        here = on(&bands, &laid.sheets, page);
                        y = clear(&here, 0.0, head + 40.0);
                        if head > 0.0 {
                            grid.again.push(laid.sheets.text_top(page) + y);
                            y += head;
                        }
                    }
                    let span = (row.parts[0].0, row.parts[row.parts.len() - 1].1);
                    places[start..].iter_mut().for_each(|p| p.3 = span);
                    // Each cell's rows were put down a page at a time.
                    places[start..].sort_by_key(|p| (p.0, p.1));
                    if nth == 0 && grid.head && row.parts.len() == 1 && tall < room / 3.0 {
                        head = tall;
                    }
                    let on_page = laid.sheets.at(span.0);
                    let down = span.0 - laid.sheets.text_top(on_page);
                    for p in row.paras.clone() {
                        laid.tops.push((on_page, down));
                        // The rows under it make room for what goes with it.
                        let name = self.rich.paras[p].shape.name.as_deref();
                        let aside = laid.sheets.get(on_page).map_or(0.0, |s| s.0.margins[3]);
                        for a in name.and_then(|n| with.get(n)).into_iter().flatten() {
                            let band =
                                Band { top: down + a.y, bottom: down + a.y + a.h, across: across(a, aside) };
                            let mut there = on(&bands, &laid.sheets, on_page);
                            there.push(band);
                            bands.insert(on_page, there);
                        }
                    }
                    here = on(&bands, &laid.sheets, page);
                }
                let mut places = places.into_iter().peekable();
                for p in grid.paras.clone() {
                    laid.firsts.push(laid.placed.len());
                    while let Some((para, row, y, span)) = places.next_if(|x| x.0 == p) {
                        laid.placed.push(Placed { para, row, y, span });
                    }
                }
                gap = TABLE_GAP;
                laid.grids.push(grid);
                continue;
            }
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
                    // With a table's first row, all of it.
                    if let Some(g) = grids.peek().filter(|g| g.paras.start == i + 1) {
                        let cells = g.rows[0].cells.iter().map(|c| self.in_cell(all, c.0.clone()).1);
                        s.after.max(TABLE_GAP) + cells.fold(0.0, f32::max) + 2.0 * CELL_PAD.1
                    } else {
                        s.after.max(self.rich.paras[i + 1].shape.before)
                            + next[..least].iter().map(|r| r.h).sum::<f32>()
                    }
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
                    let at = top + to;
                    laid.placed.push(Placed { para: i, row: done.len(), y: at, span: (at, at + row.h) });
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
        let grids = self.grids.clone();
        let tops: Arc<[Top]> = self.settle(fonts, &all, Some(without)).tops.into();
        self.grids = grids;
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

    /// The placed row of a table's row `row` nearest `y` down, in its cell at `x`, from the
    /// paper's left as shown.
    fn in_row(&self, row: &GridRow, x: f32, y: f32) -> usize {
        let left = self.left(row.parts.first().map_or(0.0, |p| p.0));
        let placed = self.placed_of(Self::cell_at(row, x / self.zoom - left));
        let off = |i: &usize| {
            let top = self.placed[*i].y;
            (top - y).max(y - top - self.row(*i).h).max(0.0)
        };
        let first = placed.start;
        placed.min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(first)
    }

    /// The character nearest (`x`, `y`), from the text's top left as shown.
    pub fn index_at(&mut self, fonts: &mut FontSystem, x: f32, y: f32) -> usize {
        let y = y / self.zoom;
        // The row it's on, or between rows, the nearer.
        let below = self.placed.partition_point(|p| p.span.0 <= y);
        let on = below.saturating_sub(1);
        let mut i = match self.placed.get(below) {
            Some(next) if below > 0 && next.span.0 - y < y - self.placed[on].span.1 => below,
            _ => on,
        };
        if self.placed.is_empty() {
            return 0;
        }
        if let Some((grid, row)) = self.grid_of(self.placed[i].para) {
            i = self.in_row(&grid.rows[row], x, y);
        }
        self.nearest(fonts, i, x)
    }

    /// The placed row under row `i`, or over it, at `x` from the text's left as shown: in a
    /// table, in its cell, and then in the cell under or over that.
    fn row_beside(&self, i: usize, down: bool, x: f32) -> Option<usize> {
        let step = |i: usize| if down { Some(i + 1) } else { i.checked_sub(1) };
        let end = if down { f32::MIN } else { f32::MAX };
        let mut to = step(i);
        if let Some((grid, row)) = self.grid_of(self.placed[i].para) {
            let here = &grid.rows[row];
            let cell = here.cells.iter().find(|c| c.0.contains(&self.placed[i].para));
            let cell = self.placed_of(cell.map_or(here.paras.clone(), |c| c.0.clone()));
            if let Some(to) = to.filter(|to| cell.contains(to)) {
                return Some(to);
            }
            if let Some(next) = step(row).and_then(|r| grid.rows.get(r)) {
                return Some(self.in_row(next, x, end));
            }
            let table = self.placed_of(grid.paras.clone());
            to = if down { Some(table.end) } else { table.start.checked_sub(1) };
        }
        let to = to.filter(|to| *to < self.placed.len())?;
        match self.grid_of(self.placed[to].para) {
            Some((grid, row)) => Some(self.in_row(&grid.rows[row], x, end)),
            None => Some(to),
        }
    }

    /// Where the caret goes from `at` by `by` rows down (or up): the place there
    /// nearest where it is across. At the first and last, the text's ends.
    pub fn row_step(&mut self, fonts: &mut FontSystem, at: usize, by: isize) -> usize {
        let Some(mut i) = self.row_holding(at) else { return at };
        let (x, ..) = self.caret(fonts, at);
        for _ in 0..by.unsigned_abs() {
            match self.row_beside(i, by > 0, x) {
                Some(to) => i = to,
                None if by < 0 => return 0,
                None => return self.rich.paras.iter().map(|p| p.chars() + 1).sum::<usize>() - 1,
            }
        }
        self.nearest(fonts, i, x)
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
        let first = self.placed.partition_point(|p| p.span.0 < from);
        // The row before may reach into it, tall as a picture is.
        let mut start = first;
        while start > 0 && self.placed[start - 1].span.1 > from {
            start -= 1;
        }
        let end = self.placed.partition_point(|p| p.span.0 < to);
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
        let mut out = Drawn { texts, ..Drawn::default() };
        let mut again = Vec::new();
        let ink = |x: f32, y: f32, w: f32, h: f32, c: &str| json!([x * z, y * z, w * z, h * z, c]);
        let line = 1.0 / z.max(1.0);
        for g in self.grids.iter().filter(|g| {
            let of = |i: Option<usize>| i.and_then(|i| self.placed.get(i));
            let rows = self.placed_of(g.paras.clone());
            of(Some(rows.start)).is_some_and(|p| p.span.0 < to)
                && of(rows.end.checked_sub(1)).is_some_and(|p| p.span.1 > from)
        }) {
            let whole = g.rows[0].parts[0];
            let copies = g.again.iter().map(|&y| (0, (y, y + whole.1 - whole.0)));
            let parts = g.rows.iter().enumerate().flat_map(|(k, r)| r.parts.iter().map(move |p| (k, *p)));
            for (k, (top, bottom)) in parts.chain(copies).filter(|p| p.1.0 < to && p.1.1 > from) {
                let (left, wide) = (self.left(top), g.edges.last().copied().unwrap_or(0.0));
                if k == 0 && g.head {
                    out.under.push(ink(left, top, wide, bottom - top, TABLE_HEAD));
                }
                if g.lines {
                    for y in [top, bottom] {
                        out.lines.push(ink(
                            left - line / 2.0,
                            y - line / 2.0,
                            wide + line,
                            line,
                            TABLE_LINES,
                        ));
                    }
                    let sides = g.edges.iter();
                    out.lines.extend(
                        sides.map(|x| ink(left + x - line / 2.0, top, line, bottom - top, TABLE_LINES)),
                    );
                }
            }
            for (k, y) in
                g.again.iter().enumerate().filter(|(_, y)| **y < to && **y + whole.1 - whole.0 > from)
            {
                again.push((self.placed_of(g.rows[0].paras.clone()), y - whole.0, k as u64 + 1));
            }
        }
        self.draw_rows(fonts, start..end, (0.0, 0), (from, to), ready, &mut out);
        for (rows, dy, copy) in again {
            self.draw_rows(fonts, rows, (dy, copy), (f32::MIN, f32::MAX), ready, &mut out);
        }
        // Over what's behind words, so that a table's lines are whole.
        out.under.append(&mut out.lines);
        let mut sel = Vec::new();
        if let Some((a, b)) = selected {
            let ((pa, _), (pb, _)) = (self.byte(a), self.byte(b));
            let mut at = start;
            let over = self.rich.cell(pa).is_none() || self.rich.cell(pa) != self.rich.cell(pb);
            // The rows of a table it's all of are marked whole.
            for g in &self.grids {
                for r in g.rows.iter().filter(|_| over) {
                    let placed = self.placed_of(r.paras.clone());
                    if r.paras.start < pa
                        || r.paras.end > pb + 1
                        || placed.end <= start
                        || placed.start >= end
                    {
                        continue;
                    }
                    let wide = g.edges.last().copied().unwrap_or(0.0);
                    for &(top, bottom) in &r.parts {
                        sel.push(Rect {
                            x: self.left(top) * z,
                            y: top * z,
                            w: wide * z,
                            h: (bottom - top) * z,
                        });
                    }
                }
            }
            let whole = |f: &Flow, i: usize| {
                over && f.grid_of(f.placed[i].para).is_some_and(|(g, r)| {
                    let r = &g.rows[r].paras;
                    r.start >= pa && r.end <= pb + 1
                })
            };
            while at < end {
                let mut to = at + 1;
                let is = whole(self, at);
                while to < end && whole(self, to) == is {
                    to += 1;
                }
                if !is {
                    sel.extend(self.rects(fonts, a, b, at..to));
                }
                at = to;
            }
        }
        let sel: Vec<Value> = sel.into_iter().map(|r| json!([r.x, r.y, r.w, r.h])).collect();
        let Drawn { texts, under, over, pictures, links, .. } = out;
        Frame(json!({
            "papers": papers, "under": under, "sel": sel, "texts": texts, "over": over, "pictures": pictures, "links": links,
        }))
    }

    /// Draw placed rows `rows`, those that show between `from` and `to`, `dy` down from where
    /// they are: `copy` says which time that is of a heading row drawn again.
    fn draw_rows(
        &mut self,
        fonts: &mut FontSystem,
        rows: std::ops::Range<usize>,
        (dy, copy): (f32, u64),
        (from, to): (f32, f32),
        ready: &dyn Fn(&str) -> bool,
        out: &mut Drawn,
    ) {
        let (z, end) = (self.zoom, rows.end);
        // Of a table's row, some may be on another page.
        let shows = |y: f32, h: f32| y < to && y + h > from;
        let mut chars: Option<(usize, usize)> = None;
        let mut i = rows.start;
        while i < end {
            if !shows(self.placed[i].y, self.row(i).h) {
                i += 1;
                continue;
            }
            // The rows of one paragraph that are together: on one page, and as wide.
            let (p, row) = (self.placed[i], self.row(i));
            let mut bottom = p.y + row.h;
            let mut n = 1;
            while i + n < end
                && self.placed[i + n].para == p.para
                && self.goes_on(i + n)
                && shows(self.placed[i + n].y, self.row(i + n).h)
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
            let x = self.left(p.y) + row.piece.left;
            if !para.shape.marker.is_empty() && p.row == 0 {
                let look = para.look_at(0);
                let size = look.size.unwrap_or(self.font.size);
                // Level with the text of its row, whose tallest may be another.
                let y = p.y + (row.h - size * 1.3 * para.shape.line) / 2.0;
                let mut said = json!({
                    "slot": para.id as u64 * SLOTS + if copy == 0 { SLOTS - 2 } else { SLOTS / 2 + copy % (SLOTS / 4) }, "x": (x - 200.0 - MARKER_GAP) * z, "y": (y + dy) * z, "w": 200.0 * z,
                    "top": (p.y + dy) * z, "bottom": (p.y + row.h + dy) * z, "size": size * z,
                    "text": para.shape.marker, "align": "right", "line": para.shape.line,
                });
                if let Some(f) = &look.family {
                    said["font"] = json!(&**f);
                }
                if let Some(c) = look.color {
                    said["color"] = json!(hex(c));
                }
                out.texts.push(said);
            }
            if let Some((blob, ..)) = &para.shape.picture {
                out.pictures.push(json!({
                    "blob": blob, "ready": ready(blob),
                    "x": (x + row.x) * z, "y": (p.y + dy) * z, "w": row.w * z, "h": row.h * z,
                }));
            } else if !para.text.is_empty() {
                let part =
                    if row.piece.from > 0 { Arc::new(para.rest(row.piece.from)) } else { para.clone() };
                out.texts.push(json!({
                    "slot": para.id as u64 * SLOTS + (self.pieces_above(i) + copy * 3) % (SLOTS - 2),
                    "x": x * z, "y": (p.y - row.above + dy) * z, "w": row.piece.wrap * z,
                    "top": (p.y + dy) * z, "bottom": (bottom + dy) * z, "size": self.font.size * z,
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
                    for mut r in self.rects(fonts, a, b, i..i + n) {
                        r.y += dy * z;
                        if let Some(c) = look.highlight {
                            out.under.push(json!([r.x, r.y, r.w, r.h, hex(c)]));
                        }
                        if let Some(address) = &look.link {
                            out.links.push(json!([r.x, r.y, r.w, r.h, &**address]));
                        }
                        let thick = (size / 16.0).max(1.0);
                        // From the baseline, about a third of an em under the middle.
                        let base = r.y + r.h / 2.0 + size * 0.36;
                        if look.underline {
                            out.over.push(json!([r.x, base + size * 0.09, r.w, thick, ink]));
                        }
                        if look.strike {
                            out.over.push(json!([r.x, base - size * 0.3, r.w, thick, ink]));
                        }
                    }
                }
            }
            i += n;
        }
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
        let end = self.placed.partition_point(|p| p.span.0 <= y);
        let Some(mut i) = end.checked_sub(1) else { return false };
        if let Some((grid, row)) = self.grid_of(self.placed[i].para) {
            i = self.in_row(&grid.rows[row], (x + self.paper_left()) * self.zoom, y);
        }
        let (p, row) = (self.placed[i], self.row(i));
        let left = self.left(p.y) - self.paper_left() + row.piece.left + row.x;
        (p.y..p.y + row.h).contains(&y) && row.w > 0.0 && (left..left + row.w).contains(&x)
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

    /// A paragraph in table t's row `row` and column `col`.
    fn cell(row: &str, col: &str, text: &str) -> Value {
        json!({"runs": [{"text": text, "size": 16}], "cell": {"table": "t", "row": row, "column": col}})
    }

    /// `paras` on `paper`, table t's second column three times as wide as its first.
    fn tabled(paras: Value, paper: Option<Paper>, head: bool) -> (Flow, FontSystem) {
        let mut fonts = crate::fonts::ui_only();
        let mut f = Flow { rich: rich(paras), ..Flow::default() };
        f.set_paper(paper, 1.0);
        let columns = json!([{"id": "a", "w": 1}, {"id": "b", "w": 3}]);
        f.set_tables(Some(&json!({"t": {"columns": columns, "head": head}})));
        f.lay_out(&mut fonts, &Font { size: 16.0, ..Font::default() }, 600.0);
        (f, fonts)
    }

    /// Two rows of two cells, with a paragraph before and after.
    fn small() -> Value {
        json!([
            p("before"),
            cell("1", "a", "one two three four five six"),
            cell("1", "b", "right"),
            cell("2", "a", "low"),
            cell("2", "b", "first"),
            cell("2", "b", "second"),
            p("after"),
        ])
    }

    /// The first character of the paragraph `text`.
    fn at(f: &Flow, text: &str) -> usize {
        f.rich.start_of(f.rich.paras.iter().position(|p| p.text == text).unwrap())
    }

    #[test]
    fn a_tables_cells_are_side_by_side_and_its_rows_as_tall_as_the_tallest() {
        let (mut f, mut fonts) = tabled(small(), None, false);
        let mut caret = |text: &str| {
            let i = at(&f, text);
            f.caret(&mut fonts, i)
        };
        let (one, right) = (caret("one two three four five six"), caret("right"));
        assert_eq!((one.0, right.0), (CELL_PAD.0, 150.0 + CELL_PAD.0));
        assert_eq!(one.1, right.1, "level");
        let (low, first, second, after) = (caret("low"), caret("first"), caret("second"), caret("after"));
        assert_eq!(low.1, first.1);
        assert!(second.1 >= first.1 + first.2 - 0.01);
        let lines = f.placed_of(1..2).len() as f32;
        assert!(lines >= 2.0, "the narrow one wraps");
        assert!((low.1 - one.1 - lines * one.2 - 2.0 * CELL_PAD.1).abs() < 0.1);
        assert!((after.1 - second.1 - second.2 - CELL_PAD.1 - TABLE_GAP).abs() < 0.1);
        // Selected with what's round it, its rows are marked whole.
        let all = f.rich.text().chars().count();
        let shown = f.frame(&mut fonts, 0.0, 600.0, Some((0, all)), &|_| false).0;
        let wide = |r: &&Value| r[2].as_f64() == Some(600.0);
        assert_eq!(shown["sel"].as_array().unwrap().iter().filter(wide).count(), 2);
        // Its lines, and nothing behind its first row.
        let shown = f.frame(&mut fonts, 0.0, 600.0, None, &|_| false).0;
        assert_eq!(shown["under"].as_array().unwrap().len(), 2 * (2 + 3));
        assert_eq!(shown["texts"].as_array().unwrap().len(), 7);
        // Without a look, they're paragraphs like any others.
        f.set_tables(None);
        f.lay_out(&mut fonts, &Font { size: 16.0, ..Font::default() }, 600.0);
        assert!(f.placed.is_sorted_by_key(|p| p.y as i32) && f.grids.is_empty());
    }

    #[test]
    fn a_tables_rows_go_over_pages_with_their_heading() {
        let mut paras = vec![cell("0", "a", "Name"), cell("0", "b", "Job")];
        for i in 1..12 {
            paras.push(cell(&i.to_string(), "a", "x"));
            paras.push(cell(&i.to_string(), "b", "y"));
        }
        paras.push(p("after"));
        let (mut f, mut fonts) = tabled(json!(paras), Some(PAPER), true);
        assert!(f.pages() > 1);
        let g = &f.grids[0];
        assert!(g.rows.iter().all(|r| r.parts.len() == 1), "none is broken");
        assert_eq!(g.again.len(), f.sheets.at(g.rows[11].parts[0].0), "one for each page after the first");
        for r in &g.rows {
            let page = f.page_at(r.parts[0].0);
            assert!(r.parts[0].1 <= f.page_top(page) + 200.01, "in the page's text");
        }
        assert_eq!(g.again[0], f.page_top(1));
        let next = g.rows.iter().find(|r| f.page_at(r.parts[0].0) == 1).unwrap();
        let tall = g.rows[0].parts[0].1 - g.rows[0].parts[0].0;
        assert!((next.parts[0].0 - f.page_top(1) - tall).abs() < 0.01, "right under the heading");
        // Both pages have it, by names of their own.
        let mut slots = Vec::new();
        for page in 0..2 {
            let shown = f.page(&mut fonts, page, &|_| false).unwrap().1.0;
            let texts = shown["texts"].as_array().unwrap().clone();
            let names: Vec<_> = texts.into_iter().filter(|t| t["text"] == "Name").collect();
            assert_eq!(names.len(), 1, "page {page}");
            slots.push(names[0]["slot"].clone());
        }
        assert_ne!(slots[0], slots[1]);
    }

    #[test]
    fn a_row_taller_than_a_page_is_broken_between_lines() {
        let long = "word ".repeat(400);
        let (mut f, mut fonts) = tabled(
            json!([
                p("before"),
                cell("1", "a", "short"),
                cell("1", "b", &long),
                cell("2", "a", "next"),
                cell("2", "b", ""),
                p("after")
            ]),
            Some(PAPER),
            false,
        );
        let parts = f.grids[0].rows[0].parts.clone();
        assert!(parts.len() >= 3, "{parts:?}");
        for (page, part) in parts.iter().enumerate() {
            assert_eq!(f.page_at(part.0), page);
            assert!(part.1 <= f.page_top(page) + 200.01);
        }
        // Every line is on a page once, and the next row is after them all.
        assert_eq!(f.placed_of(2..3).len(), f.rows_at(2).len());
        assert!(f.grids[0].rows[1].parts[0].0 >= parts.last().unwrap().1);
        // The short cell is drawn on the first page alone.
        let on = |f: &mut Flow, fonts: &mut FontSystem, page| {
            let shown = f.page(fonts, page, &|_| false).unwrap().1.0;
            shown["texts"].as_array().unwrap().iter().filter(|t| t["text"] == "short").count()
        };
        assert_eq!((on(&mut f, &mut fonts, 0), on(&mut f, &mut fonts, 1)), (1, 0));
        // A click on the second page is in the long cell.
        let y = f.page_top(1) + 30.0;
        let hit = f.index_at(&mut fonts, 300.0, y);
        assert_eq!(f.rich.place(hit).0, 2);
        let caret = f.caret(&mut fonts, hit);
        assert!((caret.1 - y).abs() < 30.0);
    }

    #[test]
    fn a_table_goes_under_a_thing_and_a_heading_stays_with_it() {
        let (mut f, mut fonts) = tabled(small(), Some(PAPER), false);
        let was = f.grids[0].rows[1].parts[0].0;
        // Beside where its second row is, but for the table's sake it's under it.
        let thing = json!([{"on": {"page": 0}, "x": 300, "w": 50, "y": was - f.page_top(0) + 52.0, "h": 10}]);
        avoiding(&mut f, &mut fonts, thing);
        let now = f.grids[0].rows[1].parts[0].0;
        assert!((now - was - 12.0).abs() < 0.1, "{was} {now}");
        // A heading at the foot of a page goes with the table's first row.
        let mut list = vec![p("x"); 7];
        list.push(json!({"runs": [{"text": "Title", "size": 16}], "keep": true}));
        list.extend(small().as_array().unwrap()[1..].to_vec());
        let (f, _) = tabled(json!(list), Some(PAPER), false);
        assert_eq!(f.page_of(at(&f, "Title")), f.page_at(f.grids[0].rows[0].parts[0].0));
    }

    #[test]
    fn clicks_and_up_and_down_go_by_cells() {
        let (mut f, mut fonts) = tabled(small(), None, false);
        let step = |f: &mut Flow, fonts: &mut FontSystem, from: usize, by| {
            let to = f.row_step(fonts, from, by);
            f.rich.place(to).0
        };
        for (i, para) in f.rich.paras.clone().iter().enumerate() {
            let start = f.rich.start_of(i);
            let (x, y, h) = f.caret(&mut fonts, start);
            assert_eq!(f.index_at(&mut fonts, x, y + h / 2.0), start, "{}", para.text);
        }
        // Under a cell's last line is the padding, still the cell's.
        let (_, y, h) = f.caret(&mut fonts, at(&f, "right"));
        let hit = f.index_at(&mut fonts, 400.0, y + h * 1.8);
        assert_eq!(f.rich.place(hit).0, 2);
        let right = at(&f, "right");
        assert_eq!(step(&mut f, &mut fonts, right, 1), 4, "to the cell under it");
        assert_eq!(step(&mut f, &mut fonts, right, 2), 5, "and down it");
        assert_eq!(step(&mut f, &mut fonts, right, 3), 6, "and out");
        assert_eq!(step(&mut f, &mut fonts, right, -1), 0);
        let (low, second, after) = (at(&f, "low"), at(&f, "second"), at(&f, "after"));
        assert_eq!(step(&mut f, &mut fonts, low, -1), 1);
        assert_eq!(step(&mut f, &mut fonts, low, 1), 6);
        assert_eq!(step(&mut f, &mut fonts, second, -2), 2);
        assert_eq!(step(&mut f, &mut fonts, after, -1), 3, "the cell over it");
    }

    #[test]
    fn a_line_between_columns_is_found_and_moved() {
        let (f, _) = tabled(small(), None, false);
        let y = f.grids[0].rows[1].parts[0].0 + 3.0;
        assert_eq!(f.edge_at(170.0, y), None);
        assert_eq!((f.edge_at(1.0, y), f.edge_at(599.0, y)), (None, None), "not its sides");
        assert_eq!(f.edge_at(150.0, 2.0), None, "not over the table");
        let edge = f.edge_at(152.0, y).unwrap();
        assert_eq!((edge.left, edge.widths.len()), (0, 2));
        assert_eq!(edge.moved(50.0), json!([{"id": "a", "w": 200.0}, {"id": "b", "w": 400.0}]));
        assert_eq!(edge.moved(-500.0)[0]["w"], json!(28.0));
        assert_eq!(edge.moved(5000.0)[1]["w"], json!(28.0));
    }

    #[test]
    fn edits_leave_cells_apart() {
        let texts = |r: &Rich| r.paras.iter().map(|p| p.text.clone()).collect::<Vec<_>>();
        let make = |s: Splice| {
            let mut r = rich(small());
            for s in r.apart(&s).unwrap_or(vec![s]) {
                r.splice(&s, None);
            }
            r
        };
        let r = rich(small());
        let start = |text: &str| r.start_of(r.paras.iter().position(|p| p.text == text).unwrap());
        // Within a cell, or in none, an edit is as it was.
        assert_eq!(r.apart(&typed(start("first"), 8, "")), None);
        assert_eq!(r.apart(&typed(0, 3, "x")), None);
        // From one cell to another, each loses its own.
        let got = make(typed(start("right") + 2, start("first") + 3 - start("right") - 2, "X"));
        assert_eq!(texts(&got)[1..], ["one two three four five six", "riX", "", "st", "second", "after"]);
        assert_eq!(got.paras[2].shape.cell, r.paras[2].shape.cell);
        // From before the table into it, and out of it.
        let got = make(typed(3, start("right") - 3, ""));
        assert_eq!(texts(&got)[..3], ["bef", "", "right"]);
        let got = make(typed(start("second"), start("after") + 2 - start("second"), ""));
        assert_eq!(texts(&got)[4..], ["first", "", "ter"]);
        // All of it and more either side: it goes.
        let got = make(typed(3, start("after") + 2 - 3, "-"));
        assert_eq!(texts(&got), ["bef-ter"]);
        assert_eq!(got.paras[0].shape.cell, None);
        let all = r.text().chars().count();
        assert_eq!(texts(&make(typed(0, all, ""))), [""]);
        // Only the break between two cells: nothing.
        assert_eq!(r.apart(&typed(start("right") - 1, 1, "")), Some(vec![]));
        assert!(r.at_edge(start("right"), false) && r.at_edge(start("right") - 1, true));
        assert!(!r.at_edge(start("second"), false), "a break in a cell goes");
        // Return in a cell stays in it.
        let got = make(typed(start("right") + 2, 0, "\n"));
        assert_eq!(got.paras[3].shape.cell, r.paras[2].shape.cell);
        // Selected over two cells, it's whole rows.
        let (a, b) = (start("right") + 1, start("low") + 1);
        let whole = (start("one two three four five six"), start("second") + 6);
        assert_eq!(r.widened(a, b), whole);
        assert_eq!(r.widened(b, a), (whole.1, whole.0));
        assert_eq!(r.widened(2, a), (2, start("right") + 5));
        assert_eq!(r.widened(start("first"), start("second") + 1), (start("first"), start("second") + 1));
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
