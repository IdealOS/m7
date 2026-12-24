//! A page drawn for a printer: placed on a whole sheet of paper, turned and
//! mirrored as the printer needs, and read out a row at a time, so a sheet at
//! 600 dpi is held once and never copied.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::vello_cpu::Pixmap;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};

use crate::Document;
use crate::picture::{Fitted, Picture};

/// A sheet of paper in printer pixels, and where a page goes on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheet {
    pub width: u32,
    pub height: u32,
    /// The page's box on the sheet, as it lies there (after any turn).
    pub x: u32,
    pub y: u32,
    pub page_width: u32,
    pub page_height: u32,
    /// The page is turned a quarter clockwise to suit the paper.
    pub turned: bool,
    /// Send each row right to left, for the back of a sheet (see `print::plan`).
    pub mirror_x: bool,
    /// Send the rows bottom to top.
    pub mirror_y: bool,
    /// One grey byte a pixel instead of RGB.
    pub gray: bool,
}

impl Sheet {
    /// The bytes in one row.
    pub fn row_bytes(&self) -> usize {
        self.width as usize * if self.gray { 1 } else { 3 }
    }
}

/// A sheet with its page drawn.
pub struct DrawnSheet<'a> {
    sheet: Sheet,
    page: Drawn<'a>,
}

enum Drawn<'a> {
    Page(Pixmap),
    Picture(Fitted<'a>),
}

impl Drawn<'_> {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        match self {
            Drawn::Page(p) => {
                let at = (y as usize * usize::from(p.width()) + x as usize) * 4;
                let p = &p.data_as_u8_slice()[at..at + 3];
                [p[0], p[1], p[2]]
            }
            Drawn::Picture(p) => p.pixel(x, y),
        }
    }
}

impl Sheet {
    /// The page's box before any turn.
    fn page_box(&self) -> (u32, u32) {
        if self.turned { (self.page_height, self.page_width) } else { (self.page_width, self.page_height) }
    }
}

impl Picture {
    /// The picture on white for `sheet`. None if it has no room there.
    pub fn draw_sheet(&self, sheet: Sheet) -> Option<DrawnSheet<'_>> {
        let (w, h) = sheet.page_box();
        Some(DrawnSheet { sheet, page: Drawn::Picture(self.fitted(w, h)?) })
    }
}

impl Document {
    /// Page `index` drawn on white for `sheet`. None if the page has no size, or
    /// there's no such page.
    pub fn draw_sheet(&self, index: usize, sheet: Sheet) -> Option<DrawnSheet<'static>> {
        let page = self.pdf.pages().get(index)?;
        let (w, h) = page.render_dimensions();
        let (box_w, box_h) = sheet.page_box();
        if !(w > 0.0 && h > 0.0) || box_w == 0 || box_h == 0 {
            return None;
        }
        let scale = (box_w as f32 / w).min(box_h as f32 / h);
        let side = |v: u32| u16::try_from(v).ok();
        let settings = RenderSettings {
            x_scale: scale,
            y_scale: scale,
            width: Some(side(box_w)?),
            height: Some(side(box_h)?),
            bg_color: WHITE,
        };
        let page = hayro::render(page, &RenderCache::new(), &InterpreterSettings::default(), &settings);
        Some(DrawnSheet { sheet, page: Drawn::Page(page) })
    }
}

impl DrawnSheet<'_> {
    /// Give `each` every row of the sheet, in the order the printer wants them.
    pub fn rows<E>(&self, mut each: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        let s = &self.sheet;
        let bytes = if s.gray { 1 } else { 3 };
        let mut row = vec![255u8; s.row_bytes()];
        for n in 0..s.height {
            let y = if s.mirror_y { s.height - 1 - n } else { n };
            row.fill(255);
            if let Some(py) = y.checked_sub(s.y).filter(|&v| v < s.page_height) {
                // Never past the sheet's right edge, whatever the box says.
                let across = s.page_width.min(s.width.saturating_sub(s.x));
                for px in 0..across {
                    // A quarter turn clockwise: the sheet's top row is the page's left
                    // column, read from the bottom up.
                    let (from_x, from_y) = match s.turned {
                        true => (py, s.page_width - 1 - px),
                        false => (px, py),
                    };
                    let x = s.x + px;
                    let x = if s.mirror_x { s.width - 1 - x } else { x } as usize * bytes;
                    let p = self.page.pixel(from_x, from_y);
                    if s.gray {
                        row[x] = luma(p[0], p[1], p[2]);
                    } else {
                        row[x..x + 3].copy_from_slice(&p);
                    }
                }
            }
            each(&row)?;
        }
        Ok(())
    }
}

/// How light a colour is (Rec. 709's weights, in 256ths).
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u32::from(r) * 54 + u32::from(g) * 183 + u32::from(b) * 19) >> 8) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    fn sheet() -> Sheet {
        // Letter at 20 dpi, the page at its own size.
        Sheet {
            width: 170,
            height: 220,
            x: 0,
            y: 0,
            page_width: 170,
            page_height: 220,
            turned: false,
            mirror_x: false,
            mirror_y: false,
            gray: true,
        }
    }

    fn rows(page: usize, s: Sheet) -> Vec<Vec<u8>> {
        let doc = Document::open(sample::pdf(&sample::Spec::default())).unwrap();
        let mut out = Vec::new();
        doc.draw_sheet(page, s)
            .unwrap()
            .rows(|r| {
                out.push(r.to_vec());
                Ok::<(), ()>(())
            })
            .unwrap();
        out
    }

    /// The box around everything that isn't white: left, top, right, bottom.
    fn ink(rows: &[Vec<u8>]) -> (usize, usize, usize, usize) {
        let mut b = (usize::MAX, usize::MAX, 0, 0);
        for (y, r) in rows.iter().enumerate() {
            for (x, _) in r.iter().enumerate().filter(|(_, v)| **v < 200) {
                b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
            }
        }
        b
    }

    #[test]
    fn a_sheet_has_every_row_and_the_page_where_it_was_put() {
        let plain = rows(0, sheet());
        assert_eq!((plain.len(), plain[0].len()), (220, 170));
        let (left, top, right, _) = ink(&plain);
        assert!((19..=22).contains(&left), "text an inch in, at 20 dpi: {left}");
        assert!((14..=20).contains(&top), "and an inch down: {top}");
        assert!(right < 85);
        // In the middle of bigger paper.
        let moved = rows(0, Sheet { width: 200, height: 260, x: 15, y: 20, ..sheet() });
        assert_eq!((moved.len(), moved[0].len()), (260, 200));
        let m = ink(&moved);
        assert_eq!((m.0, m.1), (left + 15, top + 20));
    }

    #[test]
    fn mirrored_both_ways_is_turned_half_round() {
        let plain = rows(0, sheet());
        let back = rows(0, Sheet { mirror_x: true, mirror_y: true, ..sheet() });
        let turned: Vec<Vec<u8>> = plain.iter().rev().map(|r| r.iter().rev().copied().collect()).collect();
        assert_eq!(back, turned);
        let flipped = rows(0, Sheet { mirror_y: true, ..sheet() });
        assert_eq!(flipped, plain.iter().rev().cloned().collect::<Vec<_>>());
    }

    #[test]
    fn a_landscape_page_is_turned_clockwise_onto_upright_paper() {
        // The last sample page is 792 × 612, "Peppers" reading across it.
        let flat = rows(2, Sheet { width: 220, height: 170, page_width: 220, page_height: 170, ..sheet() });
        let turned = rows(2, Sheet { turned: true, ..sheet() });
        for (y, row) in turned.iter().enumerate() {
            for (x, v) in row.iter().enumerate() {
                assert_eq!(*v, flat[169 - x][y], "at {x}, {y}");
            }
        }
        assert_ne!(ink(&turned), (usize::MAX, usize::MAX, 0, 0), "something was drawn");
    }

    #[test]
    fn colour_is_three_bytes_and_white_stays_white() {
        let colour = rows(0, Sheet { gray: false, ..sheet() });
        assert_eq!(colour[0].len(), 510);
        assert!(colour[0].iter().all(|&v| v == 255));
        assert_eq!((luma(255, 255, 255), luma(0, 0, 0)), (255, 0));
        assert!(luma(0, 255, 0) > luma(255, 0, 0) && luma(255, 0, 0) > luma(0, 0, 255));
    }

    #[test]
    fn a_sheet_that_makes_no_sense_draws_nothing() {
        let doc = Document::open(sample::pdf(&sample::Spec::default())).unwrap();
        assert!(doc.draw_sheet(9, sheet()).is_none(), "no such page");
        assert!(doc.draw_sheet(0, Sheet { page_width: 0, ..sheet() }).is_none());
        assert!(doc.draw_sheet(0, Sheet { page_width: 70_000, ..sheet() }).is_none());
    }
}
