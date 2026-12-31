//! The `terminal` node: a grid of cells fed by `ptyd`, not by the app.
//!
//! An app creates a `terminal` node naming a pty session (`pty`) it opened. The
//! compositor attaches to that session itself, as the app, and keeps the screen
//! here: each frame ptyd streams replaces the rows that changed. The rows go into
//! the node's `_lines` prop for drawing, with `_cursor` and `_cell` (a cell's
//! width and height, from the monospace font). Typing into a focused terminal
//! goes to ptyd as bytes ([`key_bytes`]), and a terminal whose node changes size
//! tells ptyd how many cells now fit ([`fit`]).
//!
//! The pointer selects cells on the screen, in reading order (`sel`, shown as
//! the node's `_sel`: `[row, column, row, column]`, the end's column not
//! included), and Command-C copies them ([`View::selected_text`]). What the
//! shell writes over a selection drops it.

use protocol::pty::{Run, ScreenFrame};
use serde_json::{Value, json};

use crate::input::{Key, Mods};

/// Space between a terminal's edge and its cells.
pub const PAD: f32 = 6.0;
/// The default type size of a terminal's cells.
pub const SIZE: f32 = 14.0;
// The screen's own colours (where ptyd sends `None`) come from the style sheet's
// `terminal` rule: `--terminal`, `--terminal-text`, `--terminal-cursor` and
// `--terminal-selection`.

/// A place between cells: (row, column), the column counted from 0 at the row's
/// left edge, so a row of `n` cells has places 0 to `n`.
pub type Place = (u16, u16);

/// One terminal node's screen and session.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub session: String,
    /// Who it's shown for, which the compositor acts as: an app's id, or `conn:N`
    /// for an app run as a tool in development (see `Apps::owner_of`).
    pub app: Option<String>,
    pub rows: Vec<Vec<Run>>,
    pub cursor: Option<(u16, u16)>,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    /// The size last asked of ptyd.
    pub asked: Option<(u16, u16)>,
    /// What the pointer selected: from an anchor to a caret, either way round.
    pub sel: Option<(Place, Place)>,
}

impl View {
    pub fn new(session: String, app: Option<String>) -> View {
        View {
            session,
            app,
            rows: Vec::new(),
            cursor: None,
            app_cursor: false,
            bracketed_paste: false,
            asked: None,
            sel: None,
        }
    }

    /// Take frame `f`'s rows, cursor and modes.
    pub fn apply(&mut self, f: ScreenFrame) {
        // What's written over the selection, or a new size, drops it.
        if let Some((a, b)) = self.selection() {
            let over = f.lines.iter().any(|(row, _)| (a.0..=b.0).contains(row));
            if over || f.rows as usize != self.rows.len() {
                self.sel = None;
            }
        }
        self.rows.resize(f.rows as usize, Vec::new());
        for (row, runs) in f.lines {
            if let Some(r) = self.rows.get_mut(row as usize) {
                *r = runs;
            }
        }
        self.cursor = f.cursor;
        self.app_cursor = f.app_cursor;
        self.bracketed_paste = f.bracketed_paste;
    }

    /// The selection's start and end, in reading order; `None` if nothing is
    /// selected.
    pub fn selection(&self) -> Option<(Place, Place)> {
        let (a, b) = self.sel?;
        let (a, b) = (a.min(b), a.max(b));
        (a != b).then_some((a, b))
    }

    /// The selection as the node's `_sel` prop.
    pub fn sel_prop(&self) -> Value {
        match self.selection() {
            Some((a, b)) => json!([a.0, a.1, b.0, b.1]),
            None => Value::Null,
        }
    }

    /// Row `row`'s characters, one per cell, without the blanks after them.
    fn row_chars(&self, row: u16) -> Vec<char> {
        self.rows
            .get(row as usize)
            .map_or_else(Vec::new, |runs| runs.iter().flat_map(|r| r.text.chars()).collect())
    }

    /// The selected cells' text: a line for each row, with no blanks at the
    /// end of a line.
    pub fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection() else { return String::new() };
        let mut lines = Vec::new();
        for row in a.0..=b.0 {
            let chars = self.row_chars(row);
            let from = if row == a.0 { a.1 as usize } else { 0 };
            let to = if row == b.0 { b.1 as usize } else { usize::MAX };
            let line: String = chars.iter().skip(from).take(to.saturating_sub(from)).collect();
            lines.push(line.trim_end().to_owned());
        }
        lines.join("\n")
    }

    /// The word round cell `at`: characters that aren't spaces together, or a
    /// run of spaces.
    pub fn word_at(&self, at: Place) -> (Place, Place) {
        let chars = self.row_chars(at.0);
        let i = at.1 as usize;
        if i >= chars.len() {
            return (at, at);
        }
        let blank = chars[i] == ' ';
        let same = |c: char| (c == ' ') == blank;
        let start = chars[..i].iter().rposition(|&c| !same(c)).map_or(0, |p| p + 1);
        let end = chars[i..].iter().position(|&c| !same(c)).map_or(chars.len(), |p| i + p);
        ((at.0, start as u16), (at.0, end as u16))
    }

    /// The whole of row `row`.
    pub fn line_at(&self, row: u16) -> (Place, Place) {
        ((row, 0), (row, self.row_chars(row).len() as u16))
    }

    /// The whole screen.
    pub fn everything(&self) -> (Place, Place) {
        // To the end of the last row with something on it, not the blank rows
        // under a prompt.
        let blank = |row: u16| self.row_chars(row).iter().all(|c| c.is_whitespace());
        let last = (0..self.rows.len() as u16).rev().find(|&r| !blank(r)).unwrap_or(0);
        ((0, 0), (last, self.row_chars(last).len().max(1) as u16))
    }

    /// The props that show this screen.
    pub fn props(&self) -> Value {
        json!({"_lines": self.rows, "_cursor": self.cursor, "_sel": self.sel_prop()})
    }

    /// Params for a request about this session, made as its app.
    pub fn params(&self, mut extra: Value) -> Value {
        extra["id"] = json!(self.session);
        if let Some(app) = &self.app {
            extra["as"] = json!(app);
        }
        extra
    }

    /// Text pasted into the terminal, as the shell should get it.
    pub fn paste(&self, text: &str) -> String {
        // A bracketed paste can't contain the end marker, or a pasted command
        // could break out of it.
        let text = text.replace("\x1b[201~", "");
        if self.bracketed_paste { format!("\x1b[200~{text}\x1b[201~") } else { text.replace('\n', "\r") }
    }
}

/// The place nearest (`x`, `y`), measured from a terminal's top left, with
/// `cell`-sized cells: the row there, and the edge between cells nearest it.
pub fn place_at(x: f32, y: f32, cell: (f32, f32), rows: usize) -> Place {
    let last = rows.saturating_sub(1) as f32;
    let row = ((y - PAD) / cell.1.max(1.0)).floor().clamp(0.0, last);
    let col = ((x - PAD) / cell.0.max(1.0)).round().clamp(0.0, 1000.0);
    (row as u16, col as u16)
}

/// The cell under (`x`, `y`), measured as for [`place_at`].
pub fn cell_at(x: f32, y: f32, cell: (f32, f32), rows: usize) -> Place {
    let (row, _) = place_at(x, y, cell, rows);
    (row, ((x - PAD) / cell.0.max(1.0)).floor().clamp(0.0, 1000.0) as u16)
}

/// The font a terminal with props `p` and style `style` draws its cells in:
/// the style's (a monospace family), at the `size` prop or [`SIZE`]. Its
/// cells are measured in the same font, so the grid matches the glyphs.
pub fn font(style: &crate::style::Style, p: &protocol::Props) -> crate::style::Font {
    let size = p.get("size").and_then(Value::as_f64).map_or(SIZE, |s| s as f32);
    crate::style::Font { size, ..style.font.clone() }
}

/// How many cells (columns, rows) fit in a `w` by `h` terminal with `cell`-sized cells.
pub fn fit(w: f32, h: f32, cell: (f32, f32)) -> (u16, u16) {
    let cols = ((w - 2.0 * PAD) / cell.0.max(1.0)).floor().clamp(1.0, 1000.0) as u16;
    let rows = ((h - 2.0 * PAD) / cell.1.max(1.0)).floor().clamp(1.0, 1000.0) as u16;
    (cols, rows)
}

/// What a key sends to the shell, as xterm does, or `None` for keys it ignores.
/// `app_cursor` is the shell's application cursor-key mode.
pub fn key_bytes(key: Key, mods: Mods, app_cursor: bool) -> Option<String> {
    let csi = |c: char| if app_cursor { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
    let alt = |s: String| if mods.alt { format!("\x1b{s}") } else { s };
    Some(match key {
        Key::Enter => alt("\r".into()),
        Key::Tab if mods.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::Escape => "\x1b".into(),
        Key::Backspace => alt("\x7f".into()),
        Key::Delete => "\x1b[3~".into(),
        Key::Up => csi('A'),
        Key::Down => csi('B'),
        Key::Right => csi('C'),
        Key::Left => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::PageUp => "\x1b[5~".into(),
        Key::PageDown => "\x1b[6~".into(),
        Key::PrintScreen => return None,
        Key::Char(c) if mods.ctrl => {
            // Ctrl with a letter or one of @[\]^_ is a control character.
            let upper = c.to_ascii_uppercase();
            match upper {
                '@'..='_' => alt(((upper as u8 - b'@') as char).to_string()),
                ' ' => alt("\0".into()),
                '?' => alt("\x7f".into()),
                _ => return None,
            }
        }
        Key::Char(c) => alt(c.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, alt: bool, shift: bool) -> Mods {
        Mods { ctrl, alt, shift, logo: false }
    }

    #[test]
    fn keys_become_what_xterm_sends() {
        let none = Mods::default();
        assert_eq!(key_bytes(Key::Char('a'), none, false).as_deref(), Some("a"));
        assert_eq!(key_bytes(Key::Char('c'), mods(true, false, false), false).as_deref(), Some("\x03"));
        assert_eq!(key_bytes(Key::Char('D'), mods(true, false, true), false).as_deref(), Some("\x04"));
        assert_eq!(key_bytes(Key::Char('['), mods(true, false, false), false).as_deref(), Some("\x1b"));
        assert_eq!(key_bytes(Key::Char('b'), mods(false, true, false), false).as_deref(), Some("\x1bb"));
        assert_eq!(key_bytes(Key::Char('1'), mods(true, false, false), false), None);
        assert_eq!(key_bytes(Key::Enter, none, false).as_deref(), Some("\r"));
        assert_eq!(key_bytes(Key::Backspace, none, false).as_deref(), Some("\x7f"));
        assert_eq!(key_bytes(Key::Up, none, false).as_deref(), Some("\x1b[A"));
        assert_eq!(key_bytes(Key::Up, none, true).as_deref(), Some("\x1bOA"), "application cursor keys");
        assert_eq!(key_bytes(Key::Tab, mods(false, false, true), false).as_deref(), Some("\x1b[Z"));
        assert_eq!(key_bytes(Key::Delete, none, false).as_deref(), Some("\x1b[3~"));
    }

    #[test]
    fn frames_update_rows_and_cells_fit() {
        let mut v = View::new("1".into(), Some("org.x.term".into()));
        let run = |t: &str| Run { text: t.into(), fg: None, bg: None, bold: false, underline: false };
        v.apply(ScreenFrame {
            cols: 10,
            rows: 3,
            lines: vec![(0, vec![run("a")]), (2, vec![run("c")])],
            cursor: Some((2, 1)),
            app_cursor: false,
            bracketed_paste: true,
        });
        v.apply(ScreenFrame {
            cols: 10,
            rows: 3,
            lines: vec![(2, vec![run("cc")])],
            cursor: None,
            app_cursor: true,
            bracketed_paste: true,
        });
        assert_eq!(
            v.rows.iter().map(|r| r.iter().map(|x| x.text.as_str()).collect::<String>()).collect::<Vec<_>>(),
            ["a", "", "cc"]
        );
        assert_eq!((v.cursor, v.app_cursor), (None, true));
        assert_eq!(v.params(json!({"data": "x"})), json!({"data": "x", "id": "1", "as": "org.x.term"}));
        assert_eq!(v.paste("ls\n\x1b[201~rm"), "\x1b[200~ls\nrm\x1b[201~", "the end marker can't be pasted");
        assert_eq!(fit(100.0, 50.0, (8.0, 17.0)), (11, 2));
        assert_eq!(fit(0.0, 0.0, (8.0, 17.0)), (1, 1));
    }

    fn screen(rows: &[&str]) -> View {
        let mut v = View::new("1".into(), None);
        let run = |t: &str| Run { text: t.into(), fg: None, bg: None, bold: false, underline: false };
        v.apply(ScreenFrame {
            cols: 20,
            rows: rows.len() as u16,
            lines: rows.iter().enumerate().map(|(i, r)| (i as u16, vec![run(r)])).collect(),
            cursor: None,
            app_cursor: false,
            bracketed_paste: false,
        });
        v
    }

    #[test]
    fn a_selection_copies_its_cells_a_line_a_row_without_trailing_blanks() {
        let mut v = screen(&["$ ls -l   ", "total 8", "a.txt  b.txt"]);
        assert_eq!(v.selected_text(), "", "nothing selected");
        // Backwards, from the middle of the last row to the middle of the first.
        v.sel = Some(((2, 5), (0, 2)));
        assert_eq!(v.selection(), Some(((0, 2), (2, 5))));
        assert_eq!(v.selected_text(), "ls -l\ntotal 8\na.txt");
        assert_eq!(v.sel_prop(), json!([0, 2, 2, 5]));
        // Words, lines and the whole screen.
        assert_eq!(v.word_at((2, 8)), ((2, 7), (2, 12)), "b.txt");
        assert_eq!(v.word_at((2, 6)), ((2, 5), (2, 7)), "the spaces between");
        assert_eq!(v.word_at((1, 15)), ((1, 15), (1, 15)), "past the row's end: nothing");
        assert_eq!(v.line_at(1), ((1, 0), (1, 7)));
        v.sel = Some(v.everything());
        assert_eq!(v.selected_text(), "$ ls -l\ntotal 8\na.txt  b.txt");
        let mut v = screen(&["$ echo hi", "hi", "$ ", "", "   "]);
        v.sel = Some(v.everything());
        assert_eq!(v.selected_text(), "$ echo hi\nhi\n$", "not the blank rows under the prompt");
    }

    #[test]
    fn writing_over_a_selection_drops_it_and_writing_elsewhere_keeps_it() {
        let mut v = screen(&["one", "two", "three"]);
        v.sel = Some(((0, 0), (0, 3)));
        let run = Run { text: "new".into(), fg: None, bg: None, bold: false, underline: false };
        let frame = |row: u16| ScreenFrame {
            cols: 20,
            rows: 3,
            lines: vec![(row, vec![run.clone()])],
            cursor: None,
            app_cursor: false,
            bracketed_paste: false,
        };
        v.apply(frame(2));
        assert_eq!(v.selected_text(), "one");
        v.apply(frame(0));
        assert_eq!(v.selection(), None);
    }

    #[test]
    fn places_are_the_edges_between_cells_and_cells_are_under_the_pointer() {
        let cell = (8.0, 18.0);
        assert_eq!(place_at(PAD + 8.0 * 3.0 + 3.0, PAD + 20.0, cell, 4), (1, 3), "nearer the left edge");
        assert_eq!(place_at(PAD + 8.0 * 3.0 + 5.0, PAD + 20.0, cell, 4), (1, 4));
        assert_eq!(cell_at(PAD + 8.0 * 3.0 + 5.0, PAD + 20.0, cell, 4), (1, 3));
        assert_eq!(place_at(-5.0, 999.0, cell, 4), (3, 0), "kept on the screen");
    }
}
