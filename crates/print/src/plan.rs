//! How a document goes on a printer's paper: which paper and resolution, grey or
//! colour, and each page's place on its sheet.
//!
//! A page that fits the paper is printed at its own size; a bigger one is shrunk to
//! fit inside the margins, never enlarged. A page lying the other way from the paper
//! is turned a quarter.

use pdf::Sheet;

use crate::printer::{Media, PWG_RASTER, Printer, SheetBack};
use crate::raster::Page;

/// The resolution used when the printer gives a choice: what laser printers draw at.
const DPI: u32 = 600;
/// How far from a paper's size a page may be and still count as that size, in
/// hundredths of a millimetre.
const SAME: u32 = 200;
/// Hundredths of a millimetre in an inch, and points.
const INCH: f64 = 2540.0;
const POINT: f64 = INCH / 72.0;

/// Which sides to print on, and how the sheet turns over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sides {
    #[default]
    One,
    LongEdge,
    ShortEdge,
}

impl Sides {
    /// IPP's word for it.
    pub fn keyword(self) -> &'static str {
        match self {
            Sides::One => "one-sided",
            Sides::LongEdge => "two-sided-long-edge",
            Sides::ShortEdge => "two-sided-short-edge",
        }
    }
}

/// What was asked for; what wasn't is chosen to suit the printer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wanted {
    pub media: Option<Media>,
    pub dpi: Option<u32>,
    pub sides: Sides,
    /// Colour, or not, instead of colour if the printer has it.
    pub color: Option<bool>,
    /// How many of it: 0 is one.
    pub copies: u32,
}

/// How a job will be printed.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub media: Media,
    pub dpi: u32,
    pub gray: bool,
    pub sides: Sides,
    pub copies: u32,
    sheet_back: SheetBack,
    margin: u32,
}

impl Plan {
    /// Plan a job for `printer` whose first page is `first` points (width, height).
    pub fn new(printer: &Printer, wanted: &Wanted, first: (f32, f32)) -> Result<Plan, String> {
        if !printer.formats.iter().any(|f| f == PWG_RASTER) {
            return Err(format!("{} doesn't take PWG raster, so it can't be printed to yet", printer.name));
        }
        let takes = |t: &str| printer.raster_types.iter().any(|r| r == t);
        let gray = match (wanted.color, takes("srgb_8"), takes("sgray_8")) {
            (Some(true), false, _) => return Err(format!("{} doesn't print in colour", printer.name)),
            (Some(false), _, true) | (_, false, true) => true,
            (_, true, _) => false,
            (_, false, false) => {
                return Err(format!("{} takes neither 8-bit grey nor RGB", printer.name));
            }
        };
        let dpi = match wanted.dpi {
            Some(d) if printer.dpi.contains(&d) => d,
            Some(d) => return Err(format!("{} prints at {:?} dpi, not {d}", printer.name, printer.dpi)),
            None => printer
                .dpi
                .iter()
                .copied()
                .min_by_key(|d| d.abs_diff(DPI))
                .ok_or(format!("{} doesn't say what resolution it takes", printer.name))?,
        };
        if wanted.sides != Sides::One && !printer.sides.iter().any(|s| s == wanted.sides.keyword()) {
            return Err(format!("{} doesn't print {}", printer.name, wanted.sides.keyword()));
        }
        let copies = wanted.copies.max(1);
        let most = if printer.job_attributes.iter().any(|a| a == "copies") { printer.copies } else { 1 };
        if copies > most {
            return Err(format!("{} makes at most {most} copies", printer.name));
        }
        let page = [f64::from(first.0) * POINT, f64::from(first.1) * POINT].map(|v| v as u32);
        let fits = |m: &&Media| {
            let near = |a: u32, b: u32| a.abs_diff(b) <= SAME;
            (near(m.width, page[0]) && near(m.height, page[1]))
                || (near(m.width, page[1]) && near(m.height, page[0]))
        };
        let media = wanted
            .media
            .clone()
            .or_else(|| printer.media_ready.iter().find(fits).cloned())
            .or_else(|| printer.media_default.clone())
            .or_else(|| printer.media_ready.first().cloned())
            .ok_or(format!("{} doesn't say what paper it has", printer.name))?;
        let (sides, sheet_back, margin) = (wanted.sides, printer.sheet_back, printer.margin);
        Ok(Plan { media, dpi, gray, sides, copies, sheet_back, margin })
    }

    /// The sheet's sides in pixels.
    fn pixels(&self) -> (u32, u32) {
        let px = |v: u32| (f64::from(v) * f64::from(self.dpi) / INCH) as u32;
        (px(self.media.width), px(self.media.height))
    }

    /// Where the job's page `n` (from 0), `size` points, goes.
    pub fn sheet(&self, n: u32, size: (f32, f32)) -> Sheet {
        let (width, height) = self.pixels();
        let (w, h) = (f64::from(size.0) * POINT, f64::from(size.1) * POINT);
        let (paper_w, paper_h) = (f64::from(self.media.width), f64::from(self.media.height));
        let turned = (w > h && paper_w < paper_h) || (w < h && paper_w > paper_h);
        let (w, h) = if turned { (h, w) } else { (w, h) };
        let same = f64::from(SAME);
        let (room_w, room_h) = if w <= paper_w + same && h <= paper_h + same {
            (paper_w, paper_h)
        } else {
            let inside = |v: f64| (v - 2.0 * f64::from(self.margin)).max(v / 2.0);
            (inside(paper_w), inside(paper_h))
        };
        let scale = (room_w / w).min(room_h / h).min(1.0);
        let side =
            |v: f64, most: u32| ((v * scale * f64::from(self.dpi) / INCH).round() as u32).clamp(1, most);
        let (page_width, page_height) = (side(w, width), side(h, height));
        let (mirror_x, mirror_y) = self.mirrors(n);
        Sheet {
            width,
            height,
            x: (width - page_width) / 2,
            y: (height - page_height) / 2,
            page_width,
            page_height,
            turned,
            mirror_x,
            mirror_y,
            gray: self.gray,
        }
    }

    /// How page `n` is mirrored: backs only, as the printer said (PWG 5102.4, the
    /// CrossFeedTransform and FeedTransform of each sheet back).
    fn mirrors(&self, n: u32) -> (bool, bool) {
        let tumble = self.sides == Sides::ShortEdge;
        if self.sides == Sides::One || n.is_multiple_of(2) {
            return (false, false);
        }
        match self.sheet_back {
            SheetBack::Normal => (false, false),
            SheetBack::Flipped => (tumble, !tumble),
            SheetBack::Rotated => (!tumble, !tumble),
            SheetBack::ManualTumble => (tumble, tumble),
        }
    }

    /// The raster header for `sheet`, one of `pages`.
    pub fn header(&self, sheet: &Sheet, pages: u32) -> Page {
        let points = |v: u32| (f64::from(v) / POINT).round() as u32;
        Page {
            width: sheet.width,
            height: sheet.height,
            dpi: self.dpi,
            gray: sheet.gray,
            media: self.media.name.clone(),
            points: (points(self.media.width), points(self.media.height)),
            duplex: self.sides != Sides::One,
            tumble: self.sides == Sides::ShortEdge,
            mirror_x: sheet.mirror_x,
            mirror_y: sheet.mirror_y,
            pages,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: (f32, f32) = (612.0, 792.0);

    fn printer() -> Printer {
        let strings = |s: &[&str]| s.iter().map(|s| s.to_string()).collect();
        Printer {
            name: "Test".into(),
            formats: strings(&["image/urf", PWG_RASTER]),
            raster_types: strings(&["sgray_8", "srgb_8"]),
            dpi: vec![300, 600, 1200],
            sheet_back: SheetBack::Rotated,
            media_default: Media::named("na_letter_8.5x11in"),
            media_ready: vec![Media::named("iso_a4_210x297mm").unwrap()],
            margin: 432,
            sides: strings(&["one-sided", "two-sided-long-edge", "two-sided-short-edge"]),
            ..Printer::default()
        }
    }

    fn plan(wanted: &Wanted) -> Plan {
        Plan::new(&printer(), wanted, LETTER).unwrap()
    }

    #[test]
    fn what_isnt_asked_for_suits_the_printer() {
        let p = plan(&Wanted::default());
        assert_eq!((p.dpi, p.gray, p.media.name.as_str()), (600, false, "na_letter_8.5x11in"));
        let a4 = Plan::new(&printer(), &Wanted::default(), (842.0, 595.0)).unwrap();
        assert_eq!(a4.media.name, "iso_a4_210x297mm", "paper that's loaded and fits, either way up");
        assert!(plan(&Wanted { color: Some(false), ..Wanted::default() }).gray);
        let mono = Printer { raster_types: vec!["sgray_8".into()], ..printer() };
        assert!(Plan::new(&mono, &Wanted::default(), LETTER).unwrap().gray);
    }

    #[test]
    fn what_a_printer_cant_do_is_refused() {
        let refused = |p: Printer, w: Wanted| Plan::new(&p, &w, LETTER).unwrap_err();
        let color = Wanted { color: Some(true), ..Wanted::default() };
        refused(Printer { raster_types: vec!["sgray_8".into()], ..printer() }, color);
        refused(printer(), Wanted { dpi: Some(720), ..Wanted::default() });
        let both = Wanted { sides: Sides::LongEdge, ..Wanted::default() };
        refused(Printer { sides: vec!["one-sided".into()], ..printer() }, both);
        refused(Printer { formats: vec!["application/pdf".into()], ..printer() }, Wanted::default());
        refused(Printer { raster_types: vec!["black_1".into()], ..printer() }, Wanted::default());
        refused(Printer { dpi: vec![], ..printer() }, Wanted::default());
    }

    #[test]
    fn a_page_the_papers_size_fills_it() {
        let s = plan(&Wanted::default()).sheet(0, LETTER);
        assert_eq!((s.width, s.height), (5100, 6600));
        assert_eq!((s.x, s.y, s.page_width, s.page_height, s.turned), (0, 0, 5100, 6600, false));
        let s = plan(&Wanted::default()).sheet(0, (792.0, 612.0));
        assert_eq!((s.x, s.y, s.page_width, s.page_height, s.turned), (0, 0, 5100, 6600, true));
    }

    #[test]
    fn a_small_page_keeps_its_size_and_a_big_one_is_shrunk_inside_the_margins() {
        let p = plan(&Wanted::default());
        let s = p.sheet(0, (288.0, 432.0)); // 4 × 6 inches
        assert_eq!((s.page_width, s.page_height), (2400, 3600));
        assert_eq!((s.x, s.y), (1350, 1500), "in the middle");
        let s = p.sheet(0, (1224.0, 1584.0)); // tabloid
        assert!(s.x >= 102 && s.y >= 102, "{s:?}: 4.32 mm is 102 pixels");
        assert!((f64::from(s.page_width) / f64::from(s.page_height) - 1224.0 / 1584.0).abs() < 0.001);
        // Any size at all stays on the sheet.
        for size in [(1.0, 1.0), (1.0e6, 1.0), (1.0, 1.0e6), (595.3, 841.9), (14400.0, 14400.0)] {
            let s = p.sheet(0, size);
            assert!(s.x + s.page_width <= s.width && s.y + s.page_height <= s.height, "{size:?}: {s:?}");
            assert!(s.page_width > 0 && s.page_height > 0);
        }
    }

    #[test]
    fn backs_are_sent_as_the_printer_asks() {
        let mirrors = |back, sides, n| {
            let p = Printer { sheet_back: back, ..printer() };
            let plan = Plan::new(&p, &Wanted { sides, ..Wanted::default() }, LETTER).unwrap();
            let s = plan.sheet(n, LETTER);
            (s.mirror_x, s.mirror_y)
        };
        use SheetBack::*;
        for (back, long, short) in [
            (Normal, (false, false), (false, false)),
            (Flipped, (false, true), (true, false)),
            (Rotated, (true, true), (false, false)),
            (ManualTumble, (false, false), (true, true)),
        ] {
            assert_eq!(mirrors(back, Sides::LongEdge, 1), long, "{back:?}");
            assert_eq!(mirrors(back, Sides::ShortEdge, 3), short, "{back:?}");
            assert_eq!(mirrors(back, Sides::LongEdge, 2), (false, false), "a front");
            assert_eq!(mirrors(back, Sides::One, 1), (false, false), "{back:?}, one-sided");
        }
    }
}
