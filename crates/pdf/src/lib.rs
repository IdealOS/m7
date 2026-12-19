//! Reading PDFs with [hayro](https://github.com/LaurenzV/hayro), a renderer in pure
//! Rust: what a PDF says about itself, its outline, each page's text with where it
//! sits, and a page drawn as pixels.
//!
//! Everything here reads untrusted bytes, so it runs only in a sandboxed process
//! (`import-reader` now, pdfd's workers later) with a memory cap set on that
//! process. hayro has no allocation limit of its own, and Rust aborts when an
//! allocation fails: in Spike H a 983-byte file asked for 1.3 GB. The process's cap
//! is what turns that into one failed file (see `docs/spikes.md`, Spike H).

mod outline;
pub mod picture;
mod sheet;
mod strings;
mod text;

#[doc(hidden)]
pub mod sample;

use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};

pub use outline::OutlineItem;
pub use sheet::{DrawnSheet, Sheet};
pub use text::Line;

/// Why a PDF couldn't be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// It's encrypted, and opening it needs a password (or an encryption hayro
    /// doesn't know).
    Locked,
    /// It isn't a PDF hayro can read.
    Invalid,
}

/// What a PDF's information dictionary says. Text is decoded and trimmed;
/// empty fields are `None`. Dates are milliseconds since the Unix epoch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub created: Option<i64>,
    pub modified: Option<i64>,
}

/// An open PDF.
pub struct Document {
    pdf: Pdf,
}

impl Document {
    /// Open the PDF in `bytes`. An encrypted one opens if it needs no password.
    pub fn open(bytes: Vec<u8>) -> Result<Document, OpenError> {
        use hayro::hayro_syntax::DecryptionError as D;
        match Pdf::new(Arc::new(bytes)) {
            Ok(pdf) => Ok(Document { pdf }),
            Err(LoadPdfError::Decryption(D::PasswordProtected | D::UnsupportedAlgorithm)) => {
                Err(OpenError::Locked)
            }
            Err(_) => Err(OpenError::Invalid),
        }
    }

    /// What the PDF says about itself.
    pub fn info(&self) -> Info {
        let m = self.pdf.metadata();
        let text = |b: &Option<Vec<u8>>| b.as_deref().and_then(strings::field);
        Info {
            title: text(&m.title),
            author: text(&m.author),
            subject: text(&m.subject),
            keywords: text(&m.keywords),
            created: m.creation_date.as_ref().and_then(strings::date_ms),
            modified: m.modification_date.as_ref().and_then(strings::date_ms),
        }
    }

    pub fn page_count(&self) -> usize {
        self.pdf.pages().len()
    }

    /// Page `index`'s width and height in points as it's shown: its crop box,
    /// turned by its rotation.
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        Some(self.pdf.pages().get(index)?.render_dimensions())
    }

    /// The outline (table of contents), in order, at most `max` entries and
    /// [`outline::MAX_DEPTH`] levels deep.
    pub fn outline(&self, max: usize) -> Vec<OutlineItem> {
        outline::read(&self.pdf, max)
    }

    /// Page `index`'s text as lines, in the order the page draws them, with boxes
    /// in points from the page's top left.
    pub fn page_lines(&self, index: usize) -> Option<Vec<Line>> {
        text::page_lines(&self.pdf, index)
    }

    /// Whether page `index` is turned (`/Rotate`), so its text's boxes, which
    /// are in the page's own space, aren't where it's shown.
    pub fn page_turned(&self, index: usize) -> bool {
        self.pdf
            .pages()
            .get(index)
            .is_some_and(|p| !matches!(p.rotation(), hayro::hayro_syntax::page::Rotation::None))
    }

    /// Page `index`'s text, a line to a line.
    pub fn page_text(&self, index: usize) -> Option<String> {
        let lines = self.page_lines(index)?;
        Some(lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"))
    }

    /// Page `index` drawn on white, fitted inside `max_width` × `max_height` pixels:
    /// (width, height, RGBA).
    pub fn render(&self, index: usize, max_width: u32, max_height: u32) -> Option<(u32, u32, Vec<u8>)> {
        let page = self.pdf.pages().get(index)?;
        let (w, h) = page.render_dimensions();
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let scale = (max_width as f32 / w).min(max_height as f32 / h);
        let settings =
            RenderSettings { x_scale: scale, y_scale: scale, bg_color: WHITE, ..Default::default() };
        let pixmap = hayro::render(page, &RenderCache::new(), &InterpreterSettings::default(), &settings);
        let (pw, ph) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
        Some((pw, ph, pixmap.data_as_u8_slice().to_vec()))
    }

    /// Page `index` as a PNG `height` pixels tall (at most twice as wide, for odd
    /// shapes): a thumbnail.
    pub fn thumbnail_png(&self, index: usize, height: u32) -> Option<Vec<u8>> {
        let (w, h, rgba) = self.render(index, height.saturating_mul(2), height)?;
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().ok()?.write_image_data(&rgba).ok()?;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_says_what_it_is_and_what_it_says() {
        let doc = Document::open(sample::pdf(&sample::Spec::default())).unwrap();
        let info = doc.info();
        assert_eq!(info.title.as_deref(), Some("Garden Notes — Spring"), "UTF-16 in the info dictionary");
        assert_eq!(info.author.as_deref(), Some("Ann Gärtner"), "PDFDocEncoding");
        assert_eq!(info.created, Some(1_709_294_400_000), "2024-03-01 12:00 UTC, written as 13:00+01'00");
        assert_eq!(info.subject, None, "an empty field is no field");
        assert_eq!(doc.page_count(), 3);
        assert_eq!(doc.page_size(0), Some((612.0, 792.0)));
        assert_eq!(doc.page_size(2), Some((792.0, 612.0)), "the last page is turned");
        assert_eq!(doc.page_size(3), None);

        assert_eq!(doc.page_text(0).as_deref(), Some("Beans and peas\nSow in March"));
        assert_eq!(doc.page_text(1).as_deref(), Some("Tomatoes"));
        // Read in the page's own space, a page turned for landscape is still a line,
        // not a letter to a line.
        assert_eq!(doc.page_text(2).as_deref(), Some("Peppers"));
        let lines = doc.page_lines(0).unwrap();
        assert!(lines[0].y0 < lines[1].y0, "top to bottom: {:?}", (lines[0].y0, lines[1].y0));
        assert!((lines[0].x0 - 72.0).abs() < 1.0, "boxes are in points: {}", lines[0].x0);
        for l in &lines {
            assert_eq!(l.xs.len(), l.text.chars().count(), "a start for each character of {:?}", l.text);
            assert!(l.xs.windows(2).all(|w| w[0] < w[1]), "left to right: {:?}", l.xs);
            assert!((l.xs[0] - l.x0).abs() < 0.01 && *l.xs.last().unwrap() < l.x1);
        }
        assert!(!doc.page_turned(0));
        assert!(doc.page_turned(2), "the last page is turned");

        let outline = doc.outline(100);
        let got: Vec<(&str, Option<u32>, u32)> =
            outline.iter().map(|o| (o.title.as_str(), o.page, o.depth)).collect();
        assert_eq!(
            got,
            [("Spring", Some(1), 0), ("Tomatoes", Some(2), 1), ("By name", Some(3), 1), ("Nowhere", None, 0)]
        );
        assert_eq!(doc.outline(2).len(), 2, "capped");
    }

    #[test]
    fn an_outline_that_loops_is_read_once() {
        let looped = sample::pdf(&sample::Spec { looped_outline: true, ..sample::Spec::default() });
        let doc = Document::open(looped).unwrap();
        let titles: Vec<String> = doc.outline(1000).into_iter().map(|o| o.title).collect();
        assert_eq!(titles, ["Spring", "Tomatoes", "By name", "Nowhere"]);
    }

    #[test]
    fn a_thumbnail_is_a_png_of_the_page() {
        let doc = Document::open(sample::pdf(&sample::Spec::default())).unwrap();
        let png = doc.thumbnail_png(0, 256).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let reader = decoder.read_info().unwrap();
        let info = reader.info();
        assert_eq!(info.height, 256);
        assert_eq!(info.width, 197, "612 × 792 points at 256 tall, rounded down");
        let wide = doc.thumbnail_png(2, 100).unwrap();
        let info = png::Decoder::new(std::io::Cursor::new(wide)).read_info().unwrap().info().clone();
        assert_eq!((info.width, info.height), (129, 100), "a turned page is wider than tall");
    }

    #[test]
    fn locked_and_broken_pdfs_are_told_apart() {
        let locked = sample::pdf(&sample::Spec { encrypted: true, ..sample::Spec::default() });
        assert_eq!(Document::open(locked).err(), Some(OpenError::Locked));
        assert_eq!(Document::open(b"%PDF-1.7\nnot really".to_vec()).err(), Some(OpenError::Invalid));
        assert_eq!(Document::open(Vec::new()).err(), Some(OpenError::Invalid));
    }
}
