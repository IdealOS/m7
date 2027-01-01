//! A table over pages of paper: which of its rows and columns are on each.
//!
//! Pages go down the table, then across it. The rows and columns at its head are on every
//! page, unless they'd take up over half of one.

use std::ops::Range;

use protocol::print::{PrintCell, PrintTable};

use crate::{MAX_PAGES, PX};

/// The most cells, rows and columns taken.
pub const MAX_CELLS: usize = 300_000;
const MAX_ROWS: u32 = 1_000_000;
const MAX_COLUMNS: usize = 10_000;
/// How much of a page the head may take.
const HEAD: f32 = 0.5;
/// Rounding.
const NEAR: f32 = 0.01;

/// How a table is split.
#[derive(Debug, PartialEq)]
pub struct Split {
    /// Points in each of its pixels.
    pub scale: f32,
    pub head_rows: u32,
    pub head_columns: usize,
    /// The columns after the head's that are on each page across.
    pub across: Vec<Range<usize>>,
    /// The rows after the head's that are on each page down.
    pub down: Vec<Range<u32>>,
}

impl Split {
    /// Each page's rows and columns.
    pub fn pages(&self) -> impl Iterator<Item = (Range<u32>, Range<usize>)> {
        self.across.iter().flat_map(|c| self.down.iter().map(move |r| (r.clone(), c.clone())))
    }
}

/// Where each column starts, and the last ends, in the table's pixels.
pub fn edges(t: &PrintTable) -> Vec<f32> {
    let mut at = 0.0;
    std::iter::once(0.0)
        .chain(t.columns.iter().map(|w| {
            at += w;
            at
        }))
        .collect()
}

/// Whether what an app says makes a table.
fn check(t: &PrintTable) -> Result<(), String> {
    let length = |v: f32| v.is_finite() && (0.0..=10_000.0).contains(&v);
    let lines = |c: &PrintCell| {
        let Some(b) = &c.borders else { return true };
        [&b.top, &b.right, &b.bottom, &b.left].into_iter().flatten().all(|l| length(l.width))
    };
    let there = |c: &PrintCell| c.row < t.rows && (c.column as usize) < t.columns.len();
    if t.rows == 0 || t.columns.is_empty() {
        return Err("there's nothing in it".into());
    }
    if t.rows > MAX_ROWS || t.columns.len() > MAX_COLUMNS || t.cells.len() > MAX_CELLS {
        return Err("it's too big a table".into());
    }
    if !t.columns.iter().all(|&w| length(w))
        || !length(t.row_height)
        || !length(t.text_size)
        || t.row_height < 1.0
        || !t.cells.iter().all(|c| there(c) && lines(c))
    {
        return Err("its table makes no sense".into());
    }
    Ok(())
}

/// Split `t` for pages with `room` points across and down inside their margins.
pub fn split(t: &PrintTable, room: (f32, f32)) -> Result<Split, String> {
    check(t)?;
    let edges = edges(t);
    let count = t.columns.len();
    let all = edges[count];
    let (width, height) = (room.0 / PX, room.1 / PX);
    // All of it on one page across if asked, and the widest column at least.
    let widest = t.columns.iter().fold(1.0_f32, |w, &c| w.max(c));
    let wants = if t.fit_width { all.max(1.0) } else { widest };
    let fit = (width / wants).min(height / t.row_height).min(1.0);
    let (wide, tall) = (width / fit + NEAR, height / fit + NEAR);
    let mut head_columns = (t.head_columns as usize).min(count);
    // What's repeated leaves room for any column beside it.
    if all > wide && (edges[head_columns] > wide * HEAD || edges[head_columns] + widest > wide) {
        head_columns = 0;
    }
    let mut head_rows = t.head_rows.min(t.rows);
    if head_rows as f32 * t.row_height > tall * HEAD && t.rows as f32 * t.row_height > tall {
        head_rows = 0;
    }

    let mut across = Vec::new();
    let mut from = head_columns;
    while from < count || across.is_empty() {
        let most = wide - edges[head_columns];
        let mut to = (from + 1).min(count);
        while to < count && edges[to + 1] - edges[from] <= most {
            to += 1;
        }
        across.push(from..to);
        from = to;
    }
    let each = ((tall / t.row_height).floor() as u32).saturating_sub(head_rows).max(1);
    let pages = (t.rows - head_rows).div_ceil(each).max(1) as usize;
    if pages.saturating_mul(across.len()) > MAX_PAGES {
        return Err(format!("it's over {MAX_PAGES} pages"));
    }
    let down =
        (0..pages as u32).map(|n| head_rows + n * each..(head_rows + (n + 1) * each).min(t.rows)).collect();
    Ok(Split { scale: fit * PX, head_rows, head_columns, across, down })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(columns: &[f32], rows: u32) -> PrintTable {
        PrintTable {
            columns: columns.to_vec(),
            rows,
            row_height: 20.0,
            text_size: 13.0,
            ..Default::default()
        }
    }
    /// 400 by 300 of the table's pixels.
    const ROOM: (f32, f32) = (300.0, 225.0);

    #[test]
    fn rows_and_columns_are_on_one_page_each_after_the_head() {
        for (head_rows, head_columns) in [(0, 0), (1, 1), (3, 2)] {
            for rows in [1, 3, 14, 15, 16, 100] {
                let t = PrintTable { head_rows, head_columns, ..table(&[90.0; 11], rows) };
                let s = split(&t, ROOM).unwrap();
                assert_eq!((s.head_rows, s.head_columns), (head_rows.min(rows), head_columns as usize));
                let rows_on: Vec<u32> = s.down.iter().cloned().flatten().collect();
                assert_eq!(rows_on, (s.head_rows..rows).collect::<Vec<_>>());
                let columns_on: Vec<usize> = s.across.iter().cloned().flatten().collect();
                assert_eq!(columns_on, (s.head_columns..11).collect::<Vec<_>>());
                for (r, c) in s.pages() {
                    assert!((r.len() as u32 + s.head_rows) * 20 <= 300);
                    assert!((c.len() + s.head_columns) * 90 <= 400);
                }
                assert_eq!(s.scale, PX);
            }
        }
    }

    #[test]
    fn it_fits_the_width_if_asked_and_never_gets_bigger() {
        let wide = PrintTable { fit_width: true, ..table(&[100.0; 8], 40) };
        let s = split(&wide, ROOM).unwrap();
        assert_eq!((s.across.len(), s.scale), (1, PX / 2.0));
        assert_eq!(s.down[0], 0..30, "twice as many rows, half as tall");
        let small = PrintTable { fit_width: true, ..table(&[100.0], 2) };
        assert_eq!(split(&small, ROOM).unwrap().scale, PX);
    }

    #[test]
    fn a_column_wider_than_the_page_makes_it_smaller() {
        let s = split(&table(&[50.0, 800.0, 50.0], 1), ROOM).unwrap();
        assert_eq!(s.scale, PX / 2.0);
        assert_eq!(s.across, [0..1, 1..2, 2..3]);
    }

    #[test]
    fn a_head_that_takes_most_of_a_page_isnt_repeated() {
        let t = PrintTable { head_rows: 10, head_columns: 3, ..table(&[90.0; 11], 40) };
        let s = split(&t, ROOM).unwrap();
        assert_eq!((s.head_rows, s.head_columns), (0, 0));
        // It's no trouble when there's only the one page.
        let t = PrintTable { head_rows: 10, head_columns: 3, ..table(&[90.0; 4], 12) };
        let s = split(&t, ROOM).unwrap();
        assert_eq!((s.head_rows, s.head_columns, s.pages().count()), (10, 3, 1));
    }

    #[test]
    fn what_makes_no_table_is_refused() {
        let no = |t: PrintTable| split(&t, ROOM).unwrap_err();
        no(table(&[], 1));
        no(table(&[10.0], 0));
        no(table(&[f32::NAN], 1));
        no(table(&[-5.0], 1));
        no(PrintTable { row_height: 0.0, ..table(&[10.0], 1) });
        no(PrintTable { text_size: f32::INFINITY, ..table(&[10.0], 1) });
        no(PrintTable { cells: vec![PrintCell { column: 1, ..Default::default() }], ..table(&[10.0], 1) });
        no(PrintTable { cells: vec![PrintCell { row: 1, ..Default::default() }], ..table(&[10.0], 1) });
        no(table(&[10.0], MAX_ROWS));
    }
}
