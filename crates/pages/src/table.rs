//! A table over pages of paper: which of its rows and columns are on each.
//!
//! Pages go down the table, then across it. The rows and columns at its head are on every
//! page, unless they'd take up over half of one.

use std::ops::Range;

use protocol::print::{PrintCell, PrintDrawing, PrintTable};

use crate::{MAX_PAGES, PX};

/// The most cells, rows and columns taken.
pub const MAX_CELLS: usize = 300_000;
const MAX_ROWS: u32 = 1_000_000;
const MAX_COLUMNS: usize = 10_000;
/// The most drawings, and the most shapes and words in them all.
const MAX_DRAWINGS: usize = 1_000;
const MAX_MARKS: usize = 100_000;
/// The longest a shape's path data can be.
const MAX_PATH: usize = 1024 * 1024;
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

/// Where each of these starts, and the last ends, in the table's pixels.
fn ends(sizes: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut at = 0.0;
    std::iter::once(0.0)
        .chain(sizes.map(|w| {
            at += w;
            at
        }))
        .collect()
}

/// Where each column starts, and the last ends.
pub fn edges(t: &PrintTable) -> Vec<f32> {
    ends(t.columns.iter().copied())
}

/// Where each row starts, and the last ends. They're counted in the order of the rows, so
/// it's `t` as `check` has it.
pub fn tops(t: &PrintTable) -> Vec<f32> {
    let mut heights = vec![t.row_height; t.rows as usize];
    for r in &t.tall_rows {
        heights[r.row as usize] = r.height;
    }
    ends(heights.into_iter())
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
    let marks = t.drawings.iter().map(|d| d.shapes.len() + d.words.len()).sum::<usize>();
    if t.drawings.len() > MAX_DRAWINGS || marks > MAX_MARKS {
        return Err("there's too much drawn on it".into());
    }
    if t.rows > MAX_ROWS || t.columns.len() > MAX_COLUMNS || t.cells.len() > MAX_CELLS {
        return Err("it's too big a table".into());
    }
    if !t.columns.iter().all(|&w| length(w))
        || !length(t.row_height)
        || !length(t.text_size)
        || t.row_height < 1.0
        || !t.tall_rows.iter().all(|r| r.row < t.rows && length(r.height) && r.height >= 1.0)
        || !t.cells.iter().all(|c| there(c) && lines(c))
        || !t.drawings.iter().all(drawable)
    {
        return Err("its table makes no sense".into());
    }
    Ok(())
}

fn drawable(d: &PrintDrawing) -> bool {
    let near = |v: f32| v.is_finite() && v.abs() <= 1e7;
    let length = |v: f32| v.is_finite() && (0.0..=10_000.0).contains(&v);
    near(d.x)
        && near(d.y)
        && length(d.w)
        && length(d.h)
        && d.shapes.iter().all(|s| s.d.len() <= MAX_PATH && s.stroke.as_ref().is_none_or(|l| length(l.width)))
        && d.words.iter().all(|w| near(w.x) && near(w.y) && length(w.w) && length(w.size))
}

/// Split `t` for pages with `room` points across and down inside their margins.
pub fn split(t: &PrintTable, room: (f32, f32)) -> Result<Split, String> {
    check(t)?;
    let (edges, tops) = (edges(t), tops(t));
    let count = t.columns.len();
    let all = edges[count];
    let (width, height) = (room.0 / PX, room.1 / PX);
    // All of it on one page across if asked, and the widest column at least.
    let widest = t.columns.iter().fold(1.0_f32, |w, &c| w.max(c));
    let wants = if t.fit_width { all.max(1.0) } else { widest };
    let tallest = t.tall_rows.iter().fold(t.row_height, |h, r| h.max(r.height));
    let fit = (width / wants).min(height / tallest).min(1.0);
    let (wide, tall) = (width / fit + NEAR, height / fit + NEAR);
    let mut head_columns = (t.head_columns as usize).min(count);
    // What's repeated leaves room for any column beside it.
    if all > wide && (edges[head_columns] > wide * HEAD || edges[head_columns] + widest > wide) {
        head_columns = 0;
    }
    let mut head_rows = t.head_rows.min(t.rows);
    let head = tops[head_rows as usize];
    if tops[t.rows as usize] > tall && (head > tall * HEAD || head + tallest > tall) {
        head_rows = 0;
    }

    let sides: Vec<_> = t.drawings.iter().map(|d| (d.x, d.x + d.w)).collect();
    let ends: Vec<_> = t.drawings.iter().map(|d| (d.y, d.y + d.h)).collect();
    let across = runs(&edges, head_columns, wide, &sides)?;
    let down = runs(&tops, head_rows as usize, tall, &ends)?;
    if down.len().saturating_mul(across.len()) > MAX_PAGES {
        return Err(too_many());
    }
    let down = down.into_iter().map(|r| r.start as u32..r.end as u32).collect();
    Ok(Split { scale: fit * PX, head_rows, head_columns, across, down })
}

fn too_many() -> String {
    format!("it's over {MAX_PAGES} pages")
}

/// Those after the first `head` on each page, with `edges` where each starts: as many as fit
/// in `room` beside the head, and one at least. It ends before one of
/// `whole` it would cut, if that fits on the next and no more are cut there.
fn runs(edges: &[f32], head: usize, room: f32, whole: &[(f32, f32)]) -> Result<Vec<Range<usize>>, String> {
    let (count, most) = (edges.len() - 1, room - edges[head]);
    let mut out = Vec::new();
    let mut from = head;
    while from < count || out.is_empty() {
        let mut to = (from + 1).min(count);
        while to < count && edges[to + 1] - edges[from] <= most {
            to += 1;
        }
        if to < count {
            // Those on this page that'd fit on one.
            let here: Vec<_> = whole
                .iter()
                .filter(|d| d.0 < edges[to] && d.1 > edges[from])
                .map(|&(a, b)| (edges.partition_point(|&e| e <= a + NEAR).saturating_sub(1), a, b))
                .filter(|&(at, _, b)| b - edges[at] <= most)
                .collect();
            let cuts = |end: usize| {
                here.iter().filter(|d| d.1 < edges[end] - NEAR && d.2 > edges[end] + NEAR).count()
            };
            let ends = here.iter().map(|d| d.0).filter(|&at| at > from && at < to);
            to = ends.chain([to]).min_by_key(|&end| (cuts(end), to - end)).unwrap_or(to);
        }
        out.push(from..to);
        if out.len() > MAX_PAGES {
            return Err(too_many());
        }
        from = to;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use protocol::print::PrintRow;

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

    #[test]
    fn pages_end_before_a_drawing_not_in_it() {
        let drawing = |y, h| PrintDrawing { y, w: 50.0, h, ..Default::default() };
        let down = |drawings| {
            let t = PrintTable { drawings, head_rows: 1, ..table(&[90.0], 31) };
            split(&t, ROOM).unwrap().down
        };
        // 15 rows to a page, one of them the head.
        assert_eq!(down(vec![]), [1..15, 15..29, 29..31]);
        assert_eq!(down(vec![drawing(205.0, 200.0)]), [1..10, 10..24, 24..31]);
        // Another that's on the edge there takes it back further. Only one of them can be whole
        // on the next, so that has as much on it as it can.
        assert_eq!(down(vec![drawing(205.0, 200.0), drawing(130.0, 90.0)]), [1..6, 6..20, 20..31]);
        // One that doesn't fit on a page is split as it comes, and so is one at its top.
        assert_eq!(down(vec![drawing(205.0, 290.0)]), [1..15, 15..29, 29..31]);
        assert_eq!(down(vec![drawing(20.0, 285.0)]), [1..15, 15..29, 29..31]);
        for bad in [drawing(f32::NAN, 1.0), drawing(0.0, -1.0), drawing(1e9, 1.0)] {
            split(&PrintTable { drawings: vec![bad], ..table(&[90.0], 3) }, ROOM).unwrap_err();
        }
    }

    #[test]
    fn rows_of_other_heights_take_their_room() {
        let tall_rows = vec![PrintRow { row: 1, height: 200.0 }, PrintRow { row: 20, height: 290.0 }];
        let t = PrintTable { tall_rows, head_rows: 1, ..table(&[90.0], 22) };
        // 300 down: a head of 20 and 200, then 4 more; and 290 has no room for the head.
        let s = split(&t, ROOM).unwrap();
        assert_eq!((s.head_rows, s.scale), (0, PX));
        assert_eq!(s.down, [0..6, 6..20, 20..21, 21..22]);
        // One taller than a page makes it all smaller.
        let t = PrintTable { tall_rows: vec![PrintRow { row: 0, height: 600.0 }], ..table(&[90.0], 2) };
        assert_eq!(split(&t, ROOM).unwrap().scale, PX / 2.0);
        for (row, height) in [(22, 20.0), (0, 0.0), (0, f32::NAN)] {
            split(&PrintTable { tall_rows: vec![PrintRow { row, height }], ..t.clone() }, ROOM).unwrap_err();
        }
    }
}
