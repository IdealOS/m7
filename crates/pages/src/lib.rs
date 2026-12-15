//! An app's page as a PDF, to print.
//!
//! What an app shows as an HTML tree (an email, a Markdown preview) or plain text is
//! laid out by the same engine and fonts as on screen ([`text`]), as wide as the paper
//! inside its margins, split where nothing is cut through ([`breaks`]), and written
//! as a PDF whose text is text ([`draw`]).
//!
//! The tree and its pictures are whatever an email said, so this runs in a sandboxed
//! `page-worker` ([`worker`]); the PDF it makes is drawn by a `pdf-worker`, as any is.

pub mod breaks;
mod draw;
mod text;
pub mod worker;

use std::collections::BTreeMap;

use cosmic_text::FontSystem;
use protocol::print::{PageFont, PrintPage};
use simplehtml::layout::{Intrinsics, Layout, fitting_width, layout_in_view};
use simplehtml::{Doc, Image, ImageSrc, Kind, Limits, NodeId};

/// Points in a CSS pixel: 96 to the inch.
pub const PX: f32 = 0.75;
/// The margins round what's printed, in points: three quarters of an inch.
pub const MARGIN: f32 = 54.0;
/// The most pages made.
pub const MAX_PAGES: usize = 1000;
/// The space between the heading and what's under it, in points.
const UNDER_HEADING: f32 = 12.0;

/// The size of the paper, in points.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
}

impl Paper {
    pub const LETTER: Paper = Paper { width: 612.0, height: 792.0 };

    /// What's inside the margins.
    fn room(&self) -> (f32, f32) {
        (self.width - 2.0 * MARGIN, self.height - 2.0 * MARGIN)
    }
}

/// A page as a PDF, and how many pages it came to.
#[derive(Debug)]
pub struct Made {
    pub pdf: Vec<u8>,
    pub pages: u32,
}

/// A layout, and where it goes: its own pixels, `scale` points each, from `top`
/// points down what's printed, as if that were one long page.
struct Part {
    doc: Doc,
    layout: Layout,
    scale: f32,
    top: f32,
}

/// The pictures' files, by the name the tree gives them, in lower case.
pub type Pictures = BTreeMap<String, Vec<u8>>;

/// Make `page`'s PDF for `paper`. What it names in `images` is ignored: `pictures` are
/// those files.
pub fn make(
    page: PrintPage,
    pictures: &Pictures,
    paper: Paper,
    fonts: &mut FontSystem,
) -> Result<Made, String> {
    let (width, height) = paper.room();
    if !(width >= 72.0 && height >= 72.0 && width < 14_400.0 && height < 14_400.0) {
        return Err("the paper is too small or too big".into());
    }
    let mut measure = text::Measurer::new(fonts);
    let mut parts = Vec::new();
    let mut top = 0.0;
    let heading = heading(&page);
    let body = body(page.html, page.text.as_deref(), page.first_party, page.font)?;
    for doc in heading.into_iter().chain([body]) {
        if !parts.is_empty() {
            top += UNDER_HEADING;
        }
        let part = lay_out(doc, width, top, pictures, &mut measure)?;
        top += part.layout.height * part.scale;
        parts.push(part);
    }
    let tops = breaks::pages(&parts_marks(&parts, height), height, MAX_PAGES)?;
    let pages = tops.len() as u32;
    let pdf = draw::draw(&parts, &tops, paper, &page.title, pictures, measure)?;
    Ok(Made { pdf, pages })
}

/// Lay `doc` out to fit `width` points, smaller if it can't be that narrow.
fn lay_out(
    doc: Doc,
    width: f32,
    top: f32,
    pictures: &Pictures,
    measure: &mut text::Measurer,
) -> Result<Part, String> {
    let view = width / PX;
    let sizes = |node: NodeId| {
        let (w, h) = pdf::picture::size(pictures.get(&picture(&doc, node)?)?)?;
        Some((w as f32, h as f32))
    };
    let mut kept = Intrinsics::default();
    let at = fitting_width(&doc, view, measure, &sizes, &mut kept);
    let layout = layout_in_view(&doc, at, view, measure, &sizes, &mut kept);
    if layout.truncated {
        return Err("it's too complicated to print".into());
    }
    Ok(Part { scale: width / at, layout, doc, top })
}

/// What picture `node` shows, as the app's `images` names it.
fn picture(doc: &Doc, node: NodeId) -> Option<String> {
    match &doc.nodes.get(node as usize)?.kind {
        Kind::Image(Image {
            src: ImageSrc::Cid(c) | ImageSrc::Relative(c) | ImageSrc::Remote(c), ..
        }) => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// The title and lines above the page, if it has any.
fn heading(page: &PrintPage) -> Option<Doc> {
    let lines: String = page
        .heading
        .as_ref()?
        .iter()
        .map(|l| format!("<div><b>{}</b> {}</div>", escape(&l.label), escape(&l.text)))
        .collect();
    let title = escape(&page.title);
    let html = format!(
        "<body style='margin:0;font:12px/1.5 sans-serif;color:#222'>\
         <div style='border-bottom:1px solid #999;padding-bottom:12px'>\
         <h1 style='font-size:20px;line-height:1.3;margin:0 0 8px;color:#000'>{title}</h1>{lines}</div></body>"
    );
    Some(simplehtml::normalize_first_party(&html))
}

/// What's printed: a tree, checked as one from another process is, or plain text.
fn body(
    html: Option<serde_json::Value>,
    text: Option<&str>,
    first_party: bool,
    font: PageFont,
) -> Result<Doc, String> {
    let doc = match (html, text) {
        (Some(tree), None) => {
            let mut doc: Doc = serde_json::from_value(tree).map_err(|e| format!("its HTML tree: {e}"))?;
            if doc.version != simplehtml::VERSION {
                return Err(format!("its HTML tree is version {}, not {}", doc.version, simplehtml::VERSION));
            }
            if !first_party {
                doc.demote();
            }
            doc.validate(&Limits::of(doc.profile)).map_err(|e| format!("its HTML tree: {e}"))?;
            doc
        }
        (None, Some(text)) => {
            let font = match font {
                PageFont::Sans => "sans-serif",
                PageFont::Serif => "serif",
                PageFont::Mono => "monospace",
            };
            let size = if font == "monospace" { 13 } else { 15 };
            let doc = simplehtml::normalize_first_party(&format!(
                "<body style='margin:0;font:{size}px/1.45 {font}'>\
                 <div style='white-space:pre-wrap;overflow-wrap:anywhere'>{}</div></body>",
                escape(text)
            ));
            if doc.truncated {
                return Err("it's too long to print".into());
            }
            doc
        }
        _ => return Err("a page to print is html or text".into()),
    };
    Ok(doc)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// What's drawn and what mustn't be cut, in points down the long page.
fn parts_marks(parts: &[Part], page: f32) -> breaks::Marks {
    let mut marks = breaks::Marks::default();
    for p in parts {
        marks.add(&p.doc, &p.layout, page / p.scale, |y| p.top + y * p.scale);
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::print::PageLine;

    fn made(page: PrintPage, pictures: &Pictures) -> (u32, pdf::Document) {
        let made = make(page, pictures, Paper::LETTER, &mut osfonts::ui_only()).unwrap();
        let doc = pdf::Document::open(made.pdf).unwrap();
        assert_eq!(doc.page_count() as u32, made.pages);
        (made.pages, doc)
    }

    fn html(html: &str) -> PrintPage {
        let tree = serde_json::to_value(simplehtml::normalize(html)).unwrap();
        PrintPage { title: "Test".into(), html: Some(tree), ..PrintPage::default() }
    }

    #[test]
    fn a_long_page_keeps_every_line_once_and_in_order() {
        let lines: String =
            (1..=200).map(|n| format!("<p>Paragraph number {n} of the letter.</p>")).collect();
        let (pages, doc) = made(html(&lines), &Pictures::new());
        assert!((6..=14).contains(&pages), "{pages}");
        let text: String = (0..pages as usize).map(|i| doc.page_text(i).unwrap() + "\n").collect();
        let mut at = 0;
        for n in 1..=200 {
            let line = format!("number {n} of");
            assert_eq!(text.matches(&line).count(), 1, "{line}");
            let found = text.find(&line).unwrap();
            assert!(found >= at, "{line} in its place");
            at = found;
        }
        assert!(text.contains(&format!("2 of {pages}")), "pages are numbered");
        assert_eq!(doc.page_size(0), Some((612.0, 792.0)));
    }

    #[test]
    fn a_heading_goes_above_what_an_app_prints() {
        let line = |l: &str, t: &str| PageLine { label: l.into(), text: t.into() };
        let page = PrintPage {
            title: "Lunch <soon>".into(),
            heading: Some(vec![line("From:", "Ann & Bo <ann@example.com>"), line("Date:", "Tuesday")]),
            text: Some("See you at noon.\n\n    Indented.".into()),
            ..PrintPage::default()
        };
        let (pages, doc) = made(page, &Pictures::new());
        assert_eq!(pages, 1);
        let text = doc.page_text(0).unwrap();
        let at = |t: &str| text.find(t).unwrap_or_else(|| panic!("{t} in {text}"));
        assert!(
            at("Lunch <soon>") < at("Ann & Bo <ann@example.com>") && at("Tuesday") < at("See you at noon.")
        );
        assert!(!text.contains("1 of 1"), "one page needs no number");
    }

    #[test]
    fn pictures_are_drawn_and_missing_ones_are_boxes() {
        let mut jpeg = Vec::new();
        let red: Vec<u8> = [200, 0, 0].repeat(80 * 40);
        jpeg_encoder::Encoder::new(&mut jpeg, 90).encode(&red, 80, 40, jpeg_encoder::ColorType::Rgb).unwrap();
        let page = || html("<body style='margin:0'><img src='cid:A@b' width=400 height=200></body>");
        // The middle of the picture, at 72 dpi: 54 + 150, 54 + 75.
        let middle = |pictures: &Pictures| {
            let (w, _, rgba) = made(page(), pictures).1.render(0, 612, 792).unwrap();
            let at = ((129 * w + 204) * 4) as usize;
            [rgba[at], rgba[at + 1], rgba[at + 2]]
        };
        let [r, g, b] = middle(&Pictures::from([("a@b".into(), jpeg)]));
        assert!(r > 180 && g < 30 && b < 30, "{r} {g} {b}");
        let [r, g, b] = middle(&Pictures::new());
        assert!(r == g && g == b && r > 200, "{r} {g} {b}");
        middle(&Pictures::from([("a@b".into(), b"not a picture".to_vec())]));
    }

    #[test]
    fn a_page_wider_than_the_paper_is_made_smaller() {
        let (_, doc) =
            made(html("<table width=1400><tr><td>Left<td align=right>Right</table>"), &Pictures::new());
        let lines = doc.page_lines(0).unwrap();
        assert!(lines.iter().any(|l| l.text.contains("Right")), "{lines:?}");
        let (w, h, rgba) = doc.render(0, 612, 792).unwrap();
        let ink_in_margin = (0..h).any(|y| (w - 50..w).any(|x| rgba[((y * w + x) * 4) as usize] < 200));
        assert!(!ink_in_margin);
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let no = |page| make(page, &Pictures::new(), Paper::LETTER, &mut osfonts::ui_only()).unwrap_err();
        no(PrintPage::default());
        no(PrintPage { text: Some("a".into()), ..html("b") });
        no(PrintPage { html: Some(serde_json::json!({"nodes": 3})), ..PrintPage::default() });
        no(PrintPage { text: Some("a\n".repeat(60_000)), ..PrintPage::default() });
    }
}
