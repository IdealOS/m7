//! The pages, written as a PDF.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use cosmic_text::{CacheKeyFlags, fontdb};
use krilla::Document;
use krilla::action::LinkAction;
use krilla::annotation::{LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, LineCap, LineJoin, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph, Tag};
use protocol::print::{PrintAlign, PrintCell, PrintDrawing, PrintLine, PrintTable, PrintWords};
use rustc_hash::FxHashSet;
use simplehtml::layout::{self as hl, Corners, Measure, Paint};
use simplehtml::style::{BorderStyle, Family};
use simplehtml::{NodeId, Rgba};

use crate::breaks::Span;
use crate::links::{MAX_LINKS, shared};
use crate::table::{Split, edges, tops};
use crate::text::Measurer;
use crate::{MARGIN, Paper, Part, Pictures, picture};

/// The most pixels an inch a picture is kept at: what its detail is worth on paper.
const DPI: f32 = 200.0;
/// The most copies of a background picture drawn on one page.
const MAX_COPIES: usize = 2_000;
/// A picture that isn't there, as on screen: a faint box.
const NO_PICTURE: Rgba = Rgba([128, 128, 128, 24]);
const NO_PICTURE_EDGE: Rgba = Rgba([128, 128, 128, 64]);
/// How far what's on a page may reach past its top and bottom, in points.
const OVER: f32 = 3.0;
/// The page numbers' grey, and size in points.
const NUMBER: Rgba = Rgba([110, 110, 110, 255]);
const NUMBER_SIZE: f32 = 8.0;

type FontKey = (fontdb::ID, u16);

struct Drawer<'a> {
    measure: Measurer<'a>,
    pictures: &'a Pictures,
    fonts: HashMap<FontKey, Option<Font>>,
    /// Pictures read, by name and the size they're kept at.
    images: HashMap<(String, u32, u32), Option<Image>>,
}

/// Draw `parts`, split at `tops`, on `paper`.
pub fn draw(
    parts: &[Part],
    tops: &[Span],
    paper: Paper,
    title: &str,
    pictures: &Pictures,
    measure: Measurer,
) -> Result<Vec<u8>, String> {
    let mut d = Drawer { measure, pictures, fonts: HashMap::new(), images: HashMap::new() };
    let mut out = Document::new();
    out.set_metadata(Metadata::new().title(title.to_owned()));
    let (width, _) = paper.room();
    let mut room = MAX_LINKS;
    for (n, &(top, bottom)) in tops.iter().enumerate() {
        let settings = PageSettings::from_wh(paper.width, paper.height).ok_or("no such paper")?;
        let mut page = out.start_page_with(settings);
        let mut s = page.surface();
        if tops.len() > 1 {
            d.number(&mut s, paper, &format!("{} of {}", n + 1, tops.len()));
        }
        // A little over at the top and bottom, for accents on a page's first line.
        let (y, h) = (MARGIN - OVER, bottom - top + 2.0 * OVER);
        let inside = path(hl::Rect { x: MARGIN, y, w: width, h }, &Corners::SQUARE);
        let Some(inside) = inside else { continue };
        s.push_clip_path(&inside, &FillRule::NonZero);
        let mut links = Vec::new();
        for part in parts {
            // In the part's own pixels from here on.
            let shown = ((top - part.top) / part.scale, (bottom - part.top) / part.scale);
            if shown.1 <= 0.0 || shown.0 > reach(part) {
                continue;
            }
            let down = MARGIN + part.top - top;
            s.push_transform(&Transform::from_row(part.scale, 0.0, 0.0, part.scale, MARGIN, down));
            for (address, r) in d.part(&mut s, part, shown) {
                let (x, y) = (MARGIN + r.x * part.scale, down + r.y * part.scale);
                links.extend(Rect::from_xywh(x, y, r.w * part.scale, r.h * part.scale).map(|r| (address, r)));
            }
            s.pop();
        }
        s.pop();
        s.finish();
        links.truncate(room);
        room -= links.len();
        for (address, r) in links {
            let to = Target::Action(LinkAction::new(address.to_owned()).into());
            page.add_annotation(LinkAnnotation::new(r, to).into());
        }
        page.finish();
    }
    out.finish().map_err(|e| format!("writing the PDF: {e}"))
}

/// How far apart the lines of a cell are, for how big the text is.
const LINE: f32 = 17.0 / 13.0;
/// The space at each side of a cell's text, in the table's pixels.
const CELL_PAD: f32 = 5.0;

/// Draw `t`, split as `split` says, on `paper`.
pub fn table(
    t: &PrintTable,
    split: &Split,
    paper: Paper,
    title: &str,
    measure: Measurer,
) -> Result<Vec<u8>, String> {
    let pictures = Pictures::new();
    let mut d = Drawer { measure, pictures: &pictures, fonts: HashMap::new(), images: HashMap::new() };
    let mut out = Document::new();
    out.set_metadata(Metadata::new().title(title.to_owned()));
    let edges = (edges(t), tops(t));
    let (columns_at, rows_at) = (&edges.0, &edges.1);
    let mut cells: Vec<&PrintCell> = t.cells.iter().collect();
    cells.sort_by_key(|c| (c.row, c.column));
    let of = |rows: &Range<u32>| {
        &cells[cells.partition_point(|c| c.row < rows.start)..cells.partition_point(|c| c.row < rows.end)]
    };
    let count = split.pages().count();
    for (n, (rows, columns)) in split.pages().enumerate() {
        let settings = PageSettings::from_wh(paper.width, paper.height).ok_or("no such paper")?;
        let mut page = out.start_page_with(settings);
        let mut s = page.surface();
        if count > 1 {
            d.number(&mut s, paper, &format!("{} of {count}", n + 1));
        }
        s.push_transform(&Transform::from_row(split.scale, 0.0, 0.0, split.scale, MARGIN, MARGIN));
        let head = columns_at[split.head_columns];
        // Side by side: the head's columns, then the page's own. The first page's follow on
        // from the head's, and so does text that goes across them.
        let sides = if columns.start == split.head_columns {
            vec![(0..columns.end, 0.0)]
        } else {
            vec![(0..split.head_columns, 0.0), (columns.clone(), head)]
        };
        for (columns, x) in sides.iter().filter(|(c, _)| !c.is_empty()) {
            let (x, mut y) = (*x, 0.0);
            for rows in [0..split.head_rows, rows.clone()] {
                let h = rows_at[rows.end as usize] - rows_at[rows.start as usize];
                let r = hl::Rect { x, y, w: columns_at[columns.end] - columns_at[columns.start], h };
                if let Some(inside) = path(r, &Corners::SQUARE) {
                    s.push_clip_path(&inside, &FillRule::NonZero);
                    d.cells(&mut s, t, (columns_at, rows_at), of(&rows), columns, (x, y, rows.start));
                    s.pop();
                }
                // Over the edges, and those of the cells just past them that share one.
                let near = rows.start.saturating_sub(1)..rows.end.saturating_add(1);
                if !rows.is_empty() {
                    lines(&mut s, (columns_at, rows_at), of(&near), (&rows, columns), (x, y));
                }
                y += h;
            }
        }
        // Over them all, in as few parts as the cells are in.
        let foot = rows_at[split.head_rows as usize];
        let ends = if rows.start == split.head_rows {
            vec![(0..rows.end, 0.0)]
        } else {
            vec![(0..split.head_rows, 0.0), (rows.clone(), foot)]
        };
        for (columns, x) in sides.iter().filter(|(c, _)| !c.is_empty() && !t.drawings.is_empty()) {
            for (rows, y) in ends.iter().filter(|(r, _)| !r.is_empty()) {
                let (left, top) = (columns_at[columns.start], rows_at[rows.start as usize]);
                let (w, h) = (columns_at[columns.end] - left, rows_at[rows.end as usize] - top);
                // The head's again on the pages after the first: what starts in it and runs on
                // out of it was whole there, and would be cut off here.
                let again = [sides.len() > 1 && columns.start == 0, ends.len() > 1 && rows.start == 0];
                let here = |d: &&PrintDrawing| {
                    let out = [d.x + d.w > left + w, d.y + d.h > top + h];
                    d.x < left + w
                        && d.x + d.w > left
                        && d.y < top + h
                        && d.y + d.h > top
                        && !(again[0] && out[0] || again[1] && out[1])
                };
                for drawing in t.drawings.iter().filter(here) {
                    let inside = path(hl::Rect { x: *x, y: *y, w, h }, &Corners::SQUARE);
                    let Some(inside) = inside else { continue };
                    s.push_clip_path(&inside, &FillRule::NonZero);
                    d.drawing(&mut s, drawing, (x + drawing.x - left, y + drawing.y - top));
                    s.pop();
                }
            }
        }
        s.pop();
        s.finish();
        page.finish();
    }
    out.finish().map_err(|e| format!("writing the PDF: {e}"))
}

/// Draw the lines of `cells` on the edges of `rows` and `columns`, the first of which are at
/// `x` and `y`.
fn lines(
    s: &mut Surface,
    (edges, tops): (&[f32], &[f32]),
    cells: &[&PrintCell],
    (rows, columns): (&Range<u32>, &Range<usize>),
    (x, y): (f32, f32),
) {
    let left = |column: usize| x + edges[column] - edges[columns.start];
    let top = |row: u32| y + tops[row as usize] - tops[rows.start as usize];
    for c in cells {
        let (row, column) = (c.row, c.column as usize);
        let Some(b) = &c.borders else { continue };
        for (line, at) in [(&b.top, row), (&b.bottom, row + 1)] {
            let Some(l) = line else { continue };
            if columns.contains(&column) && (rows.start..=rows.end).contains(&at) {
                let (x, w) = (left(column) - l.width / 2.0, edges[column + 1] - edges[column] + l.width);
                line_at(s, l, hl::Rect { x, y: top(at) - l.width / 2.0, w, h: l.width });
            }
        }
        for (line, at) in [(&b.left, column), (&b.right, column + 1)] {
            let Some(l) = line else { continue };
            if rows.contains(&row) && (columns.start..=columns.end).contains(&at) {
                let (y, h) = (top(row) - l.width / 2.0, top(row + 1) - top(row) + l.width);
                line_at(s, l, hl::Rect { x: left(at) - l.width / 2.0, y, w: l.width, h });
            }
        }
    }
}

fn line_at(s: &mut Surface, l: &PrintLine, r: hl::Rect) {
    fill_rect(s, r, line_color(l), &Corners::SQUARE);
}

fn line_color(l: &PrintLine) -> Rgba {
    l.color.as_deref().and_then(hex).unwrap_or(Rgba([0, 0, 0, 255]))
}

/// `cells`, row by row, with those of a colour that meet made one: two boxes side by side
/// have a faint line between them wherever their edge isn't on a pixel's.
fn boxes(cells: impl Iterator<Item = (hl::Rect, Rgba)>) -> Vec<(hl::Rect, Rgba)> {
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let mut rows: Vec<(hl::Rect, Rgba)> = Vec::new();
    for (r, color) in cells {
        match rows.last_mut() {
            Some((l, c)) if *c == color && near(l.y, r.y) && near(l.x + l.w, r.x) => l.w += r.w,
            _ => rows.push((r, color)),
        }
    }
    let mut out: Vec<(hl::Rect, Rgba)> = Vec::new();
    // Those that end at the row being looked at, by where they start.
    let mut open: HashMap<u32, usize> = HashMap::new();
    for (r, color) in rows {
        let over = open.get(&r.x.to_bits()).map(|&i| &mut out[i]);
        match over {
            Some((o, c)) if *c == color && near(o.y + o.h, r.y) && near(o.w, r.w) => o.h += r.h,
            _ => {
                open.insert(r.x.to_bits(), out.len());
                out.push((r, color));
            }
        }
    }
    out
}

/// SVG path data as a path. None if it isn't any, or there's nothing in it.
fn outline(d: &str) -> Option<Path> {
    let mut p = PathBuilder::new();
    let xy = |at: kurbo::Point| {
        let (x, y) = (at.x as f32, at.y as f32);
        (x.abs() <= 1e7 && y.abs() <= 1e7).then_some((x, y))
    };
    for el in kurbo::BezPath::from_svg(d).ok()? {
        match el {
            kurbo::PathEl::MoveTo(a) => {
                let a = xy(a)?;
                p.move_to(a.0, a.1);
            }
            kurbo::PathEl::LineTo(a) => {
                let a = xy(a)?;
                p.line_to(a.0, a.1);
            }
            kurbo::PathEl::QuadTo(a, b) => {
                let (a, b) = (xy(a)?, xy(b)?);
                p.quad_to(a.0, a.1, b.0, b.1);
            }
            kurbo::PathEl::CurveTo(a, b, c) => {
                let (a, b, c) = (xy(a)?, xy(b)?, xy(c)?);
                p.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
            }
            kurbo::PathEl::ClosePath => p.close(),
        }
    }
    p.finish()
}

/// `#rrggbb`.
fn hex(text: &str) -> Option<Rgba> {
    let digits =
        text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some(Rgba([r, g, b, 255]))
}

/// How far down `part` draws, in its pixels: things can stick out below it.
fn reach(part: &Part) -> f32 {
    part.layout.boxes.values().fold(part.layout.height, |h, b| h.max(b.y + b.h)) + 100.0
}

/// Whether light text would be lost without it.
fn is_dark(c: Rgba) -> bool {
    let [r, g, b, a] = c.0.map(u32::from);
    a > 128 && r * 54 + g * 183 + b * 19 < 128 * 256
}

/// `r` with its corners rounded by `radius` (each a quarter ellipse, across
/// and down), shrunk together until they meet if they'd overlap, as CSS does.
fn path(r: hl::Rect, radius: &Corners) -> Option<Path> {
    let mut p = PathBuilder::new();
    let (x, y, right, bottom) = (r.x, r.y, r.x + r.w, r.y + r.h);
    if radius.is_square() || !(r.w > 0.0 && r.h > 0.0) {
        p.push_rect(Rect::from_ltrb(x, y, right, bottom).filter(|_| r.w > 0.0 && r.h > 0.0)?);
        return p.finish();
    }
    let [tl, tr, br, bl] = radius.fitted(r.w, r.h).get();
    // How far along a corner's tangents its curve's handles are, for a quarter ellipse.
    let k = |c: [f32; 2]| c.map(|v| v * (1.0 - 0.552_284_8));
    let (ktl, ktr, kbr, kbl) = (k(tl), k(tr), k(br), k(bl));
    p.move_to(x + tl[0], y);
    p.line_to(right - tr[0], y);
    p.cubic_to(right - ktr[0], y, right, y + ktr[1], right, y + tr[1]);
    p.line_to(right, bottom - br[1]);
    p.cubic_to(right, bottom - kbr[1], right - kbr[0], bottom, right - br[0], bottom);
    p.line_to(x + bl[0], bottom);
    p.cubic_to(x + kbl[0], bottom, x, bottom - kbl[1], x, bottom - bl[1]);
    p.line_to(x, y + tl[1]);
    p.cubic_to(x, y + ktl[1], x + ktl[0], y, x + tl[0], y);
    p.close();
    p.finish()
}

fn opacity(v: f32) -> NormalizedF32 {
    NormalizedF32::new(v.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}

fn fill(s: &mut Surface, c: Rgba) {
    let [r, g, b, a] = c.0;
    s.set_stroke(None);
    s.set_fill(Some(Fill {
        paint: rgb::Color::new(r, g, b).into(),
        opacity: opacity(f32::from(a) / 255.0),
        rule: FillRule::NonZero,
    }));
}

fn fill_rect(s: &mut Surface, r: hl::Rect, c: Rgba, radius: &Corners) {
    if c.0[3] == 0 {
        return;
    }
    if let Some(p) = path(r, radius) {
        fill(s, c);
        s.draw_path(&p);
    }
}

/// A `<summary>`'s disclosure triangle for text `size` big on a baseline from
/// `x`, `y`: as simplehtml's painter draws it, as few fonts have the character.
fn triangle(s: &mut Surface, (x, y): (f32, f32), size: f32, open: bool, c: Rgba) {
    let side = size * 0.66;
    let top = y - size * 0.33 - side * 0.5;
    let points = if open {
        [(x, top + side * 0.07), (x + side, top + side * 0.07), (x + side * 0.5, top + side * 0.93)]
    } else {
        [(x, top), (x + side * 0.86, top + side * 0.5), (x, top + side)]
    };
    let mut p = PathBuilder::new();
    p.move_to(points[0].0, points[0].1);
    p.line_to(points[1].0, points[1].1);
    p.line_to(points[2].0, points[2].1);
    p.close();
    if c.0[3] > 0
        && let Some(p) = p.finish()
    {
        fill(s, c);
        s.draw_path(&p);
    }
}

/// `r` as dashes `dash` long, as far apart, along its longer side.
fn dashes(s: &mut Surface, r: hl::Rect, c: Rgba, dash: f32) {
    let across = r.w >= r.h;
    let length = if across { r.w } else { r.h };
    let dash = dash.max(length / 4000.0).max(0.1);
    let mut at = 0.0;
    while at < length {
        let long = dash.min(length - at);
        let d = if across {
            hl::Rect { x: r.x + at, w: long, ..r }
        } else {
            hl::Rect { y: r.y + at, h: long, ..r }
        };
        fill_rect(s, d, c, &Corners::SQUARE);
        at += 2.0 * dash;
    }
}

/// A box's border: a ring where its sides are alike, else a bar for each.
fn border(
    s: &mut Surface,
    r: hl::Rect,
    widths: &[f32; 4],
    colors: &[Rgba; 4],
    styles: &[BorderStyle; 4],
    radius: &Corners,
) {
    let shown: [bool; 4] =
        std::array::from_fn(|i| widths[i] > 0.0 && styles[i] != BorderStyle::None && colors[i].0[3] > 0);
    let w = widths[0];
    let alike =
        shown == [true; 4] && *widths == [w; 4] && *colors == [colors[0]; 4] && *styles == [styles[0]; 4];
    let solid = |style| !matches!(style, BorderStyle::Dotted | BorderStyle::Dashed);
    if alike && solid(styles[0]) && !radius.is_square() {
        // Down the middle of the border.
        let middle = hl::Rect { x: r.x + w / 2.0, y: r.y + w / 2.0, w: r.w - w, h: r.h - w };
        if let Some(p) = path(middle, &radius.inside([w / 2.0; 4])) {
            let [r, g, b, a] = colors[0].0;
            s.set_fill(None);
            s.set_stroke(Some(Stroke {
                paint: rgb::Color::new(r, g, b).into(),
                width: w,
                opacity: opacity(f32::from(a) / 255.0),
                ..Stroke::default()
            }));
            s.draw_path(&p);
        }
        return;
    }
    let [t, right, b, l] = *widths;
    let sides = [
        hl::Rect { h: t, ..r },
        hl::Rect { x: r.x + r.w - right, w: right, ..r },
        hl::Rect { y: r.y + r.h - b, h: b, ..r },
        hl::Rect { w: l, ..r },
    ];
    for i in 0..4 {
        if !shown[i] {
            continue;
        }
        match styles[i] {
            BorderStyle::Dotted => dashes(s, sides[i], colors[i], widths[i]),
            BorderStyle::Dashed => dashes(s, sides[i], colors[i], widths[i] * 3.0),
            _ => fill_rect(s, sides[i], colors[i], &Corners::SQUARE),
        }
    }
}

/// A font's file, for as long as the PDF needs it.
struct File(Arc<cosmic_text::Font>);

impl AsRef<[u8]> for File {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

impl Drawer<'_> {
    /// Draw what of `part` is between `shown`'s heights: the links on what was drawn, and
    /// where they are, in its pixels.
    fn part<'p>(&mut self, s: &mut Surface, part: &'p Part, shown: Span) -> Vec<(&'p str, hl::Rect)> {
        let layout = &part.layout;
        let mut links = Vec::new();
        let mut linked = FxHashSet::default();
        // What can be seen: the page, then what each clip leaves of it.
        let page = hl::Rect { x: 0.0, y: shown.0, w: layout.width, h: shown.1 - shown.0 };
        let mut seen = vec![Some(page)];
        // `node` is drawn at `r`: its link goes over the whole line of it there, or picture.
        let mut link = |node: NodeId, r: hl::Rect, seen: Option<hl::Rect>| {
            let Some((n, link)) = part.links.of(node) else { return };
            let at = link.box_at(r.x + r.w / 2.0, r.y + r.h / 2.0);
            if at.is_some_and(|at| !linked.insert((n, at))) {
                return;
            }
            let r = seen.and_then(|seen| shared(at.map_or(r, |at| link.boxes[at]), seen));
            links.extend(r.map(|r| (link.address.as_str(), r)));
        };
        if is_dark(layout.background) {
            let all =
                hl::Rect { x: 0.0, y: shown.0.max(0.0), w: layout.width, h: shown.1 - shown.0.max(0.0) };
            fill_rect(s, all, layout.background, &Corners::SQUARE);
        }
        // Not what only just starts or ends at a break, which would show as a sliver.
        let on = |r: &hl::Rect| r.y < shown.1 - 0.5 && r.y + r.h > shown.0 + 0.5;
        // Clips that are on: one that came to nothing hides what's in it.
        let mut clips: Vec<bool> = Vec::new();
        for p in &layout.paints {
            match p {
                Paint::Clip { rect } => {
                    let clip = path(*rect, &Corners::SQUARE);
                    if let Some(clip) = &clip {
                        s.push_clip_path(clip, &FillRule::NonZero);
                    }
                    clips.push(clip.is_some());
                    seen.push(seen[seen.len() - 1].and_then(|seen| shared(seen, *rect)));
                }
                Paint::EndClip => {
                    if seen.len() > 1 {
                        seen.pop();
                    }
                    if clips.pop() == Some(true) {
                        s.pop();
                    }
                }
                _ if clips.contains(&false) => {}
                Paint::Fill { rect, color, radius } if on(rect) => fill_rect(s, *rect, *color, radius),
                Paint::Line { rect, color, dash } if on(rect) => dashes(s, *rect, *color, *dash),
                Paint::Border { rect, widths, colors, styles, radius } if on(rect) => {
                    border(s, *rect, widths, colors, styles, radius);
                }
                // A <summary>'s marker, not such a character in its text.
                Paint::Text { x, y, text, font, color, node, .. }
                    if *y > shown.0
                        && *y <= shown.1
                        && (text == "▸" || text == "▾")
                        && !matches!(part.doc.nodes[*node as usize].kind, simplehtml::Kind::Text(_)) =>
                {
                    triangle(s, (*x, *y), font.size, text == "▾", *color);
                }
                // A line is on the page its baseline is.
                Paint::Text { x, y, w, text, font, color, letter_spacing, node }
                    if *y > shown.0 && *y <= shown.1 =>
                {
                    self.text(s, (*x, *y), text, font, *color, *letter_spacing);
                    if color.0[3] > 0 {
                        let letters = hl::Rect { x: *x, y: y - font.size * 0.8, w: *w, h: font.size };
                        link(*node, letters, seen[seen.len() - 1]);
                    }
                }
                Paint::Image { rect, clip, radius, node, opacity } if on(rect) => {
                    let name = picture(&part.doc, *node);
                    // Cut to its box's corners, when it has round ones.
                    let round = if radius.is_square() { None } else { path(*clip, radius) };
                    if let Some(inside) = &round {
                        s.push_clip_path(inside, &FillRule::NonZero);
                    }
                    let drawn = self.picture(s, name.as_deref(), *rect, *opacity, part.scale);
                    if round.is_some() {
                        s.pop();
                    }
                    if !drawn {
                        fill_rect(s, *rect, NO_PICTURE, &Corners::SQUARE);
                        let edge = [NO_PICTURE_EDGE; 4];
                        border(s, *rect, &[1.0; 4], &edge, &[BorderStyle::Solid; 4], &Corners::SQUARE);
                    }
                    link(*node, *clip, seen[seen.len() - 1]);
                }
                // A mask's picture (an icon) prints in its own colours, not
                // the box's: nearly always black, as on paper it should be.
                Paint::Background { clip, rect, radius, repeat, node, opacity, tint: _ } if on(clip) => {
                    let (Some(name), Some(inside)) = (picture(&part.doc, *node), path(*clip, radius)) else {
                        continue;
                    };
                    s.push_clip_path(&inside, &FillRule::NonZero);
                    let until = [clip.x + clip.w, (clip.y + clip.h).min(shown.1)];
                    let mut copies = 0;
                    let mut y = rect.y;
                    while y < until[1] && copies < MAX_COPIES {
                        let mut x = rect.x;
                        while x < until[0] && copies < MAX_COPIES {
                            let copy = hl::Rect { x, y, ..*rect };
                            if on(&copy) && !self.picture(s, Some(&name), copy, *opacity, part.scale) {
                                break;
                            }
                            copies += 1;
                            if !repeat[0] || rect.w < 0.5 {
                                break;
                            }
                            x += rect.w;
                        }
                        if !repeat[1] || rect.h < 0.5 {
                            break;
                        }
                        y += rect.h;
                    }
                    s.pop();
                }
                _ => {}
            }
        }
        for clip in clips {
            if clip {
                s.pop();
            }
        }
        links
    }

    /// Draw what of `cells` is in `columns`, whose first is at `x`, with row `first` at `y`.
    fn cells(
        &mut self,
        s: &mut Surface,
        t: &PrintTable,
        (edges, tops): (&[f32], &[f32]),
        cells: &[&PrintCell],
        columns: &Range<usize>,
        (x, y, first): (f32, f32, u32),
    ) {
        let place = |c: &PrintCell, span: usize| {
            let from = c.column as usize;
            let to = from.saturating_add(span.max(1)).min(edges.len() - 1);
            (from < columns.end && to > columns.start).then(|| hl::Rect {
                x: x + edges[from] - edges[columns.start],
                y: y + tops[c.row as usize] - tops[first as usize],
                w: edges[to] - edges[from],
                h: tops[c.row as usize + 1] - tops[c.row as usize],
            })
        };
        // All that's behind, then all the text, which may go over the next cells.
        for (r, color) in boxes(cells.iter().filter_map(|c| {
            let color = hex(c.fill.as_deref()?)?;
            Some((place(c, 1)?, color))
        })) {
            fill_rect(s, r, color, &Corners::SQUARE);
        }
        for c in cells.iter().filter(|c| !c.text.trim().is_empty()) {
            let Some(r) = place(c, c.span.unwrap_or(1) as usize) else { continue };
            let weight = if c.bold { 700 } else { 400 };
            let font = hl::Font { family: Family::Sans, size: t.text_size, weight, italic: c.italic };
            let room = r.w - 2.0 * CELL_PAD;
            let color = c.color.as_deref().and_then(hex).unwrap_or(Rgba([0, 0, 0, 255]));
            // At the top of a tall row, as it is in one that's not, and in the middle of a short one.
            let mut down = r.y + (t.row_height.min(r.h) + t.text_size * 0.7) / 2.0;
            for line in c.text.split('\n') {
                let w = self.measure.width(line, &font);
                let over = w > room + 0.5;
                let at = match c.align {
                    PrintAlign::Left => 0.0,
                    // Its start shows if it doesn't all fit.
                    _ if over => 0.0,
                    PrintAlign::Center => (room - w) / 2.0,
                    PrintAlign::Right => room - w,
                };
                // Its lines may go on over the next rows, if it's of merged cells.
                let long = hl::Rect { h: r.h.max(down - r.y + t.text_size), ..r };
                let inside = if over { path(long, &Corners::SQUARE) } else { None };
                if let Some(inside) = &inside {
                    s.push_clip_path(inside, &FillRule::NonZero);
                }
                self.text(s, (r.x + CELL_PAD + at, down), line, &font, color, 0.0);
                if inside.is_some() {
                    s.pop();
                }
                down += t.text_size * LINE;
            }
        }
    }

    /// Draw `d` with its top left at `x`, `y`.
    fn drawing(&mut self, s: &mut Surface, d: &PrintDrawing, (x, y): (f32, f32)) {
        let Some(inside) = path(hl::Rect { x, y, w: d.w, h: d.h }, &Corners::SQUARE) else { return };
        s.push_clip_path(&inside, &FillRule::NonZero);
        s.push_transform(&Transform::from_translate(x, y));
        for shape in &d.shapes {
            let Some(p) = outline(&shape.d) else { continue };
            let inside = shape.fill.as_deref().and_then(hex);
            let Some(Rgba([r, g, b, _])) = inside.or(shape.stroke.as_ref().map(line_color)) else { continue };
            fill(s, Rgba([r, g, b, 255]));
            if inside.is_none() {
                s.set_fill(None);
            }
            if let Some(l) = shape.stroke.as_ref().filter(|l| l.width > 0.0) {
                let Rgba([r, g, b, _]) = line_color(l);
                s.set_stroke(Some(Stroke {
                    paint: rgb::Color::new(r, g, b).into(),
                    width: l.width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                }));
            }
            s.draw_path(&p);
        }
        s.set_stroke(None);
        for w in d.words.iter().filter(|w| !w.text.trim().is_empty()) {
            self.words(s, w);
        }
        s.pop();
        s.pop();
    }

    fn words(&mut self, s: &mut Surface, w: &PrintWords) {
        let weight = if w.bold { 700 } else { 400 };
        let font = hl::Font { family: Family::Sans, size: w.size, weight, italic: false };
        let wide = self.measure.width(&w.text, &font);
        let over = wide > w.w + 0.5;
        let at = match w.align {
            PrintAlign::Center if !over => (w.w - wide) / 2.0,
            PrintAlign::Right if !over => w.w - wide,
            _ => 0.0,
        };
        let line = hl::Rect { x: w.x, y: w.y, w: w.w, h: w.size * 1.5 };
        let inside = if over { path(line, &Corners::SQUARE) } else { None };
        if let Some(inside) = &inside {
            s.push_clip_path(inside, &FillRule::NonZero);
        }
        let color = w.color.as_deref().and_then(hex).unwrap_or(Rgba([0, 0, 0, 255]));
        self.text(s, (w.x + at, w.y + w.size * 1.1), &w.text, &font, color, 0.0);
        if inside.is_some() {
            s.pop();
        }
    }

    fn text(
        &mut self,
        s: &mut Surface,
        at: (f32, f32),
        text: &str,
        font: &hl::Font,
        color: Rgba,
        spacing: f32,
    ) {
        if color.0[3] == 0 || font.size < 0.1 {
            return;
        }
        let size = font.size;
        let buffer = self.measure.shape(text, font);
        fill(s, color);
        let mut before = 0;
        for run in buffer.layout_runs() {
            let mut from = 0;
            while from < run.glyphs.len() {
                let first = &run.glyphs[from];
                let same = |g: &&cosmic_text::LayoutGlyph| {
                    (g.font_id, g.font_weight, g.cache_key_flags)
                        == (first.font_id, first.font_weight, first.cache_key_flags)
                };
                let count = run.glyphs[from..].iter().take_while(same).count();
                let glyphs: Vec<KrillaGlyph> = run.glyphs[from..from + count]
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        // To where the next one is, which is past its own width where
                        // letters are spaced out.
                        let next = run.glyphs.get(from + i + 1).map_or(g.x + g.w, |n| n.x);
                        let range: Range<usize> = g.start..g.end;
                        KrillaGlyph::new(
                            GlyphId::new(g.glyph_id.into()),
                            (next - g.x + spacing) / size,
                            g.x_offset,
                            g.y_offset,
                            0.0,
                            range,
                            None,
                        )
                    })
                    .collect();
                if let Some(f) = self.font(first.font_id, first.font_weight) {
                    let x = at.0 + first.x + spacing * (before + from) as f32;
                    let slanted = first.cache_key_flags.contains(CacheKeyFlags::FAKE_ITALIC);
                    if slanted {
                        // Leaning over from the baseline, 14 degrees, as on screen.
                        s.push_transform(&Transform::from_row(1.0, 0.0, -0.25, 1.0, 0.25 * at.1, 0.0));
                    }
                    s.draw_glyphs(Point::from_xy(x, at.1), &glyphs, f, run.text, size, false);
                    if slanted {
                        s.pop();
                    }
                }
                from += count;
            }
            before += run.glyphs.len();
        }
    }

    fn font(&mut self, id: fontdb::ID, weight: fontdb::Weight) -> Option<Font> {
        let fonts = &mut self.measure.fonts;
        let make = || {
            let index = fonts.db().face(id)?.index;
            let file: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(File(fonts.get_font(id, weight)?));
            // Only a variable font has the axis; another ignores it.
            let weight = [(Tag::new(b"wght"), f32::from(weight.0))];
            Font::new_variable(file.into(), index, &weight)
        };
        self.fonts.entry((id, weight.0)).or_insert_with(make).clone()
    }

    /// Draw picture `name` in `r`; false if there isn't one that can be read.
    fn picture(&mut self, s: &mut Surface, name: Option<&str>, r: hl::Rect, see: f32, scale: f32) -> bool {
        let Some((name, file)) = name.and_then(|n| self.pictures.get_key_value(n)) else { return false };
        let Some(size) = Size::from_wh(r.w, r.h) else { return true };
        let Some((w, h)) = pdf::picture::size(file) else { return false };
        // No more pixels than the paper shows, nor than it has.
        let most = |side: f32, own: u32| ((side * scale / 72.0 * DPI).ceil() as u32).clamp(1, own.max(1));
        let (w, h) = (most(r.w, w), most(r.h, h));
        let make = || {
            let (w, h, rgba) = pdf::picture::Picture::read(file).ok()?.render_to(w, h)?;
            Some(Image::from_rgba8(rgba, w, h))
        };
        let Some(image) = self.images.entry((name.clone(), w, h)).or_insert_with(make).clone() else {
            return false;
        };
        s.push_transform(&Transform::from_translate(r.x, r.y));
        let faint = see < 1.0;
        if faint {
            s.push_opacity(opacity(see));
        }
        s.draw_image(image, size);
        if faint {
            s.pop();
        }
        s.pop();
        true
    }

    /// The page's number, under it in the middle.
    fn number(&mut self, s: &mut Surface, paper: Paper, text: &str) {
        let font = hl::Font { family: Family::Sans, size: NUMBER_SIZE, weight: 400, italic: false };
        let w = self.measure.width(text, &font);
        self.text(s, ((paper.width - w) / 2.0, paper.height - MARGIN * 0.55), text, &font, NUMBER, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_of_a_colour_that_meet_are_one_box() {
        let (red, blue) = (Rgba([200, 0, 0, 255]), Rgba([0, 0, 200, 255]));
        let cell = |row: u32, column: u32, c| {
            (hl::Rect { x: column as f32 * 50.0, y: row as f32 * 20.0, w: 50.0, h: 20.0 }, c)
        };
        let of = |cells: &[(u32, u32, Rgba)]| {
            let all = boxes(cells.iter().map(|&(r, c, color)| cell(r, c, color)));
            all.iter().map(|(r, _)| [r.x, r.y, r.w, r.h]).collect::<Vec<_>>()
        };
        let block = [(0, 0, red), (0, 1, red), (1, 0, red), (1, 1, red)];
        assert_eq!(of(&block), [[0.0, 0.0, 100.0, 40.0]]);
        assert_eq!(of(&[(0, 0, red), (0, 1, blue)]).len(), 2);
        assert_eq!(of(&[(0, 0, red), (0, 2, red)]).len(), 2);
        assert_eq!(of(&[(0, 0, red), (2, 0, red)]).len(), 2);
        assert_eq!(of(&[(0, 0, red), (1, 0, blue), (2, 0, red)]).len(), 3);
        assert_eq!(of(&[(0, 0, red), (0, 1, red), (1, 0, red)]).len(), 2);
    }
}
