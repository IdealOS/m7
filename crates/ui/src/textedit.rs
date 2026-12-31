//! Text editing: a string with a caret and an optional selection, as text fields
//! and text areas use it. Positions are character (Unicode scalar) indexes, as in
//! Loro's text, so an edit can go to the database unchanged.
//!
//! Every change is also returned as a [`Splice`] (at, delete, insert), which is
//! what a field bound to a document sends to `dbd`.

use crate::syntax;

/// One change to the text: at character `at`, delete `delete` characters, then
/// insert `insert`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub at: usize,
    pub delete: usize,
    pub insert: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    text: String,
    /// The caret, as a character index.
    caret: usize,
    /// The other end of the selection, if there is one.
    anchor: Option<usize>,
}

/// How a caret move goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// The start and end of the whole text.
    Home,
    End,
    /// The start and end of the caret's line (lines end at `\n`).
    LineStart,
    LineEnd,
    /// The start of the caret's paragraph, or of the one before if it's there
    /// already; the end of it, or of the next (Option-Up and -Down on a Mac).
    ParagraphUp,
    ParagraphDown,
    /// To a character index (a click, or up and down in a text area).
    To(usize),
}

impl Edit {
    /// `text` with the caret at its end.
    pub fn new(text: &str) -> Edit {
        Edit { text: text.to_owned(), caret: text.chars().count(), anchor: None }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selection's other end: the caret when nothing is selected.
    pub fn anchor(&self) -> usize {
        self.anchor.unwrap_or(self.caret)
    }

    /// Select from `anchor` to `caret` (an app asking, as find does), each kept
    /// within the text.
    pub fn select_range(&mut self, anchor: usize, caret: usize) {
        let len = self.len();
        self.caret = caret.min(len);
        self.anchor = Some(anchor.min(len)).filter(|&a| a != self.caret);
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    /// The selection as (start, end), if it's not empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.caret).then(|| (a.min(self.caret), a.max(self.caret)))
    }

    pub fn selected_text(&self) -> String {
        self.selection().map(|(a, b)| self.slice(a, b)).unwrap_or_default()
    }

    fn slice(&self, a: usize, b: usize) -> String {
        self.text.chars().skip(a).take(b - a).collect()
    }

    fn byte(&self, char_index: usize) -> usize {
        self.text.char_indices().nth(char_index).map_or(self.text.len(), |(i, _)| i)
    }

    /// Replace the whole text (from the app or the database) keeping the caret in range.
    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_owned();
        self.caret = self.caret.min(self.len());
        self.anchor = None;
    }

    /// Take `text`, changed elsewhere (another window, a restore), keeping the
    /// caret and selection on the same characters where they survive. The
    /// change is taken to be the stretch between the longest common prefix and
    /// suffix: a position before it stays, one after it moves by the change in
    /// length, and one inside it goes to the end of the new stretch.
    pub fn follow(&mut self, text: &str) {
        let old: Vec<char> = self.text.chars().collect();
        let new: Vec<char> = text.chars().collect();
        let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - prefix;
        let suffix = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        let (old_end, new_end) = (old.len() - suffix, new.len() - suffix);
        let moved = |i: usize| moved_through(i, prefix, old_end, new_end);
        let caret = moved(self.caret);
        self.anchor = self.anchor.map(moved).filter(|&a| a != caret);
        self.caret = caret;
        self.text = text.to_owned();
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.len();
    }

    /// Move the caret; with `extend`, grow or shrink the selection instead of dropping it.
    pub fn move_caret(&mut self, m: Move, extend: bool) {
        let len = self.len();
        // Without Shift, Left and Right collapse a selection to its edge.
        if !extend && let Some((a, b)) = self.selection() {
            match m {
                Move::Left => {
                    self.caret = a;
                    self.anchor = None;
                    return;
                }
                Move::Right => {
                    self.caret = b;
                    self.anchor = None;
                    return;
                }
                _ => {}
            }
        }
        let chars: Vec<char> = self.text.chars().collect();
        let to = match m {
            Move::Left => self.caret.saturating_sub(1),
            Move::Right => (self.caret + 1).min(len),
            Move::Home => 0,
            Move::End => len,
            Move::LineStart => {
                let mut i = self.caret;
                while i > 0 && chars[i - 1] != '\n' {
                    i -= 1;
                }
                i
            }
            Move::LineEnd => {
                let mut i = self.caret;
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
                i
            }
            Move::To(i) => i.min(len),
            Move::ParagraphUp => {
                let mut i = self.caret;
                if i > 0 && chars[i - 1] == '\n' {
                    i -= 1;
                }
                while i > 0 && chars[i - 1] != '\n' {
                    i -= 1;
                }
                i
            }
            Move::ParagraphDown => {
                let mut i = self.caret;
                if i < len && chars[i] == '\n' {
                    i += 1;
                }
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
                i
            }
            Move::WordLeft => {
                let mut i = self.caret;
                while i > 0 && chars[i - 1].is_whitespace() {
                    i -= 1;
                }
                while i > 0 && !chars[i - 1].is_whitespace() {
                    i -= 1;
                }
                i
            }
            Move::WordRight => {
                let mut i = self.caret;
                while i < len && chars[i].is_whitespace() {
                    i += 1;
                }
                while i < len && !chars[i].is_whitespace() {
                    i += 1;
                }
                i
            }
        };
        if extend {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = to;
    }

    /// Type `s` over the selection (or at the caret).
    pub fn insert(&mut self, s: &str) -> Splice {
        let (at, end) = self.selection().unwrap_or((self.caret, self.caret));
        let (b0, b1) = (self.byte(at), self.byte(end));
        self.text.replace_range(b0..b1, s);
        self.caret = at + s.chars().count();
        self.anchor = None;
        Splice { at, delete: end - at, insert: s.to_owned() }
    }

    /// Delete the selection, or the character before the caret.
    pub fn backspace(&mut self) -> Option<Splice> {
        match self.selection() {
            Some(_) => Some(self.insert("")),
            None if self.caret > 0 => {
                self.anchor = Some(self.caret - 1);
                Some(self.insert(""))
            }
            None => None,
        }
    }

    /// Delete the selection, or the character after the caret.
    pub fn delete(&mut self) -> Option<Splice> {
        match self.selection() {
            Some(_) => Some(self.insert("")),
            None if self.caret < self.len() => {
                self.anchor = Some(self.caret + 1);
                Some(self.insert(""))
            }
            None => None,
        }
    }

    /// Delete from the caret to where `m` would move it (or the selection, if any).
    pub fn delete_to(&mut self, m: Move) -> Option<Splice> {
        if self.selection().is_none() {
            let from = self.caret;
            self.move_caret(m, false);
            if self.caret == from {
                return None;
            }
            self.anchor = Some(from);
        }
        Some(self.insert(""))
    }

    /// Emacs's Ctrl-K: delete to the end of the line, or the line break if the
    /// caret is already there. Returns what went, to yank back.
    pub fn kill_line(&mut self) -> Option<(String, Splice)> {
        let from = self.caret;
        self.move_caret(Move::LineEnd, false);
        if self.caret == from {
            self.move_caret(Move::Right, false);
        }
        if self.caret == from {
            return None;
        }
        self.anchor = Some(from);
        let killed = self.selected_text();
        Some((killed, self.insert("")))
    }

    /// Emacs's Ctrl-T: swap the characters either side of the caret (the last two,
    /// at the end of the text), leaving the caret after them.
    pub fn transpose(&mut self) -> Option<Splice> {
        let len = self.len();
        if len < 2 || self.caret == 0 {
            return None;
        }
        let at = if self.caret >= len { len - 2 } else { self.caret - 1 };
        let chars: Vec<char> = self.text.chars().collect();
        let swapped: String = [chars[at + 1], chars[at]].iter().collect();
        self.caret = at;
        self.anchor = Some(at + 2);
        let s = self.insert(&swapped);
        Some(s)
    }

    /// Remove and return the selected text.
    pub fn cut(&mut self) -> Option<(String, Splice)> {
        let text = self.selected_text();
        if text.is_empty() {
            return None;
        }
        Some((text, self.insert("")))
    }
}

/// The brackets that open a level of indent, and what closes each.
const OPENERS: [(char, char); 3] = [('{', '}'), ('(', ')'), ('[', ']')];

/// Code editing: what Enter, Tab, Shift-Tab and Backspace do in a text area
/// that types indents (its `tabs` prop). `unit` is one level of indent, a tab
/// or some spaces.
impl Edit {
    /// The start of the line character `i` is on.
    fn line_start(chars: &[char], mut i: usize) -> usize {
        while i > 0 && chars[i - 1] != '\n' {
            i -= 1;
        }
        i
    }

    /// Enter, keeping the line's indent: a line break and the leading spaces
    /// and tabs of the caret's line (as far as the caret), and a level more
    /// after an opening bracket, or after a colon in Python (`colon`). Between
    /// a bracket and the one that closes it, the closing one goes on a line of
    /// its own, back at the line's indent.
    pub fn newline(&mut self, unit: &str, colon: bool) -> Splice {
        let chars: Vec<char> = self.text.chars().collect();
        let (at, end) = self.selection().unwrap_or((self.caret, self.caret));
        let start = Edit::line_start(&chars, at);
        let indent: String = chars[start..at].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
        let before = chars[start..at].iter().rev().find(|c| !c.is_whitespace()).copied();
        let opens = before.is_some_and(|c| OPENERS.iter().any(|(o, _)| *o == c) || (colon && c == ':'));
        let deeper = if opens { format!("{indent}{unit}") } else { indent.clone() };
        let closes = OPENERS.iter().any(|&(o, c)| before == Some(o) && chars.get(end) == Some(&c));
        let first = format!("\n{deeper}");
        let s = if closes { format!("{first}\n{indent}") } else { first.clone() };
        let splice = self.insert(&s);
        self.caret = at + first.chars().count();
        splice
    }

    /// The lines the selection covers, or the caret's line: from the start of
    /// the first to the end of the last. A selection ending at the start of a
    /// line leaves that line out.
    fn selected_lines(&self, chars: &[char]) -> (usize, usize) {
        let (a, mut b) = self.selection().unwrap_or((self.caret, self.caret));
        if b > a && chars[b - 1] == '\n' {
            b -= 1;
        }
        let start = Edit::line_start(chars, a);
        let mut end = b;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        (start, end)
    }

    /// Change each of the selected lines with `f`, which is given a line and
    /// returns it changed and how many characters were added (or, negative,
    /// taken) at its start. The selection moves with its text. One splice, so
    /// one undo.
    fn change_lines(&mut self, f: impl Fn(&str) -> (String, isize)) -> Option<Splice> {
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selected_lines(&chars);
        let block: String = chars[start..end].iter().collect();
        let (mut out, mut shifts) = (Vec::new(), Vec::new());
        let mut line_at = start;
        for line in block.split('\n') {
            let (changed, shift) = f(line);
            shifts.push((line_at, shift));
            line_at += line.chars().count() + 1;
            out.push(changed);
        }
        let new = out.join("\n");
        if new == block {
            return None;
        }
        // A position moves by its own line's shift, but never back past the
        // line's start, and a selection starting at a line's start stays there.
        let moved = |i: usize, keep_start: bool| {
            let &(line, shift) = shifts.iter().rev().find(|(s, _)| *s <= i).unwrap_or(&(start, 0));
            let before: isize = shifts.iter().take_while(|(s, _)| *s < line).map(|(_, d)| d).sum();
            let col = (i - line) as isize;
            let col = if keep_start && col == 0 { 0 } else { (col + shift).max(0) };
            (line as isize + before + col) as usize
        };
        let (anchor, caret) = (self.anchor(), self.caret);
        let first = anchor.min(caret);
        let (b0, b1) = (self.byte(start), self.byte(end));
        self.text.replace_range(b0..b1, &new);
        let (a2, c2) = (moved(anchor, anchor == first), moved(caret, caret == first && anchor != caret));
        self.caret = c2;
        self.anchor = Some(a2).filter(|&a| a != c2);
        Some(Splice { at: start, delete: end - start, insert: new })
    }

    /// Tab: one level of indent at the caret, or with a selection, at the start
    /// of each line it covers.
    pub fn indent(&mut self, unit: &str) -> Option<Splice> {
        if self.selection().is_none() {
            return Some(self.insert(unit));
        }
        let n = unit.chars().count() as isize;
        self.change_lines(
            |line| if line.is_empty() { (String::new(), 0) } else { (format!("{unit}{line}"), n) },
        )
    }

    /// Shift-Tab: a level of indent off the start of the caret's line, or of
    /// each line the selection covers: a tab, or up to a level's spaces (four
    /// where a level is a tab).
    pub fn outdent(&mut self, unit: &str) -> Option<Splice> {
        let width = if unit == "\t" { 4 } else { unit.chars().count().max(1) };
        self.change_lines(|line| {
            let cut = if line.starts_with('\t') {
                1
            } else {
                line.chars().take(width).take_while(|c| *c == ' ').count()
            };
            (line.chars().skip(cut).collect(), -(cut as isize))
        })
    }

    /// Backspace where the caret has only spaces before it on its line and a
    /// level is spaces: back to the level before, as if indents were tabs.
    /// None where it's an ordinary Backspace.
    pub fn outdent_back(&mut self, unit: &str) -> Option<Splice> {
        let width = unit.chars().count();
        if self.selection().is_some() || unit.contains('\t') || width < 2 {
            return None;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let start = Edit::line_start(&chars, self.caret);
        let col = self.caret - start;
        if col == 0 || chars[start..self.caret].iter().any(|c| *c != ' ') {
            return None;
        }
        let back = match col % width {
            0 => width,
            k => k,
        };
        self.anchor = Some(self.caret - back);
        Some(self.insert(""))
    }
}

/// More code editing: comments, moving and copying lines, and brackets.
impl Edit {
    /// Comment out the selected lines (or the caret's), or, where every line
    /// that isn't blank already is, uncomment them. `open` starts a comment
    /// (`//`, `#`); `close`, if not empty, ends one at the line's end (CSS's
    /// `*/`). Comments go at the lines' shallowest indent, so they line up.
    pub fn toggle_comment(&mut self, open: &str, close: &str) -> Option<Splice> {
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selected_lines(&chars);
        let block: String = chars[start..end].iter().collect();
        let is_space = |c: &char| *c == ' ' || *c == '\t';
        let filled: Vec<&str> = block.split('\n').filter(|l| !l.trim().is_empty()).collect();
        if filled.is_empty() {
            return None;
        }
        let commented = filled.iter().all(|l| l.trim_start().starts_with(open));
        let (open_n, close_n) = (open.chars().count() as isize, close.chars().count());
        if commented {
            return self.change_lines(|line| {
                let lead: String = line.chars().take_while(is_space).collect();
                let rest = &line[lead.len()..];
                let Some(mut r) = rest.strip_prefix(open) else { return (line.to_owned(), 0) };
                let space = r.starts_with(' ');
                if space {
                    r = &r[1..];
                }
                let mut r = r.to_owned();
                if close_n > 0
                    && let Some(cut) = r.trim_end().strip_suffix(close)
                {
                    r = cut.strip_suffix(' ').unwrap_or(cut).to_owned();
                }
                (format!("{lead}{r}"), -(open_n + space as isize))
            });
        }
        let indent = filled.iter().map(|l| l.chars().take_while(is_space).count()).min().unwrap_or(0);
        self.change_lines(|line| {
            if line.trim().is_empty() {
                return (line.to_owned(), 0);
            }
            let head: String = line.chars().take(indent).collect();
            let tail: String = line.chars().skip(indent).collect();
            let tail = if close.is_empty() { tail } else { format!("{tail} {close}") };
            (format!("{head}{open} {tail}"), open_n + 1)
        })
    }

    /// Check the tasks (Markdown's `- [ ]`) on the selected lines (or the caret's),
    /// or, where every one already is, uncheck them. Where there are none, the
    /// lines become tasks.
    pub fn toggle_tasks(&mut self) -> Option<Splice> {
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selected_lines(&chars);
        let block: String = chars[start..end].iter().collect();
        let tasks: Vec<bool> = block.split('\n').filter_map(|l| Some(syntax::task(l)?.1)).collect();
        let alone = !block.contains('\n');
        let selected = self.selection().is_some();
        let mut splice = self.change_lines(|line| {
            if let Some((at, _)) = syntax::task(line) {
                let mark = if tasks.contains(&false) { "x" } else { " " };
                return (format!("{}{mark}{}", &line[..at + 1], &line[at + 2..]), 0);
            }
            if !tasks.is_empty() || (line.trim().is_empty() && !alone) {
                return (line.to_owned(), 0);
            }
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            let (head, words) = match syntax::list_marker(&line[indent..]) {
                Some(marker) => (line[..indent + marker].to_owned(), &line[indent + marker..]),
                None => (format!("{}- ", &line[..indent]), &line[indent..]),
            };
            let out = format!("{head}[ ] {words}");
            let added = out.chars().count() - line.chars().count();
            (out, added as isize)
        })?;
        if !selected {
            self.anchor = None;
        }
        // Only what changed: someone else may be typing in the same line.
        let new: Vec<char> = splice.insert.chars().collect();
        let old = &chars[start..end];
        let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - same;
        let after = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        splice.at += same;
        splice.delete = old.len() - same - after;
        splice.insert = new[same..new.len() - after].iter().collect();
        Some(splice)
    }

    /// Check or uncheck the task whose `[ ]` starts at character `at`, and put the
    /// caret at its words.
    pub fn toggle_task_at(&mut self, at: usize) -> Option<Splice> {
        let mark = self.text.chars().nth(at + 1)?;
        let new = if mark == ' ' { "x" } else { " " };
        let (from, to) = (self.byte(at + 1), self.byte(at + 2));
        self.text.replace_range(from..to, new);
        self.select_range(at + 4, at + 4);
        Some(Splice { at: at + 1, delete: 1, insert: new.to_owned() })
    }

    /// Swap the selected lines (or the caret's) with the line above, or below
    /// (`up` false), keeping the selection on them. None at the top (or the
    /// bottom).
    pub fn move_lines(&mut self, up: bool) -> Option<Splice> {
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selected_lines(&chars);
        let block: String = chars[start..end].iter().collect();
        let (at, until, new, by) = if up {
            if start == 0 {
                return None;
            }
            let above = Edit::line_start(&chars, start - 1);
            let line: String = chars[above..start - 1].iter().collect();
            (above, end, format!("{block}\n{line}"), -((start - above) as isize))
        } else {
            if end >= chars.len() {
                return None;
            }
            let mut below = end + 1;
            while below < chars.len() && chars[below] != '\n' {
                below += 1;
            }
            let line: String = chars[end + 1..below].iter().collect();
            (start, below, format!("{line}\n{block}"), (below - end) as isize)
        };
        let (b0, b1) = (self.byte(at), self.byte(until));
        self.text.replace_range(b0..b1, &new);
        self.caret = self.caret.saturating_add_signed(by);
        self.anchor = self.anchor.map(|a| a.saturating_add_signed(by));
        Some(Splice { at, delete: until - at, insert: new })
    }

    /// Copy the selected lines (or the caret's) below themselves, and select
    /// the copy as they were selected.
    pub fn duplicate_lines(&mut self) -> Splice {
        let chars: Vec<char> = self.text.chars().collect();
        let (start, end) = self.selected_lines(&chars);
        let block: String = chars[start..end].iter().collect();
        let insert = format!("\n{block}");
        let b = self.byte(end);
        self.text.insert_str(b, &insert);
        let by = end - start + 1;
        self.caret += by;
        self.anchor = self.anchor.map(|a| a + by);
        Splice { at: end, delete: 0, insert }
    }
}

/// The brackets that pair: what opens, what closes.
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// The bracket by the caret at `caret` and the one that pairs with it: the
/// bracket just after the caret, or else the one just before. Brackets where
/// `skip` is true (in strings and comments) don't count. None where there's
/// no bracket by the caret, or nothing pairs with it.
pub fn bracket_pair(chars: &[char], caret: usize, skip: &dyn Fn(usize) -> bool) -> Option<(usize, usize)> {
    let is_bracket =
        |i: usize| chars.get(i).is_some_and(|c| PAIRS.iter().any(|(o, cl)| c == o || c == cl)) && !skip(i);
    let at = [Some(caret), caret.checked_sub(1)].into_iter().flatten().find(|&i| is_bracket(i))?;
    let c = chars[at];
    let (open, close, forward) = match PAIRS.iter().find(|(o, cl)| c == *o || c == *cl) {
        Some(&(o, cl)) => (o, cl, c == o),
        None => return None,
    };
    let mut depth = 0usize;
    let mut i = at;
    loop {
        if forward {
            i += 1;
            if i >= chars.len() {
                return None;
            }
        } else {
            i = i.checked_sub(1)?;
        }
        if skip(i) {
            continue;
        }
        let (deeper, back) = if forward { (open, close) } else { (close, open) };
        if chars[i] == deeper {
            depth += 1;
        } else if chars[i] == back {
            if depth == 0 {
                return Some((at, i));
            }
            depth -= 1;
        }
    }
}

/// Where position `i` goes when the text between `prefix` and `old_end` is
/// replaced by text ending at `new_end` (see [`Edit::follow`]).
fn moved_through(i: usize, prefix: usize, old_end: usize, new_end: usize) -> usize {
    if i <= prefix {
        i
    } else if i >= old_end {
        i - old_end + new_end
    } else {
        new_end
    }
}

#[cfg(test)]
mod tests {
    fn code(text: &str, anchor: usize, caret: usize) -> Edit {
        let mut e = Edit::new(text);
        e.select_range(anchor, caret);
        e
    }

    #[test]
    fn comments_toggle_at_the_shallowest_indent() {
        let mut e = code("fn a() {\n    x();\n\n  y();\n}", 9, 24);
        e.toggle_comment("//", "").unwrap();
        assert_eq!(e.text(), "fn a() {\n  //   x();\n\n  // y();\n}");
        // Again: uncommented, as it was.
        e.toggle_comment("//", "").unwrap();
        assert_eq!(e.text(), "fn a() {\n    x();\n\n  y();\n}");
        // A line already commented among others that aren't: all get one.
        let mut e = code("# a\nb", 0, 5);
        e.toggle_comment("#", "").unwrap();
        assert_eq!(e.text(), "# # a\n# b");
        // CSS comments close at the line's end.
        let mut e = code("a { color: red; }", 3, 3);
        e.toggle_comment("/*", "*/").unwrap();
        assert_eq!(e.text(), "/* a { color: red; } */");
        e.toggle_comment("/*", "*/").unwrap();
        assert_eq!(e.text(), "a { color: red; }");
        // The caret stays on its text.
        let mut e = code("let x;", 4, 4);
        e.toggle_comment("//", "").unwrap();
        assert_eq!((e.text(), e.caret()), ("// let x;", 7));
        assert_eq!(code("\n\n", 0, 0).toggle_comment("//", ""), None);
    }

    #[test]
    fn tasks_toggle_on_the_selected_lines() {
        let mut e = code("- [ ] é\n- [x] b\n\nc", 3, 14);
        // One isn't checked: all get checked, and only that one changes.
        assert_eq!(e.toggle_tasks(), Some(Splice { at: 3, delete: 1, insert: "x".into() }));
        assert_eq!((e.text(), e.anchor(), e.caret()), ("- [x] é\n- [x] b\n\nc", 3, 14));
        e.toggle_tasks().unwrap();
        assert_eq!(e.text(), "- [ ] é\n- [ ] b\n\nc");
        // Lines without a box get one, a list's keeping its marker.
        let mut e = code("  1. a\n\nb", 0, 9);
        e.toggle_tasks().unwrap();
        assert_eq!(e.text(), "  1. [ ] a\n\n- [ ] b");
        // On an empty line the caret goes past the new box, with nothing selected.
        let mut e = code("a\n", 2, 2);
        assert_eq!(e.toggle_tasks(), Some(Splice { at: 2, delete: 0, insert: "- [ ] ".into() }));
        assert_eq!((e.anchor(), e.caret()), (8, 8));
        assert_eq!(e.toggle_task_at(4), Some(Splice { at: 5, delete: 1, insert: "x".into() }));
        assert_eq!((e.text(), e.caret()), ("a\n- [x] ", 8));
    }

    #[test]
    fn lines_move_up_and_down_with_their_selection() {
        let mut e = code("a\nb\nc", 2, 2);
        let s = e.move_lines(true).unwrap();
        assert_eq!((e.text(), e.caret()), ("b\na\nc", 0));
        assert_eq!(s, Splice { at: 0, delete: 3, insert: "b\na".into() });
        assert_eq!(e.move_lines(true), None);
        e.move_lines(false).unwrap();
        e.move_lines(false).unwrap();
        assert_eq!((e.text(), e.caret()), ("a\nc\nb", 4));
        assert_eq!(e.move_lines(false), None);
        // Two lines together, still selected.
        let mut e = code("1\n2\n3\n4", 2, 5);
        e.move_lines(false).unwrap();
        assert_eq!(e.text(), "1\n4\n2\n3");
        assert_eq!(e.selected_text(), "2\n3");
    }

    #[test]
    fn duplicating_copies_the_lines_below_and_selects_the_copy() {
        let mut e = code("a\nbc\nd", 4, 4);
        let s = e.duplicate_lines();
        assert_eq!((e.text(), e.caret()), ("a\nbc\nbc\nd", 7));
        assert_eq!(s, Splice { at: 4, delete: 0, insert: "\nbc".into() });
        let mut e = code("x\ny", 0, 3);
        e.duplicate_lines();
        assert_eq!(e.text(), "x\ny\nx\ny");
        assert_eq!(e.selected_text(), "x\ny");
    }

    #[test]
    fn brackets_pair_past_strings_and_comments() {
        let chars: Vec<char> = "f(a[1], \")\", {b}) // )".chars().collect();
        let quoted = |i: usize| (8..11).contains(&i) || i >= 18;
        let none = |_: usize| false;
        // After the caret, or before it.
        assert_eq!(super::bracket_pair(&chars, 1, &quoted), Some((1, 16)));
        assert_eq!(super::bracket_pair(&chars, 17, &quoted), Some((16, 1)));
        assert_eq!(super::bracket_pair(&chars, 3, &quoted), Some((3, 5)));
        assert_eq!(super::bracket_pair(&chars, 14, &quoted), Some((13, 15)));
        // Counting the quoted one, it pairs too early.
        assert_eq!(super::bracket_pair(&chars, 1, &none), Some((1, 9)));
        assert_eq!(super::bracket_pair(&chars, 0, &quoted), None);
        assert_eq!(super::bracket_pair(&"((".chars().collect::<Vec<_>>(), 0, &none), None);
    }

    #[test]
    fn apps_select_ranges_and_option_arrows_go_by_paragraph() {
        let mut e = Edit::new("one\ntwo three\nfour");
        e.select_range(4, 7);
        assert_eq!((e.anchor(), e.caret(), e.selected_text()), (4, 7, "two".into()));
        e.select_range(99, 99);
        assert_eq!((e.anchor(), e.caret(), e.selection()), (18, 18, None), "kept within the text");
        e.move_caret(Move::To(8), false);
        e.move_caret(Move::ParagraphUp, false);
        assert_eq!(e.caret(), 4, "to its paragraph's start");
        e.move_caret(Move::ParagraphUp, false);
        assert_eq!(e.caret(), 0, "already there: the one before");
        e.move_caret(Move::ParagraphDown, false);
        assert_eq!(e.caret(), 3);
        e.move_caret(Move::ParagraphDown, true);
        assert_eq!((e.caret(), e.selected_text()), (13, "\ntwo three".into()));
    }

    use super::*;

    #[test]
    fn typing_moving_and_deleting() {
        let mut e = Edit::new("hello");
        assert_eq!(e.insert(" world"), Splice { at: 5, delete: 0, insert: " world".into() });
        e.move_caret(Move::Home, false);
        assert_eq!(e.insert(">"), Splice { at: 0, delete: 0, insert: ">".into() });
        assert_eq!(e.text(), ">hello world");
        assert_eq!(e.backspace(), Some(Splice { at: 0, delete: 1, insert: "".into() }));
        assert_eq!(e.backspace(), None, "nothing before the caret");
        assert_eq!(e.delete(), Some(Splice { at: 0, delete: 1, insert: "".into() }));
        assert_eq!(e.text(), "ello world");
        e.move_caret(Move::End, false);
        assert_eq!(e.delete(), None);
    }

    #[test]
    fn selections_replace_and_collapse() {
        let mut e = Edit::new("one two three");
        e.move_caret(Move::Home, false);
        e.move_caret(Move::WordRight, true);
        assert_eq!(e.selected_text(), "one");
        assert_eq!(e.insert("1"), Splice { at: 0, delete: 3, insert: "1".into() });
        assert_eq!(e.text(), "1 two three");
        e.move_caret(Move::End, false);
        e.move_caret(Move::WordLeft, true);
        assert_eq!(e.selected_text(), "three");
        e.move_caret(Move::Left, false);
        assert_eq!((e.caret(), e.selection()), (6, None), "Left collapses to the start");
        e.select_all();
        let (cut, splice) = e.cut().unwrap();
        assert_eq!((cut.as_str(), splice.delete, e.text()), ("1 two three", 11, ""));
        assert!(e.cut().is_none());
    }

    #[test]
    fn positions_are_characters_not_bytes() {
        let mut e = Edit::new("héllo 😀");
        assert_eq!(e.caret(), 7);
        assert_eq!(e.backspace(), Some(Splice { at: 6, delete: 1, insert: "".into() }));
        e.move_caret(Move::To(2), false);
        e.insert("ü");
        assert_eq!(e.text(), "héüllo ");
        e.move_caret(Move::To(99), false);
        assert_eq!(e.caret(), 7, "clamped to the end");
        e.set_text("ab");
        assert_eq!(e.caret(), 2);
    }

    #[test]
    fn line_moves_kills_deletes_and_transposes() {
        let mut e = Edit::new("one two\nthree four");
        e.move_caret(Move::To(12), false); // in "three"
        e.move_caret(Move::LineStart, false);
        assert_eq!(e.caret(), 8);
        e.move_caret(Move::LineEnd, false);
        assert_eq!(e.caret(), 18);
        e.move_caret(Move::To(4), false);
        e.move_caret(Move::LineEnd, true);
        assert_eq!(e.selected_text(), "two");
        // Kill to the line's end, then the line break itself.
        e.move_caret(Move::To(4), false);
        assert_eq!(e.kill_line().unwrap().0, "two");
        assert_eq!(e.kill_line().unwrap().0, "\n");
        assert_eq!(e.text(), "one three four");
        // Delete a word back, and to the line's start.
        e.move_caret(Move::End, false);
        e.delete_to(Move::WordLeft);
        assert_eq!(e.text(), "one three ");
        e.delete_to(Move::LineStart);
        assert_eq!(e.text(), "");
        assert!(e.delete_to(Move::LineStart).is_none());
        // Transpose: the two characters either side, or the last two at the end.
        let mut e = Edit::new("ab");
        e.transpose();
        assert_eq!((e.text(), e.caret()), ("ba", 2));
        e.move_caret(Move::To(1), false);
        e.transpose();
        assert_eq!((e.text(), e.caret()), ("ab", 2));
    }

    #[test]
    fn following_a_change_elsewhere_keeps_the_caret_in_place() {
        // Typed before the caret: it moves along with its character.
        let mut e = Edit::new("hello world");
        e.move_caret(Move::To(6), false);
        e.follow("well, hello world");
        assert_eq!((e.text(), e.caret()), ("well, hello world", 12));
        // After the caret: it stays.
        e.follow("well, hello world!");
        assert_eq!(e.caret(), 12);
        // Its own text deleted around it: to the end of what replaced it.
        e.follow("well, hi!");
        assert_eq!(e.caret(), 8);
        // A selection keeps both ends; non-ASCII counts in characters.
        let mut e = Edit::new("ça va bien");
        e.move_caret(Move::To(3), false);
        e.move_caret(Move::To(5), true);
        e.follow("oui, ça va bien");
        assert_eq!((e.selection(), e.selected_text()), (Some((8, 10)), "va".into()));
        // Repeated letters: the prefix and suffix don't overlap.
        let mut e = Edit::new("aaa");
        e.follow("aa");
        assert_eq!(e.caret(), 2);
        // Text added right at the caret goes after it, as another writer's would.
        e.follow("aaaa");
        assert_eq!(e.caret(), 2);
        // Unchanged is a no-op.
        e.move_caret(Move::To(1), false);
        e.follow("aaaa");
        assert_eq!(e.caret(), 1);
    }

    #[test]
    fn enter_keeps_the_indent_and_adds_a_level_after_an_opener() {
        let mut e = Edit::new("    let x = 1;");
        e.newline("    ", false);
        assert_eq!((e.text(), e.caret()), ("    let x = 1;\n    ", 19));
        let mut e = Edit::new("fn main() {");
        e.newline("    ", false);
        assert_eq!(e.text(), "fn main() {\n    ");
        // Between brackets: the closing one goes on its own line.
        let mut e = Edit::new("\tif (x) {}");
        e.move_caret(Move::To(9), false);
        e.newline("\t", false);
        assert_eq!((e.text(), e.caret()), ("\tif (x) {\n\t\t\n\t}", 12));
        // Python's colon, only in Python.
        let mut e = Edit::new("def f():");
        e.newline("  ", true);
        assert_eq!(e.text(), "def f():\n  ");
        let mut e = Edit::new("note:");
        e.newline("  ", false);
        assert_eq!(e.text(), "note:\n");
        // A caret inside the indent keeps only what's before it.
        let mut e = Edit::new("        x");
        e.move_caret(Move::To(2), false);
        e.newline("  ", false);
        assert_eq!(e.text(), "  \n        x");
    }

    #[test]
    fn tab_and_shift_tab_indent_and_outdent_the_selected_lines() {
        // No selection: Tab types a level at the caret.
        let mut e = Edit::new("ab");
        e.move_caret(Move::To(1), false);
        assert_eq!(e.indent("  "), Some(Splice { at: 1, delete: 0, insert: "  ".into() }));
        assert_eq!(e.text(), "a  b");
        // A selection over two lines (ending at the start of a third, which is
        // left alone): each gets a level, as one splice; empty lines stay empty.
        let mut e = Edit::new("one\n\ntwo\nthree");
        e.select_range(1, 9);
        let s = e.indent("\t").unwrap();
        assert_eq!((s.at, s.delete, s.insert.as_str()), (0, 8, "\tone\n\n\ttwo"));
        assert_eq!(e.text(), "\tone\n\n\ttwo\nthree");
        assert_eq!(e.selected_text(), "ne\n\n\ttwo\n", "the selection moves with its text");
        // Shift-Tab takes them off again.
        e.outdent("\t").unwrap();
        assert_eq!(e.text(), "one\n\ntwo\nthree");
        assert_eq!(e.selected_text(), "ne\n\ntwo\n");
        // Spaces: up to a level, and only spaces; nothing to take is no change.
        let mut e = Edit::new("      x\n y\nz");
        e.select_all();
        e.outdent("    ").unwrap();
        assert_eq!(e.text(), "  x\ny\nz");
        let mut e = Edit::new("z");
        assert_eq!(e.outdent("  "), None);
        // A whole-line selection stays whole.
        let mut e = Edit::new("a\nb\n");
        e.select_range(0, 4);
        e.indent("  ");
        assert_eq!(e.selection(), Some((0, 8)));
    }

    #[test]
    fn backspace_in_an_indent_of_spaces_goes_back_a_level() {
        let mut e = Edit::new("      x");
        e.move_caret(Move::To(6), false);
        assert_eq!(e.outdent_back("    "), Some(Splice { at: 4, delete: 2, insert: "".into() }));
        assert_eq!(e.outdent_back("    "), Some(Splice { at: 0, delete: 4, insert: "".into() }));
        assert_eq!(e.outdent_back("    "), None, "at the line's start");
        let mut e = Edit::new("  a ");
        assert_eq!(e.outdent_back("  "), None, "not only spaces before the caret");
        assert_eq!(e.outdent_back("\t"), None, "tabs are deleted one at a time anyway");
    }
}
