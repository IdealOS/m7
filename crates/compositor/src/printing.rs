//! The print dialog: which printer, how many copies, which pages, and whatever else
//! the printer lets one choose, then Print or Cancel.
//!
//! It's drawn in the prompt layer (see [`crate::prompt`]), where no app can draw or
//! press anything, since an app may only ask to print: what's chosen here is what is
//! printed. The document's title and the app's name are shown in quotes, as theirs.
//!
//! The keyboard starts on the printer, where a stray Return opens the list of
//! printers, so nothing typed into a window as the dialog appears can print.
//!
//! What isn't a document yet can be saved as a PDF instead. That's the last of the
//! printers, so it's there while they're looked for, and chosen by itself when there
//! are none. The controls that are a printer's own go then, and Print says Save.
//!
//! This is the dialog alone: keys and presses go in, and scene ops and what to do come
//! out. `desktop::prompts` asks `print` about the printers and answers the request.

use protocol::SceneOp;
use protocol::keymap::Standard;
use protocol::print::{
    MAX_COPIES, Paper, PrintSides, PrinterDetails, PrinterInfo, PrintersResult, SAVED_PAPERS,
};
use protocol::scene::{AskPrintParams, PrintChoices, SaveChoices};
use protocol::{NodeId, NodeKind};
use serde_json::{Value, json};

use crate::input::Key;
use crate::prompt::{PROMPT, PROMPT_LIST, clip, create, insert};
use crate::scene::{ROOT, Rect};
use crate::theme;

const CARD_W: f32 = 480.0;
const PAD: f32 = 20.0;
const LABEL_W: f32 = 100.0;
const ROW_H: f32 = 34.0;
const ROW_GAP: f32 = 10.0;
const HEAD: f32 = 26.0 + 20.0 + 14.0;
const STATUS: f32 = 22.0;
const BUTTON_W: f32 = 120.0;
/// The most rows of controls there are, which the card's place leaves room for, so it
/// doesn't jump when the printer's answer adds some.
const MOST_ROWS: usize = 6;
/// An open list's rows.
const ITEM_H: f32 = 28.0;
const LIST_PAD: f32 = 4.0;
const MOST_ITEMS: usize = 8;
/// The longest range of pages that can be typed.
const MAX_TYPED: usize = 15;
/// What's beside the printers when it can be saved.
const SAVE: &str = "Save as PDF";

/// What can have the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Printer,
    Copies,
    Pages,
    Sides,
    Color,
    Paper,
    Cancel,
    Print,
}

impl Control {
    fn label(self) -> &'static str {
        match self {
            Control::Printer => "Printer",
            Control::Copies => "Copies",
            Control::Pages => "Pages",
            Control::Sides => "Two-sided",
            Control::Color => "Colour",
            Control::Paper => "Paper",
            Control::Cancel => "Cancel",
            Control::Print => "Print",
        }
    }

    /// Whether it opens a list.
    fn lists(self) -> bool {
        matches!(self, Control::Printer | Control::Sides | Control::Color | Control::Paper)
    }
}

/// What an input came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Nothing changed.
    Nothing,
    /// Draw it again.
    Redraw,
    /// Draw it again, and ask what the printer with this id can do.
    Ask(String),
    Cancel,
    Print(PrintChoices),
    Save(SaveChoices),
}

/// An open list of a control's choices.
#[derive(Debug, Clone, Copy, PartialEq)]
struct List {
    of: Control,
    /// The highlighted choice, and the first one shown.
    at: usize,
    top: usize,
}

/// Something asked of printd: not answered yet, or why it can't be had.
#[derive(Debug, Clone, PartialEq)]
enum Asked<T> {
    Waiting,
    Got(T),
    Failed(String),
}

/// The dialog, as far as it's filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    what: AskPrintParams,
    printers: Asked<Vec<PrinterInfo>>,
    /// The default printer, when it isn't on the network.
    missing: Option<String>,
    printer: usize,
    /// Save as PDF is chosen, not a printer.
    saving: bool,
    details: Asked<PrinterDetails>,
    copies: String,
    pages: String,
    sides: PrintSides,
    color: bool,
    /// The name of the paper chosen, once one was.
    paper: Option<String>,
    focus: Control,
    /// What's in the field with the focus was there when it got it: it's selected, and
    /// typing replaces it. Without this, typing 2 after the 1 copy there is makes 12.
    selected: bool,
    list: Option<List>,
    /// What's wrong with what was typed, said when Print was pressed.
    wrong: Option<String>,
}

/// Where the pieces are, worked out the same way to draw and to press them.
struct Places {
    card: Rect,
    /// Each control shown, in the order the Tab key takes.
    controls: Vec<(Control, Rect)>,
    status: f32,
}

impl Dialog {
    pub fn new(what: AskPrintParams) -> Dialog {
        let sides = what.sides.unwrap_or_default();
        Dialog {
            what,
            printers: Asked::Waiting,
            missing: None,
            printer: 0,
            saving: false,
            details: Asked::Waiting,
            copies: "1".into(),
            pages: String::new(),
            sides,
            color: true,
            paper: None,
            focus: Control::Printer,
            selected: false,
            list: None,
            wrong: None,
        }
    }

    /// The printers found, or why they couldn't be looked for.
    pub fn take_printers(&mut self, found: Result<PrintersResult, String>) -> Act {
        let on_save = self.list.is_some_and(|l| l.of == Control::Printer);
        self.printers = match found {
            Ok(found) => {
                self.missing = found.missing_default.map(|d| d.name);
                let usable: Vec<_> = found.printers.into_iter().filter(|p| p.usable).collect();
                self.printer = usable.iter().position(|p| p.default).unwrap_or(0);
                Asked::Got(usable)
            }
            Err(why) => Asked::Failed(why),
        };
        // An open list had only Save as PDF in it, which is after the printers now.
        if on_save {
            self.highlight(self.found().len());
        }
        if self.found().is_empty() && self.what.can_save && !self.saving {
            self.saving = true;
            self.list = None;
            // A Return meant for Print, or a field that's gone, mustn't save.
            if self.focus != Control::Cancel {
                self.focus = Control::Printer;
            }
        }
        self.ask()
    }

    /// What printer `id` can do, unless another was chosen meanwhile.
    pub fn take_details(&mut self, id: &str, details: Result<PrinterDetails, String>) -> Act {
        if self.found().get(self.printer).is_none_or(|p| p.id != id) {
            return Act::Nothing;
        }
        self.details = details.map_or_else(Asked::Failed, Asked::Got);
        // Kept for when the printer is chosen again.
        if !self.saving {
            self.fit();
        }
        Act::Redraw
    }

    /// Let go of what was chosen that the printer can't do.
    fn fit(&mut self) {
        if let Asked::Got(d) = &self.details {
            if !d.sides.contains(&self.sides) {
                self.sides = PrintSides::One;
            }
            if self.paper.as_ref().is_some_and(|name| !d.paper.iter().any(|p| p.name == *name)) {
                self.paper = None;
            }
        }
        // An open list may be about choices the printer no longer has.
        self.list = self.list.filter(|l| l.of == Control::Printer);
        if self.most_copies() == 1 {
            self.copies = "1".into();
        }
        if !self.controls().contains(&self.focus) {
            self.focus = Control::Printer;
        }
    }

    fn found(&self) -> &[PrinterInfo] {
        match &self.printers {
            Asked::Got(p) => p,
            _ => &[],
        }
    }

    fn chosen(&self) -> Option<&PrinterInfo> {
        self.found().get(self.printer).filter(|_| !self.saving)
    }

    fn details(&self) -> Option<&PrinterDetails> {
        match &self.details {
            Asked::Got(d) => Some(d),
            _ => None,
        }
    }

    /// Ask about the printer that's chosen, or was before Save as PDF, if there's one.
    fn ask(&mut self) -> Act {
        self.details = Asked::Waiting;
        self.found().get(self.printer).map_or(Act::Redraw, |p| Act::Ask(p.id.clone()))
    }

    /// The names of the paper sizes that can be chosen: a printer's loaded ones first.
    fn papers(&self) -> Vec<&str> {
        if self.saving {
            return SAVED_PAPERS.to_vec();
        }
        let Some(d) = self.details() else { return Vec::new() };
        let mut all: Vec<&Paper> = d.paper.iter().filter(|p| !p.name.starts_with("custom_")).collect();
        all.sort_by_key(|p| !d.loaded.contains(&p.name));
        all.into_iter().map(|p| p.name.as_str()).collect()
    }

    /// The printer's paper that's the size the document's pages are, one that's loaded if
    /// it can be.
    fn own_paper(&self) -> Option<&str> {
        let size = self.what.size.filter(|_| !self.saving)?;
        let d = self.details()?;
        self.papers().into_iter().find(|name| d.paper.iter().any(|p| p.name == *name && is_size(p, size)))
    }

    /// What to know about the paper that'll be used: that it isn't in the printer, or
    /// isn't the document's size.
    fn about_paper(&self) -> Option<String> {
        let d = self.details()?;
        let name = *self.papers().get(self.paper_at())?;
        if !d.loaded.is_empty() && !d.loaded.iter().any(|l| l == name) {
            return Some(format!("The printer doesn't have {} loaded.", paper_words(name)));
        }
        let paper = d.paper.iter().find(|p| p.name == name)?;
        let (w, h) = self.what.size.filter(|size| !is_size(paper, *size))?;
        // As the paper is measured: in inches, or in millimetres.
        let size = if name.ends_with("in") {
            let side = |n: u32| (f64::from(n) / 25.4).round() / 100.0;
            format!("{} × {} in", side(w), side(h))
        } else {
            let side = |n: u32| (f64::from(n) / 100.0).round();
            format!("{} × {} mm", side(w), side(h))
        };
        Some(format!("The pages are {size}, and will be resized to fit."))
    }

    /// The paper that'll be used, among [`Dialog::papers`].
    fn paper_at(&self) -> usize {
        let usual = || self.details().and_then(|d| d.usual.clone());
        let name = self.paper.clone().or_else(|| self.own_paper().map(str::to_owned)).or_else(usual);
        self.papers().iter().position(|p| Some(*p) == name.as_deref()).unwrap_or(0)
    }

    /// What a control that lists offers, and which is chosen: none of the printers, until
    /// they're found.
    fn choices(&self, of: Control) -> (Vec<String>, Option<usize>) {
        let (all, at) = match of {
            Control::Printer => {
                let save = self.what.can_save.then(|| SAVE.to_owned());
                let all = self.found().iter().map(|p| p.name.clone()).chain(save).collect();
                let at = self.chosen().map(|_| self.printer);
                return (all, if self.saving { Some(self.found().len()) } else { at });
            }
            Control::Sides => {
                let sides = self.details().map_or(&[][..], |d| &d.sides);
                let at = sides.iter().position(|s| *s == self.sides).unwrap_or(0);
                (sides.iter().map(|s| side_words(*s).to_owned()).collect(), at)
            }
            Control::Color => (vec!["Colour".into(), "Black and white".into()], usize::from(!self.color)),
            Control::Paper => (self.papers().into_iter().map(paper_words).collect(), self.paper_at()),
            _ => (Vec::new(), 0),
        };
        (all, Some(at))
    }

    /// Whether a control that lists has anything to choose but what's chosen.
    fn opens(&self, of: Control) -> bool {
        let (choices, at) = self.choices(of);
        choices.len() > usize::from(at.is_some())
    }

    fn choose(&mut self, of: Control, at: usize) -> Act {
        match of {
            Control::Printer if at < self.found().len() => {
                self.saving = false;
                if at != self.printer {
                    self.printer = at;
                    return self.ask();
                }
                self.fit();
            }
            Control::Printer if self.what.can_save => {
                self.saving = true;
                self.wrong = None;
            }
            Control::Sides => {
                self.sides = self.details().and_then(|d| d.sides.get(at).copied()).unwrap_or_default();
            }
            Control::Color => self.color = at == 0,
            Control::Paper => self.paper = self.papers().get(at).map(|p| (*p).to_owned()),
            _ => {}
        }
        Act::Redraw
    }

    /// The controls shown, in order: only those that would change something.
    fn controls(&self) -> Vec<Control> {
        if self.saving {
            return vec![Control::Printer, Control::Paper, Control::Cancel, Control::Print];
        }
        let mut all = vec![Control::Printer];
        if self.most_copies() > 1 {
            all.push(Control::Copies);
        }
        let one = self.what.pages == Some(1);
        if !one {
            all.push(Control::Pages);
        }
        if let Some(d) = self.details() {
            if d.sides.len() > 1 && !one {
                all.push(Control::Sides);
            }
            if d.color {
                all.push(Control::Color);
            }
            if self.papers().len() > 1 {
                all.push(Control::Paper);
            }
        }
        all.extend([Control::Cancel, Control::Print]);
        all
    }

    fn places(&self, w: f32, h: f32) -> Places {
        let controls = self.controls();
        let rows = controls.len() - 2;
        let tall = |rows: usize| PAD + HEAD + (ROW_H + ROW_GAP) * rows as f32 + STATUS + 12.0 + ROW_H + PAD;
        let x = ((w - CARD_W) / 2.0).max(0.0).round();
        let y = ((h - tall(MOST_ROWS)) / 2.0).max(0.0).round();
        let mut at = y + PAD + HEAD;
        let mut placed = Vec::new();
        for &c in &controls[..rows] {
            let left = x + PAD + LABEL_W;
            let wide = if c == Control::Copies { 72.0 } else { CARD_W - 2.0 * PAD - LABEL_W };
            placed.push((c, Rect { x: left, y: at, w: wide, h: ROW_H }));
            at += ROW_H + ROW_GAP;
        }
        let status = at;
        at += STATUS + 12.0;
        let print = Rect { x: x + CARD_W - PAD - BUTTON_W, y: at, w: BUTTON_W, h: ROW_H };
        placed.push((Control::Cancel, Rect { x: print.x - 12.0 - BUTTON_W, ..print }));
        placed.push((Control::Print, print));
        Places { card: Rect { x, y, w: CARD_W, h: tall(rows) }, controls: placed, status }
    }

    /// Where the open list is: under its control, or over it if there's no room.
    fn list_rect(&self, l: &List, at: Rect, h: f32) -> Rect {
        let rows = self.choices(l.of).0.len().min(MOST_ITEMS);
        let tall = rows as f32 * ITEM_H + 2.0 * LIST_PAD;
        let below = at.y + at.h + 2.0;
        let y = if below + tall <= h { below } else { (at.y - tall - 2.0).max(0.0) };
        Rect { x: at.x, y, w: at.w, h: tall }
    }

    /// The open list's choice at (`x`, `y`) on a `w` by `h` screen.
    fn item_at(&self, (w, h): (f32, f32), (x, y): (f32, f32)) -> Option<usize> {
        let l = self.list.as_ref()?;
        let at = self.places(w, h).controls.into_iter().find(|(c, _)| *c == l.of)?.1;
        let r = self.list_rect(l, at, h);
        let row = ((y - r.y - LIST_PAD) / ITEM_H).floor();
        let item = l.top + row.max(0.0) as usize;
        let shown = row >= 0.0 && (row as usize) < MOST_ITEMS && item < self.choices(l.of).0.len();
        (r.contains(x, y) && shown).then_some(item)
    }

    fn open(&mut self, of: Control) -> Act {
        if self.opens(of) {
            let at = self.choices(of).1.unwrap_or(0);
            self.list = Some(List { of, at, top: 0 });
            self.highlight(at);
        }
        Act::Redraw
    }

    /// Highlight the open list's choice `at`, scrolled to where it shows.
    fn highlight(&mut self, at: usize) {
        if let Some(l) = &mut self.list {
            l.at = at;
            l.top = l.top.clamp((at + 1).saturating_sub(MOST_ITEMS), at);
        }
    }

    fn pick(&mut self) -> Act {
        self.list.take().map_or(Act::Nothing, |l| self.choose(l.of, l.at))
    }

    /// The pointer is at `at`, on a screen of `screen`: the choice under it is highlighted.
    pub fn hover(&mut self, screen: (f32, f32), at: (f32, f32)) -> Act {
        match self.item_at(screen, at) {
            Some(i) if self.list.is_some_and(|l| l.at != i) => {
                self.highlight(i);
                Act::Redraw
            }
            _ => Act::Nothing,
        }
    }

    /// The wheel turned `dy` over an open list.
    pub fn scroll(&mut self, dy: f32) -> Act {
        let Some(l) = self.list else { return Act::Nothing };
        let count = self.choices(l.of).0.len();
        let most = count.saturating_sub(MOST_ITEMS);
        let top = if dy > 0.0 { (l.top + 1).min(most) } else { l.top.saturating_sub(1) };
        if top == l.top || dy == 0.0 {
            return Act::Nothing;
        }
        self.list = Some(List { top, at: l.at.clamp(top, (top + MOST_ITEMS - 1).min(count - 1)), ..l });
        Act::Redraw
    }

    /// A press at `at`.
    pub fn press(&mut self, screen: (f32, f32), at: (f32, f32)) -> Act {
        if self.list.is_some() {
            if let Some(i) = self.item_at(screen, at) {
                self.highlight(i);
                return self.pick();
            }
            self.list = None;
            return Act::Redraw;
        }
        let hit = self.places(screen.0, screen.1).controls.into_iter().find(|(_, r)| r.contains(at.0, at.1));
        let Some((control, _)) = hit else { return Act::Nothing };
        self.focus_on(control);
        match control {
            Control::Cancel => Act::Cancel,
            Control::Print => self.print(),
            c if c.lists() => self.open(c),
            _ => Act::Redraw,
        }
    }

    /// An action that moves through the dialog.
    pub fn act(&mut self, action: Standard) -> Act {
        match (action, self.list.is_some()) {
            (Standard::Cancel, true) => {
                self.list = None;
                Act::Redraw
            }
            (Standard::Cancel, false) => Act::Cancel,
            (Standard::NextControl | Standard::PreviousControl, true) => self.pick(),
            (Standard::NextControl | Standard::PreviousControl, false) => {
                let all = self.controls();
                let at = all.iter().position(|c| *c == self.focus).unwrap_or(0);
                let by = if action == Standard::PreviousControl { all.len() - 1 } else { 1 };
                self.focus_on(all[(at + by) % all.len()]);
                Act::Redraw
            }
            (Standard::ActivateControl, _) => self.key(Key::Enter),
            (Standard::ScrollUp, _) => self.key(Key::PageUp),
            (Standard::ScrollDown, _) => self.key(Key::PageDown),
            _ => Act::Nothing,
        }
    }

    /// A key typed.
    pub fn key(&mut self, key: Key) -> Act {
        if let Some(l) = self.list {
            let last = self.choices(l.of).0.len() - 1;
            match key {
                Key::Enter | Key::Char(' ') => return self.pick(),
                Key::Up => self.highlight(l.at.saturating_sub(1)),
                Key::Down => self.highlight((l.at + 1).min(last)),
                Key::PageUp => self.highlight(l.at.saturating_sub(MOST_ITEMS)),
                Key::PageDown => self.highlight((l.at + MOST_ITEMS).min(last)),
                Key::Home => self.highlight(0),
                Key::End => self.highlight(last),
                _ => return Act::Nothing,
            }
            return Act::Redraw;
        }
        match (self.focus, key) {
            (Control::Cancel, Key::Enter | Key::Char(' ')) => Act::Cancel,
            (Control::Print, Key::Enter | Key::Char(' ')) => self.print(),
            (Control::Cancel, Key::Right) | (Control::Print, Key::Left) => {
                self.focus = if self.focus == Control::Print { Control::Cancel } else { Control::Print };
                Act::Redraw
            }
            (c, Key::Enter | Key::Char(' ') | Key::Down | Key::Up) if c.lists() => self.open(c),
            (Control::Copies | Control::Pages, Key::Enter) => self.print(),
            (Control::Copies, Key::Up | Key::Down) => {
                let now = self.copies.parse::<u32>().unwrap_or(1);
                let next = if key == Key::Up { now + 1 } else { now.saturating_sub(1) };
                self.copies = next.clamp(1, self.most_copies()).to_string();
                self.selected = true;
                self.wrong = None;
                Act::Redraw
            }
            (Control::Copies | Control::Pages, Key::Backspace) => {
                let all = std::mem::take(&mut self.selected);
                let text = self.typed().0;
                text.truncate(if all { 0 } else { text.len().saturating_sub(1) });
                self.wrong = None;
                Act::Redraw
            }
            (Control::Copies | Control::Pages, Key::Char(c)) => {
                let dash = self.focus == Control::Pages && matches!(c, '-' | ' ');
                if !(c.is_ascii_digit() || dash) {
                    return Act::Nothing;
                }
                let all = std::mem::take(&mut self.selected);
                let (text, most) = self.typed();
                if all {
                    text.clear();
                }
                if text.len() >= most {
                    return Act::Nothing;
                }
                text.push(c);
                self.wrong = None;
                Act::Redraw
            }
            _ => Act::Nothing,
        }
    }

    /// Give `control` the focus, with what's in it selected if it's a field.
    fn focus_on(&mut self, control: Control) {
        self.focus = control;
        self.selected = matches!(control, Control::Copies | Control::Pages);
    }

    /// The field with the focus, and how much it holds.
    fn typed(&mut self) -> (&mut String, usize) {
        if self.focus == Control::Pages { (&mut self.pages, MAX_TYPED) } else { (&mut self.copies, 2) }
    }

    fn most_copies(&self) -> u32 {
        self.details().map_or(MAX_COPIES, |d| d.copies.clamp(1, MAX_COPIES))
    }

    /// Print or save, if everything makes sense; or say what doesn't.
    fn print(&mut self) -> Act {
        if self.saving {
            return Act::Save(SaveChoices { paper: self.papers()[self.paper_at()].to_owned() });
        }
        let (Some(printer), Some(details)) = (self.chosen(), self.details()) else { return Act::Redraw };
        let most = self.most_copies();
        let copies = self.copies.parse::<u32>().ok().filter(|n| (1..=most).contains(n));
        let chosen = copies.ok_or_else(|| (Control::Copies, format!("Copies can be 1 to {most}."))).and_then(
            |copies| {
                let pages = page_range(&self.pages, self.what.pages).map_err(|e| (Control::Pages, e))?;
                Ok(PrintChoices {
                    printer: printer.id.clone(),
                    pages,
                    copies,
                    sides: if self.what.pages == Some(1) { PrintSides::One } else { self.sides },
                    color: self.color && details.color,
                    paper: self.papers().get(self.paper_at()).map(|p| (*p).to_owned()),
                })
            },
        );
        match chosen {
            Ok(chosen) => Act::Print(chosen),
            Err((field, wrong)) => {
                self.focus_on(field);
                self.wrong = Some(wrong);
                Act::Redraw
            }
        }
    }

    /// The line over the buttons, and whether it's bad news.
    fn status(&self) -> Option<(String, bool)> {
        let sentence = |s: &str| {
            let mut c = s.chars();
            let s: String = c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect();
            if s.ends_with('.') { s } else { s + "." }
        };
        if let Some(wrong) = &self.wrong {
            return Some((wrong.clone(), true));
        }
        if self.saving {
            return Some(match &self.printers {
                Asked::Failed(why) => (sentence(why), false),
                Asked::Got(p) if p.is_empty() => {
                    ("No printers found, but it can be kept with your documents.".into(), false)
                }
                _ => ("It'll be with your documents, for Reader to open.".into(), false),
            });
        }
        match (&self.printers, &self.details) {
            (Asked::Waiting, _) => Some(("Looking for printers…".into(), false)),
            (Asked::Failed(why), _) => Some((sentence(why), true)),
            (Asked::Got(p), _) if p.is_empty() => {
                Some(("No printers found. Is it on, and on this network?".into(), true))
            }
            (_, Asked::Waiting) => Some(("Asking the printer what it can do…".into(), false)),
            (_, Asked::Failed(why)) => Some((sentence(why), true)),
            (_, Asked::Got(d)) if d.stopped || !d.problems.is_empty() => {
                let problems = d.problems.join(", ");
                Some((
                    sentence(if problems.is_empty() { "the printer has stopped" } else { &problems }),
                    d.stopped,
                ))
            }
            _ => (self.missing.as_ref().map(|m| format!("{} isn't on the network now.", clip(m, 40))))
                .or_else(|| self.about_paper())
                .map(|says| (says, false)),
        }
    }

    /// The ops that show the dialog on a `w` by `h` screen.
    pub fn ops(&self, w: f32, h: f32) -> Vec<SceneOp> {
        let places = self.places(w, h);
        let card = places.card;
        let mut d = Drawing { ops: Vec::new(), into: PROMPT, next: PROMPT + 1 };
        d.ops.push(create(PROMPT, NodeKind::Group, json!({"x": 0, "y": 0, "w": w, "h": h})));
        d.ops.push(insert(ROOT, PROMPT));
        d.rect(Rect { x: 0.0, y: 0.0, w, h }, json!({"color": "$scrim"}));
        let round = theme::radius::M;
        d.rect(
            card,
            json!({"color": "$surface", "radius": round, "border_color": "$accent", "border_width": 2}),
        );
        d.rect(Rect { h: 6.0, ..card }, json!({"color": "$accent", "radius": round}));

        let inside = Rect { x: card.x + PAD, y: card.y + PAD, w: card.w - 2.0 * PAD, h: 22.0 };
        d.text(
            inside,
            &format!("{} “{}”", if self.saving { "Save" } else { "Print" }, one_line(&self.what.title)),
            18,
            "$text",
            json!({"truncate": true}),
        );
        let pages = match self.what.pages {
            Some(1) | None => String::new(),
            Some(n) => format!(" · {n} pages"),
        };
        let who = format!("From “{}”{pages}", clip(&one_line(&self.what.name), 40));
        d.text(Rect { y: inside.y + 26.0, ..inside }, &who, 13, "$muted", json!({}));

        let ready = self.saving || (self.chosen().is_some() && self.details().is_some());
        for &(control, r) in &places.controls {
            let focused = control == self.focus && self.list.is_none();
            if matches!(control, Control::Cancel | Control::Print) {
                d.button(
                    if self.saving && control == Control::Print { "Save" } else { control.label() },
                    r,
                    control == Control::Print,
                    focused,
                    ready || control == Control::Cancel,
                );
                continue;
            }
            let label = Rect { x: inside.x, y: r.y + 8.0, w: LABEL_W, h: 18.0 };
            d.text(label, control.label(), 14, "$muted", json!({}));
            let border = if focused { "$focus" } else { "$control-border" };
            let width = if focused { 2 } else { 1 };
            d.rect(r, json!({"color": "$control", "radius": theme::radius::S, "border_color": border, "border_width": width}));
            let within = Rect { x: r.x + 10.0, y: r.y + 8.0, w: r.w - 20.0, h: 18.0 };
            if control.lists() {
                let (choices, at) = self.choices(control);
                let shown = at.and_then(|at| choices.get(at)).map_or("", String::as_str);
                d.text(
                    Rect { w: within.w - 20.0, ..within },
                    &one_line(shown),
                    15,
                    "$text",
                    json!({"truncate": true}),
                );
                if self.opens(control) {
                    d.icon(Rect { x: r.x + r.w - 26.0, w: 16.0, ..within });
                }
            } else {
                let typed = if control == Control::Pages { &self.pages } else { &self.copies };
                let selected = focused && self.selected && !typed.is_empty();
                let caret = if focused && !selected { "|" } else { "" };
                if selected {
                    // About as wide as the digits: there's no measuring text here.
                    let w = typed.len() as f32 * 9.5 + 2.0;
                    let back = Rect { x: within.x - 1.0, y: r.y + 7.0, w, h: r.h - 14.0 };
                    d.rect(back, json!({"color": "$selection", "radius": 2}));
                }
                let all = match self.what.pages {
                    Some(n) => format!("All {n}, or a range such as 2-5"),
                    None => "All, or a range such as 2-5".into(),
                };
                let (text, color) = if typed.is_empty() && control == Control::Pages {
                    (all, "$muted")
                } else {
                    (typed.clone(), "$text")
                };
                let text =
                    if color == "$muted" { format!("{caret}{text}") } else { format!("{text}{caret}") };
                d.text(within, &text, 15, color, json!({}));
            }
        }
        if let Some((s, bad)) = self.status() {
            let color = if bad { "$danger" } else { "$muted" };
            d.text(Rect { y: places.status, ..inside }, &one_line(&s), 13, color, json!({"truncate": true}));
        }
        if let Some(l) = &self.list
            && let Some((_, at)) = places.controls.iter().find(|(c, _)| *c == l.of)
        {
            self.list_ops(&mut d, l, self.list_rect(l, *at, h));
        }
        d.ops
    }

    fn list_ops(&self, d: &mut Drawing, l: &List, r: Rect) {
        d.ops.push(create(
            PROMPT_LIST,
            NodeKind::Group,
            json!({"x": 0, "y": 0, "w": r.x + r.w, "h": r.y + r.h}),
        ));
        d.ops.push(insert(ROOT, PROMPT_LIST));
        (d.into, d.next) = (PROMPT_LIST, PROMPT_LIST + 1);
        d.rect(r, json!({"color": "$surface", "radius": theme::radius::S, "border_color": "$control-border", "border_width": 1}));
        let choices = self.choices(l.of).0;
        for (row, (i, choice)) in choices.iter().enumerate().skip(l.top).take(MOST_ITEMS).enumerate() {
            let y = r.y + LIST_PAD + row as f32 * ITEM_H;
            let lit = i == l.at;
            if lit {
                let bar = Rect { x: r.x + LIST_PAD, y, w: r.w - 2.0 * LIST_PAD, h: ITEM_H };
                d.rect(bar, json!({"color": "$accent", "radius": theme::radius::S}));
            }
            let at = Rect { x: r.x + 12.0, y: y + 5.0, w: r.w - 24.0, h: 18.0 };
            let color = if lit { "$accent-text" } else { "$text" };
            d.text(at, &one_line(choice), 14, color, json!({"truncate": true}));
        }
    }
}

/// Scene ops being made, each node in the group `into`.
struct Drawing {
    ops: Vec<SceneOp>,
    into: NodeId,
    next: NodeId,
}

impl Drawing {
    fn add(&mut self, kind: NodeKind, r: Rect, mut props: Value) {
        for (k, v) in [("x", r.x), ("y", r.y), ("w", r.w), ("h", r.h)] {
            props[k] = json!(v);
        }
        self.ops.push(create(self.next, kind, props));
        self.ops.push(insert(self.into, self.next));
        self.next += 1;
    }

    fn rect(&mut self, r: Rect, props: Value) {
        self.add(NodeKind::Rect, r, props);
    }

    fn text(&mut self, r: Rect, text: &str, size: u32, color: &str, mut props: Value) {
        props["text"] = json!(text);
        props["size"] = json!(size);
        props["color"] = json!(color);
        self.add(NodeKind::Text, r, props);
    }

    fn icon(&mut self, r: Rect) {
        self.add(NodeKind::Icon, r, json!({"name": "chevron-down", "size": 15, "color": "$muted"}));
    }

    fn button(&mut self, label: &str, r: Rect, primary: bool, focused: bool, ready: bool) {
        let (fill, ink) = match (primary, ready) {
            (_, false) => ("$control", "$muted"),
            (true, _) => ("$accent", "$accent-text"),
            (false, _) => ("$control", "$text"),
        };
        let border = if focused { "$focus" } else { "$control-border" };
        let width = if focused { 3 } else { 1 };
        self.rect(
            r,
            json!({"color": fill, "radius": theme::radius::S, "border_color": border, "border_width": width}),
        );
        self.text(Rect { y: r.y + 8.0, h: 18.0, ..r }, label, 15, ink, json!({"align": "center"}));
    }
}

/// Someone else's words, on one line and not endless.
fn one_line(s: &str) -> String {
    clip(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), 120)
}

fn side_words(s: PrintSides) -> &'static str {
    match s {
        PrintSides::One => "Off",
        PrintSides::Long => "Turn like a book",
        PrintSides::Short => "Turn like a notepad",
    }
}

/// Whether `paper` is `size`, either way up. PDFs round their sizes, so it's near enough
/// within 2 mm.
fn is_size(paper: &Paper, size: (u32, u32)) -> bool {
    let near = |a: u32, b: u32| a.abs_diff(b) <= 200;
    let is = |w, h| near(paper.width, w) && near(paper.height, h);
    is(size.0, size.1) || is(size.1, size.0)
}

/// A paper size's PWG name in words: `na_letter_8.5x11in` is `Letter, 8.5 × 11 in`.
fn paper_words(name: &str) -> String {
    let mut parts = name.splitn(3, '_');
    let (Some(_), Some(called), Some(size)) = (parts.next(), parts.next(), parts.next()) else {
        return name.to_owned();
    };
    let words = called.split('-').map(|w| {
        let mut c = w.chars();
        c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect::<String>()
    });
    let words = words.collect::<Vec<_>>().join(" ");
    let unit = size.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | 'x'));
    let sides = size[..size.len() - unit.len()].replace('x', " × ");
    format!("{words}, {sides} {unit}")
}

/// The pages typed, of `total`: nothing is all of them, `3` is one, `2-5` some.
fn page_range(typed: &str, total: Option<u32>) -> Result<Option<(u32, u32)>, String> {
    let typed: String = typed.split_whitespace().collect();
    if typed.is_empty() {
        return Ok(None);
    }
    let (first, last) = typed.split_once('-').unwrap_or((&typed, &typed));
    let (Ok(first), Ok(last)) = (first.parse::<u32>(), last.parse::<u32>()) else {
        return Err("Type a page, or a range such as 2-5.".into());
    };
    match total {
        _ if first < 1 || first > last => Err("Type the first page, then the last, such as 2-5.".into()),
        Some(n) if last > n => Err(format!("It has {n} page{}.", if n == 1 { "" } else { "s" })),
        _ => Ok(Some((first, last))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32) = (1280.0, 800.0);

    fn info(id: &str, default: bool) -> PrinterInfo {
        PrinterInfo {
            id: id.into(),
            name: format!("Printer {id}"),
            model: None,
            place: None,
            uri: format!("ipp://{id}/ipp/print"),
            color: None,
            duplex: None,
            usable: true,
            default,
        }
    }

    fn details(id: &str) -> PrinterDetails {
        let paper = |(name, width, height): (&str, u32, u32)| Paper { name: name.into(), width, height };
        PrinterDetails {
            id: id.into(),
            name: format!("Printer {id}"),
            color: true,
            sides: vec![PrintSides::One, PrintSides::Long, PrintSides::Short],
            copies: 20,
            paper: [
                ("iso_a4_210x297mm", 21000, 29700),
                ("na_index-4x6_4x6in", 10160, 15240),
                ("na_letter_8.5x11in", 21590, 27940),
                ("custom_min_3x5in", 7620, 12700),
            ]
            .map(paper)
            .into(),
            loaded: vec!["na_letter_8.5x11in".into()],
            usual: Some("na_letter_8.5x11in".into()),
            stopped: false,
            problems: vec![],
        }
    }

    fn dialog(pages: Option<u32>) -> Dialog {
        Dialog::new(AskPrintParams {
            name: "Reader".into(),
            title: "Garden Notes".into(),
            pages,
            size: None,
            can_save: false,
            sides: None,
        })
    }

    /// For something that can be saved, which printers are being looked for.
    fn savable() -> Dialog {
        let mut d = dialog(Some(12));
        d.what.can_save = true;
        d
    }

    fn saved(paper: &str) -> Act {
        Act::Save(SaveChoices { paper: paper.into() })
    }

    const LETTER: &str = "na_letter_8.5x11in";

    /// With two printers, the second the default, and its answer.
    fn ready(pages: Option<u32>) -> Dialog {
        let mut d = dialog(pages);
        let found =
            PrintersResult { printers: vec![info("a", false), info("b", true)], missing_default: None };
        assert_eq!(d.take_printers(Ok(found)), Act::Ask("b".into()));
        assert_eq!(d.take_details("b", Ok(details("b"))), Act::Redraw);
        d
    }

    fn keys(d: &mut Dialog, keys: &[Key]) -> Act {
        keys.iter()
            .map(|k| match k {
                Key::Tab => d.act(Standard::NextControl),
                Key::Escape => d.act(Standard::Cancel),
                k => d.key(*k),
            })
            .last()
            .unwrap()
    }

    fn texts(d: &Dialog) -> Vec<String> {
        let text = |op: SceneOp| match op {
            SceneOp::Create { props, .. } => props.get("text").and_then(Value::as_str).map(str::to_owned),
            _ => None,
        };
        d.ops(SCREEN.0, SCREEN.1).into_iter().filter_map(text).collect()
    }

    fn says(d: &Dialog, what: &str) -> bool {
        texts(d).iter().any(|t| t.contains(what))
    }

    fn press(d: &mut Dialog, what: Control) -> Act {
        let r = d.places(SCREEN.0, SCREEN.1).controls.into_iter().find(|(c, _)| *c == what).unwrap().1;
        d.press(SCREEN, (r.x + 5.0, r.y + 5.0))
    }

    fn usual() -> PrintChoices {
        PrintChoices {
            printer: "b".into(),
            pages: None,
            copies: 1,
            sides: PrintSides::One,
            color: true,
            paper: Some("na_letter_8.5x11in".into()),
        }
    }

    #[test]
    fn print_prints_on_the_default_printer_unless_changed() {
        let mut d = ready(Some(12));
        for what in ["Print “Garden Notes”", "From “Reader” · 12 pages", "Printer b", "Letter, 8.5 × 11 in"]
        {
            assert!(says(&d, what), "{what}: {:?}", texts(&d));
        }
        assert_eq!(press(&mut d, Control::Print), Act::Print(usual()));
        assert_eq!(press(&mut d, Control::Cancel), Act::Cancel);
    }

    #[test]
    fn everything_can_be_chosen_by_keyboard() {
        use Key::*;
        let mut d = ready(Some(12));
        // Copies: 1, up to 3. Pages: 2-5.
        keys(&mut d, &[Tab, Up, Up, Tab, Char('2'), Char('-'), Char('6'), Backspace, Char('5')]);
        keys(&mut d, &[Tab, Enter, Down, Enter]); // two-sided
        keys(&mut d, &[Tab, Char(' '), Down, Char(' ')]); // black and white
        keys(&mut d, &[Tab, Down, End, Enter]); // the last paper
        let printed = keys(&mut d, &[Tab, Tab, Enter]);
        let chosen = PrintChoices {
            printer: "b".into(),
            pages: Some((2, 5)),
            copies: 3,
            sides: PrintSides::Long,
            color: false,
            paper: Some("na_index-4x6_4x6in".into()),
        };
        assert_eq!(printed, Act::Print(chosen));
        assert_eq!(d.act(Standard::NextControl), Act::Redraw);
        assert_eq!(d.focus, Control::Printer, "round again");
        d.act(Standard::PreviousControl);
        assert_eq!(d.focus, Control::Print, "and back");
        assert_eq!(d.act(Standard::Cancel), Act::Cancel);
    }

    #[test]
    fn typing_in_a_field_replaces_what_was_there() {
        use Key::*;
        let mut d = ready(Some(12));
        keys(&mut d, &[Tab, Char('2')]);
        assert_eq!(d.copies, "2", "not 12");
        keys(&mut d, &[Char('0')]);
        assert_eq!(d.copies, "20", "and then adds to it");
        keys(&mut d, &[Tab, Char('3'), Tab]);
        press(&mut d, Control::Pages);
        keys(&mut d, &[Char('4')]);
        assert_eq!(d.pages, "4", "a press selects it too");
        press(&mut d, Control::Copies);
        keys(&mut d, &[Backspace]);
        assert_eq!(d.copies, "");
        assert!(!matches!(keys(&mut d, &[Enter]), Act::Print(_)));
    }

    #[test]
    fn a_stray_return_or_space_prints_nothing() {
        let mut d = dialog(None);
        for key in [Key::Enter, Key::Char(' ')] {
            assert!(!matches!(d.key(key), Act::Print(_)));
        }
        let mut d = ready(None);
        for key in [Key::Enter, Key::Enter, Key::Char(' '), Key::Char(' '), Key::Enter] {
            assert!(!matches!(d.key(key), Act::Print(_)), "{key:?}");
        }
    }

    #[test]
    fn only_what_isnt_a_document_yet_can_be_saved() {
        let mut d = ready(Some(12));
        press(&mut d, Control::Printer);
        assert!(!says(&d, SAVE));
        let mut d = dialog(None);
        d.take_printers(Ok(PrintersResult::default()));
        assert!(!says(&d, SAVE) && !says(&d, "Save"));
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);
    }

    #[test]
    fn a_pdf_can_be_saved_while_printers_are_looked_for() {
        use Key::*;
        let mut d = savable();
        assert!(!says(&d, SAVE), "it isn't chosen by itself");
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);
        press(&mut d, Control::Printer);
        assert!(says(&d, SAVE));
        keys(&mut d, &[Enter]);
        assert!(d.saving && says(&d, "Save “Garden Notes”") && !says(&d, "Looking for"));
        assert_eq!(d.controls(), [Control::Printer, Control::Paper, Control::Cancel, Control::Print]);
        // It stays chosen when they're found.
        let found =
            || PrintersResult { printers: vec![info("a", false), info("b", true)], ..Default::default() };
        assert_eq!(d.take_printers(Ok(found())), Act::Ask("b".into()));
        d.take_details("b", Ok(details("b")));
        assert_eq!(press(&mut d, Control::Print), saved(LETTER));

        // With the list still open, it stays the one highlighted.
        let mut d = savable();
        press(&mut d, Control::Printer);
        d.take_printers(Ok(found()));
        d.take_details("b", Ok(details("b")));
        keys(&mut d, &[Enter]);
        assert!(d.saving);
    }

    #[test]
    fn with_no_printers_theres_only_saving() {
        for found in [Ok(PrintersResult::default()), Err("no route".to_owned())] {
            for focus in [Control::Printer, Control::Copies, Control::Pages, Control::Print] {
                let mut d = savable();
                d.focus_on(focus);
                assert_eq!(d.take_printers(found.clone()), Act::Redraw);
                assert!(says(&d, SAVE));
                // Whatever had the focus, a Return doesn't save.
                for key in [Key::Enter, Key::Char(' '), Key::Enter, Key::Enter] {
                    assert!(!matches!(d.key(key), Act::Save(_)), "{focus:?}");
                }
                assert_eq!(press(&mut d, Control::Print), saved(LETTER));
            }
        }
        let mut d = savable();
        d.take_printers(Ok(PrintersResult::default()));
        assert!(says(&d, "No printers found"));
        assert_eq!(d.act(Standard::Cancel), Act::Cancel);
    }

    #[test]
    fn a_pdf_is_saved_by_keyboard_on_the_paper_chosen() {
        use Key::*;
        let mut d = ready(Some(12));
        d.what.can_save = true;
        keys(&mut d, &[Tab, Tab, Char('2')]);
        d.focus_on(Control::Printer);
        keys(&mut d, &[Enter, End, Enter]);
        assert!(d.saving && !says(&d, "Copies") && !says(&d, "Colour") && !says(&d, "Two-sided"));
        assert!(says(&d, "Letter, 8.5 × 11 in"));
        for key in [Enter, Enter, Char(' '), Char(' ')] {
            assert!(!matches!(d.key(key), Act::Save(_)), "a stray one");
        }
        let act = keys(&mut d, &[Tab, Enter, Down, Enter, Tab, Tab, Enter]);
        assert_eq!(act, saved("iso_a4_210x297mm"));
        // Back on the printer, what it can do is as it was.
        d.focus_on(Control::Printer);
        assert_eq!(keys(&mut d, &[Enter, Up, Enter]), Act::Redraw, "no need to ask it again");
        let chosen = PrintChoices { paper: Some("iso_a4_210x297mm".into()), pages: Some((2, 2)), ..usual() };
        assert_eq!(press(&mut d, Control::Print), Act::Print(chosen));
    }

    #[test]
    fn a_pdf_can_be_saved_when_the_printer_doesnt_answer() {
        let mut d = ready(None);
        d.what.can_save = true;
        assert_eq!(keys(&mut d, &[Key::Enter, Key::Up, Key::Enter]), Act::Ask("a".into()));
        d.take_details("a", Err("Printer a isn't answering".into()));
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);
        keys(&mut d, &[Key::End]);
        d.focus_on(Control::Printer);
        keys(&mut d, &[Key::Enter, Key::End, Key::Enter]);
        assert!(!says(&d, "isn't answering"));
        assert_eq!(press(&mut d, Control::Print), saved(LETTER));
        // Its answer, come late, is kept for when it's chosen again.
        let small = Paper { name: "na_index-4x6_4x6in".into(), width: 1, height: 1 };
        d.paper = Some("na_legal_8.5x14in".into());
        assert_eq!(
            d.take_details("a", Ok(PrinterDetails { paper: vec![small], ..details("a") })),
            Act::Redraw
        );
        assert_eq!(press(&mut d, Control::Print), saved("na_legal_8.5x14in"));
        d.choose(Control::Printer, 0);
        let Act::Print(chosen) = press(&mut d, Control::Print) else { panic!("it prints") };
        assert_eq!((chosen.printer.as_str(), chosen.paper.as_deref()), ("a", Some("na_index-4x6_4x6in")));
    }

    #[test]
    fn a_document_starts_on_its_own_paper() {
        let on = |size: (u32, u32)| {
            let mut d = ready(Some(2));
            d.what.size = Some(size);
            d
        };
        let paper = |d: &mut Dialog| match press(d, Control::Print) {
            Act::Print(chosen) => chosen.paper.unwrap(),
            act => panic!("{act:?}"),
        };
        // As Writer's A4 is, which is whole pixels, and turned.
        for size in [(21008, 29713), (29713, 21008)] {
            let mut d = on(size);
            assert!(says(&d, "A4, 210 × 297 mm"));
            assert!(says(&d, "The printer doesn't have A4, 210 × 297 mm loaded."), "{:?}", texts(&d));
            assert_eq!(paper(&mut d), "iso_a4_210x297mm");
        }
        let mut letter = on((21590, 27940));
        assert!(!says(&letter, "loaded") && !says(&letter, "resized"));
        assert_eq!(paper(&mut letter), LETTER);
        // What the printer can't take goes on what it usually has.
        let mut own = on((15240, 27940));
        assert!(says(&own, "The pages are 6 × 11 in, and will be resized to fit."), "{:?}", texts(&own));
        assert_eq!(paper(&mut own), LETTER);
        // What's chosen is kept.
        let mut d = on((21000, 29700));
        d.paper = Some(LETTER.into());
        assert!(says(&d, "The pages are 8.27 × 11.69 in, and will be resized to fit."), "{:?}", texts(&d));
        assert_eq!(paper(&mut d), LETTER);
    }

    #[test]
    fn every_paper_a_pdf_is_saved_for_has_a_name() {
        for name in SAVED_PAPERS {
            assert_ne!(paper_words(name), *name);
        }
    }

    #[test]
    fn choosing_another_printer_asks_it_and_keeps_what_it_can_do() {
        let mut d = ready(Some(12));
        d.sides = PrintSides::Long;
        d.paper = Some("iso_a4_210x297mm".into());
        assert_eq!(keys(&mut d, &[Key::Enter, Key::Up, Key::Enter]), Act::Ask("a".into()));
        assert!(says(&d, "Asking the printer"));
        assert_eq!(press(&mut d, Control::Print), Act::Redraw, "not until it has answered");
        assert_eq!(d.take_details("b", Ok(details("b"))), Act::Nothing, "a late answer about the other");
        let plain = PrinterDetails { color: false, sides: vec![PrintSides::One], ..details("a") };
        d.take_details("a", Ok(plain));
        assert!(!d.controls().contains(&Control::Sides) && !d.controls().contains(&Control::Color));
        let chosen = PrintChoices {
            printer: "a".into(),
            color: false,
            paper: Some("iso_a4_210x297mm".into()),
            ..usual()
        };
        assert_eq!(press(&mut d, Control::Print), Act::Print(chosen));
    }

    #[test]
    fn it_starts_with_the_sides_asked_for_if_the_printer_can() {
        let start = |sides: Vec<PrintSides>| {
            let what = dialog(Some(2)).what;
            let mut d = Dialog::new(AskPrintParams { sides: Some(PrintSides::Short), ..what });
            d.take_printers(Ok(PrintersResult { printers: vec![info("a", true)], missing_default: None }));
            d.take_details("a", Ok(PrinterDetails { sides, ..details("a") }));
            d.sides
        };
        assert_eq!(start(vec![PrintSides::One, PrintSides::Long, PrintSides::Short]), PrintSides::Short);
        assert_eq!(start(vec![PrintSides::One]), PrintSides::One);
    }

    #[test]
    fn a_picture_or_single_page_has_no_pages_or_sides_to_choose() {
        let d = ready(Some(1));
        assert!(!d.controls().contains(&Control::Pages) && !d.controls().contains(&Control::Sides));
        assert!(d.controls().contains(&Control::Color));
        assert!(says(&d, "From “Reader”") && !says(&d, "pages"));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_not_printed() {
        let mut d = ready(Some(12));
        press(&mut d, Control::Pages);
        keys(&mut d, &[Key::Char('9'), Key::Char('-'), Key::Char('3'), Key::Char('x')]);
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);
        assert_eq!(d.focus, Control::Pages);
        assert!(says(&d, "such as 2-5."));
        keys(&mut d, &[Key::Char('9'), Key::Char('-'), Key::Char('3'), Key::Char('0')]);
        assert_eq!(d.key(Key::Enter), Act::Redraw);
        assert!(says(&d, "It has 12 pages."));
        d.pages.clear();
        press(&mut d, Control::Copies);
        keys(&mut d, &[Key::Char('1'), Key::Char('0'), Key::Char('0')]);
        assert_eq!(d.copies, "10", "two digits at most");
        keys(&mut d, &[Key::Backspace, Key::Backspace, Key::Enter]);
        assert!(says(&d, "Copies can be 1 to 20."));
        keys(&mut d, &[Key::Char('2'), Key::Char('0'), Key::Up]);
        assert_eq!(d.copies, "20", "no more than the printer makes");
    }

    #[test]
    fn it_says_whats_wrong_with_the_printer_or_that_theres_none() {
        let mut d = dialog(None);
        assert!(says(&d, "Looking for printers"));
        assert_eq!(d.take_printers(Ok(PrintersResult::default())), Act::Redraw);
        assert!(says(&d, "No printers found"));
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);
        d.take_printers(Err("looking on the network: no route".into()));
        assert!(says(&d, "Looking on the network: no route."));

        let mut d = ready(None);
        d.take_details(
            "b",
            Ok(PrinterDetails { problems: vec!["toner or ink is low".into()], ..details("b") }),
        );
        assert!(says(&d, "Toner or ink is low."));
        assert!(matches!(press(&mut d, Control::Print), Act::Print(_)), "it still prints");
        d.take_details("b", Err("Printer b isn't answering".into()));
        assert!(says(&d, "Printer b isn't answering."));
        assert_eq!(press(&mut d, Control::Print), Act::Redraw);

        let mut d = dialog(None);
        let gone = protocol::print::DefaultPrinter { id: "z".into(), name: "Office".into() };
        let mut other = info("a", false);
        other.usable = false;
        let found = PrintersResult { printers: vec![other, info("b", false)], missing_default: Some(gone) };
        assert_eq!(d.take_printers(Ok(found)), Act::Ask("b".into()), "one that can be used");
        d.take_details("b", Ok(details("b")));
        assert!(says(&d, "Office isn't on the network now."));
    }

    #[test]
    fn a_long_list_scrolls_and_takes_presses() {
        let mut d = ready(None);
        let many = (0..30).map(|i| Paper { name: format!("om_size-{i}_1x{i}mm"), width: 1, height: 1 });
        d.take_details("b", Ok(PrinterDetails { paper: many.collect(), ..details("b") }));
        press(&mut d, Control::Paper);
        assert!(says(&d, "Size 7, 1 × 7 mm") && !says(&d, "Size 8,"));
        for _ in 0..3 {
            d.scroll(1.0);
        }
        assert!(says(&d, "Size 10,") && !says(&d, "Size 2,"));
        let list = d.list.unwrap();
        let at =
            d.places(SCREEN.0, SCREEN.1).controls.into_iter().find(|(c, _)| *c == Control::Paper).unwrap().1;
        let r = d.list_rect(&list, at, SCREEN.1);
        assert!(r.y + r.h <= SCREEN.1);
        let second = (r.x + 20.0, r.y + LIST_PAD + 1.5 * ITEM_H);
        assert_eq!(d.hover(SCREEN, second), Act::Redraw);
        assert_eq!(d.hover(SCREEN, second), Act::Nothing);
        d.press(SCREEN, second);
        assert_eq!(d.paper.as_deref(), Some("om_size-4_1x4mm"));
        press(&mut d, Control::Paper);
        d.press(SCREEN, (2.0, 2.0));
        assert!(d.list.is_none(), "a press elsewhere only closes it");
        press(&mut d, Control::Paper);
        assert_eq!(d.act(Standard::Cancel), Act::Redraw, "and so does Escape");
    }

    #[test]
    fn names_are_shown_as_words() {
        assert_eq!(paper_words("iso_a4_210x297mm"), "A4, 210 × 297 mm");
        assert_eq!(paper_words("na_number-10_4.125x9.5in"), "Number 10, 4.125 × 9.5 in");
        assert_eq!(paper_words("odd"), "odd");
        assert_eq!(one_line("a\nb\u{7}c"), "a b c");
        assert!(one_line(&"x".repeat(500)).chars().count() < 130);
    }

    #[test]
    fn copies_are_only_asked_for_where_it_makes_them_and_a_list_covers_whats_under_it() {
        let mut d = ready(Some(12));
        press(&mut d, Control::Copies);
        keys(&mut d, &[Key::Up]);
        let id = d.chosen().unwrap().id.clone();
        let one = PrinterDetails { copies: 1, ..d.details().unwrap().clone() };
        d.take_details(&id, Ok(one));
        assert!(!d.controls().contains(&Control::Copies));
        assert_eq!((d.focus, d.copies.as_str()), (Control::Printer, "1"));
        d.open(Control::Printer);
        let ops = d.ops(SCREEN.0, SCREEN.1);
        assert!(ops.iter().any(|op| matches!(op, SceneOp::Create { id: PROMPT_LIST, .. })));
    }

    #[test]
    fn it_fits_a_small_screen() {
        let mut d = ready(Some(12));
        let places = d.places(800.0, 480.0);
        assert!(places.controls.iter().all(|(_, r)| r.y + r.h <= 480.0), "{:?}", places.controls);
        d.open(Control::Paper);
        let ops = d.ops(800.0, 480.0);
        assert!(matches!(&ops[0], SceneOp::Create { id: PROMPT, .. }));
    }
}
