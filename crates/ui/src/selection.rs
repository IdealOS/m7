//! Which rows of a list are selected, and how clicks and keys change that.
//!
//! A selection is a sorted list of disjoint, inclusive row ranges, so selecting
//! all of a 10,000-song library is one range, not 10,000 numbers. It travels to
//! apps the same way (`[[0, 9999]]`), in `selection` events, and comes back in
//! the list's `selected` prop.
//!
//! Besides the rows, a list keeps an anchor (where a Shift-click or Shift-arrow
//! range starts) and a cursor (the row the keyboard is on). All three live in
//! the list's own props (`_selected`, `_anchor`, `_cursor`); this module only
//! computes the next state.

use serde_json::{Value, json};

/// How many rows a list lets the user select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Single,
    Multiple,
}

impl Mode {
    /// A list's `selectable` prop: `"single"` or `"multiple"` (anything else
    /// isn't selectable).
    pub fn of(v: Option<&Value>) -> Option<Mode> {
        match v?.as_str()? {
            "single" => Some(Mode::Single),
            "multiple" => Some(Mode::Multiple),
            _ => None,
        }
    }
}

/// A list's selection: rows, anchor and cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// Sorted, disjoint, not touching, each `(first, last)` inclusive.
    pub ranges: Vec<(usize, usize)>,
    pub anchor: Option<usize>,
    pub cursor: Option<usize>,
}

/// Modifier keys that change what a click does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Click {
    /// Shift: from the anchor to here.
    pub extend: bool,
    /// Command (or Ctrl): add or remove this row, keeping the others.
    pub toggle: bool,
}

/// A keyboard move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Ranges from a JSON value `[[first, last], ...]`, made sorted and disjoint.
/// Anything malformed is left out.
pub fn ranges_from(v: Option<&Value>) -> Vec<(usize, usize)> {
    let pairs = v.and_then(Value::as_array).into_iter().flatten().filter_map(|r| {
        let n = |i: usize| r.get(i).and_then(Value::as_u64).map(|n| n as usize);
        let (a, b) = (n(0)?, n(1)?);
        Some((a.min(b), a.max(b)))
    });
    normalize(pairs.collect())
}

/// Ranges as JSON, `[[first, last], ...]`.
pub fn ranges_json(ranges: &[(usize, usize)]) -> Value {
    json!(ranges.iter().map(|&(a, b)| [a, b]).collect::<Vec<_>>())
}

/// Sorted, merged where they overlap or touch.
fn normalize(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Whether `row` is in `ranges` (sorted and disjoint).
pub fn contains(ranges: &[(usize, usize)], row: usize) -> bool {
    let i = ranges.partition_point(|&(_, b)| b < row);
    ranges.get(i).is_some_and(|&(a, _)| a <= row)
}

/// `ranges` with every row past `count` dropped (the list got shorter).
fn within(ranges: &[(usize, usize)], count: usize) -> Vec<(usize, usize)> {
    ranges.iter().filter(|&&(a, _)| a < count).map(|&(a, b)| (a, b.min(count - 1))).collect()
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Just `row`, with the anchor and cursor there.
    fn only(row: usize) -> Selection {
        Selection { ranges: vec![(row, row)], anchor: Some(row), cursor: Some(row) }
    }

    /// A press on `row` (or on no row: below the last) of a list of `count`
    /// rows, with `click`'s modifiers.
    pub fn click(&self, row: Option<usize>, count: usize, mode: Mode, click: Click) -> Selection {
        let Some(row) = row.filter(|&r| r < count) else {
            // Below the rows: a plain click clears a multiple selection; with a
            // modifier, or in a list that picks one thing (a sidebar), it
            // changes nothing.
            let keep = click.extend || click.toggle || mode == Mode::Single;
            return if keep { self.clone() } else { Selection::default() };
        };
        if mode == Mode::Single {
            return Selection::only(row);
        }
        if click.extend {
            let anchor = self.anchor.filter(|&a| a < count).unwrap_or(row);
            let range = (anchor.min(row), anchor.max(row));
            // Command-Shift adds the range to what's there; Shift alone replaces it.
            let mut ranges = if click.toggle { within(&self.ranges, count) } else { Vec::new() };
            ranges.push(range);
            return Selection { ranges: normalize(ranges), anchor: Some(anchor), cursor: Some(row) };
        }
        if click.toggle {
            let ranges = if contains(&self.ranges, row) {
                remove(&self.ranges, row)
            } else {
                let mut r = within(&self.ranges, count);
                r.push((row, row));
                normalize(r)
            };
            return Selection { ranges, anchor: Some(row), cursor: Some(row) };
        }
        Selection::only(row)
    }

    /// A keyboard move in a list of `count` rows showing `page` of them, with
    /// Shift (`extend`) growing the selection from the anchor. `None` if the
    /// list is empty.
    pub fn key(&self, nav: Nav, count: usize, page: usize, mode: Mode, extend: bool) -> Option<Selection> {
        if count == 0 {
            return None;
        }
        let last = count - 1;
        let page = page.max(1);
        let to = match (self.cursor.filter(|&c| c < count), nav) {
            // Nothing chosen yet: Down and Home start at the top, Up and End at the bottom.
            (None, Nav::Down | Nav::PageDown | Nav::Home) => 0,
            (None, Nav::Up | Nav::PageUp | Nav::End) => last,
            (Some(c), Nav::Up) => c.saturating_sub(1),
            (Some(c), Nav::Down) => (c + 1).min(last),
            (Some(c), Nav::PageUp) => c.saturating_sub(page),
            (Some(c), Nav::PageDown) => (c + page).min(last),
            (Some(_), Nav::Home) => 0,
            (Some(_), Nav::End) => last,
        };
        if extend && mode == Mode::Multiple {
            let anchor = self.anchor.filter(|&a| a < count).unwrap_or(to);
            return Some(Selection {
                ranges: vec![(anchor.min(to), anchor.max(to))],
                anchor: Some(anchor),
                cursor: Some(to),
            });
        }
        Some(Selection::only(to))
    }

    /// Every row of a list of `count`.
    pub fn all(&self, count: usize) -> Selection {
        if count == 0 {
            return Selection::default();
        }
        Selection {
            ranges: vec![(0, count - 1)],
            anchor: self.anchor.or(Some(0)),
            cursor: self.cursor.or(Some(0)),
        }
    }
}

/// `ranges` without `row`.
fn remove(ranges: &[(usize, usize)], row: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(ranges.len() + 1);
    for &(a, b) in ranges {
        if row < a || row > b {
            out.push((a, b));
            continue;
        }
        if a < row {
            out.push((a, row - 1));
        }
        if row < b {
            out.push((row + 1, b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Click = Click { extend: false, toggle: false };
    const SHIFT: Click = Click { extend: true, toggle: false };
    const CMD: Click = Click { extend: false, toggle: true };

    #[test]
    fn a_plain_click_selects_one_row_and_below_the_rows_clears() {
        let s = Selection::default().click(Some(3), 10, Mode::Multiple, PLAIN);
        assert_eq!(s, Selection { ranges: vec![(3, 3)], anchor: Some(3), cursor: Some(3) });
        let s = s.click(Some(5), 10, Mode::Multiple, PLAIN);
        assert_eq!(s.ranges, [(5, 5)]);
        assert!(s.click(None, 10, Mode::Multiple, PLAIN).is_empty());
        assert_eq!(s.click(None, 10, Mode::Multiple, CMD), s, "with a modifier, nothing changes");
        assert!(s.click(Some(12), 10, Mode::Multiple, PLAIN).is_empty(), "a row past the end is no row");
    }

    #[test]
    fn shift_selects_from_the_anchor_and_command_adds_or_removes() {
        let s = Selection::default().click(Some(2), 20, Mode::Multiple, PLAIN);
        let s = s.click(Some(6), 20, Mode::Multiple, SHIFT);
        assert_eq!(s, Selection { ranges: vec![(2, 6)], anchor: Some(2), cursor: Some(6) });
        // Shift again from the same anchor, the other way: replaces the range.
        let s = s.click(Some(0), 20, Mode::Multiple, SHIFT);
        assert_eq!(s.ranges, [(0, 2)]);
        // Command adds a row, and a row next to a range joins it.
        let s = s.click(Some(9), 20, Mode::Multiple, CMD).click(Some(3), 20, Mode::Multiple, CMD);
        assert_eq!(s.ranges, [(0, 3), (9, 9)]);
        // Command on a selected row takes it out, splitting its range.
        let s = s.click(Some(1), 20, Mode::Multiple, CMD);
        assert_eq!(s.ranges, [(0, 0), (2, 3), (9, 9)]);
        assert_eq!(s.anchor, Some(1));
        // Command-Shift adds a range from the anchor.
        let s = s.click(Some(5), 20, Mode::Multiple, Click { extend: true, toggle: true });
        assert_eq!(s.ranges, [(0, 5), (9, 9)], "the new range joins the row before it");
    }

    #[test]
    fn a_single_selection_list_ignores_modifiers() {
        let s = Selection::default().click(Some(2), 9, Mode::Single, PLAIN);
        assert_eq!(s.click(None, 9, Mode::Single, PLAIN), s, "below the rows keeps the one chosen");
        assert_eq!(s.click(Some(5), 9, Mode::Single, SHIFT).ranges, [(5, 5)]);
        assert_eq!(s.click(Some(5), 9, Mode::Single, CMD).ranges, [(5, 5)]);
        assert_eq!(s.key(Nav::Down, 9, 4, Mode::Single, true).unwrap().ranges, [(3, 3)]);
    }

    #[test]
    fn keys_move_the_cursor_and_shift_extends_from_the_anchor() {
        let none = Selection::default();
        assert_eq!(none.key(Nav::Down, 10, 4, Mode::Multiple, false).unwrap().ranges, [(0, 0)]);
        assert_eq!(none.key(Nav::Up, 10, 4, Mode::Multiple, false).unwrap().ranges, [(9, 9)]);
        assert_eq!(none.key(Nav::Down, 0, 4, Mode::Multiple, false), None);
        let s = Selection::only(4);
        assert_eq!(s.key(Nav::Up, 10, 4, Mode::Multiple, false).unwrap().ranges, [(3, 3)]);
        assert_eq!(s.key(Nav::PageDown, 10, 4, Mode::Multiple, false).unwrap().ranges, [(8, 8)]);
        assert_eq!(s.key(Nav::PageDown, 10, 40, Mode::Multiple, false).unwrap().ranges, [(9, 9)]);
        assert_eq!(s.key(Nav::Home, 10, 4, Mode::Multiple, false).unwrap().ranges, [(0, 0)]);
        assert_eq!(Selection::only(0).key(Nav::Up, 10, 4, Mode::Multiple, false).unwrap().ranges, [(0, 0)]);
        let s = s.key(Nav::Down, 10, 4, Mode::Multiple, true).unwrap();
        let s = s.key(Nav::Down, 10, 4, Mode::Multiple, true).unwrap();
        assert_eq!(s, Selection { ranges: vec![(4, 6)], anchor: Some(4), cursor: Some(6) });
        let s = s.key(Nav::Home, 10, 4, Mode::Multiple, true).unwrap();
        assert_eq!(s.ranges, [(0, 4)], "past the anchor the range turns round");
    }

    #[test]
    fn select_all_is_one_range_and_ranges_round_trip_as_json() {
        let s = Selection::only(3).all(10_000);
        assert_eq!(s.ranges, [(0, 9999)]);
        assert_eq!(ranges_json(&s.ranges), json!([[0, 9999]]));
        assert_eq!(ranges_from(Some(&json!([[5, 2], [0, 0], [1, 1], "x", [8]]))), [(0, 5)]);
        assert_eq!(ranges_from(None), []);
        assert!(contains(&[(0, 0), (4, 7)], 5));
        assert!(!contains(&[(0, 0), (4, 7)], 3));
        assert!(!contains(&[], 0));
    }

    #[test]
    fn rows_past_a_shrunken_lists_end_drop_out() {
        let s = Selection { ranges: vec![(2, 3), (8, 12)], anchor: Some(12), cursor: Some(12) };
        let s = s.click(Some(5), 10, Mode::Multiple, CMD);
        assert_eq!(s.ranges, [(2, 3), (5, 5), (8, 9)]);
        let s = Selection { ranges: vec![], anchor: Some(50), cursor: Some(50) };
        assert_eq!(s.click(Some(3), 10, Mode::Multiple, SHIFT).ranges, [(3, 3)], "a lost anchor starts here");
    }
}
