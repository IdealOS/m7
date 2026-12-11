//! What the fuzz targets share: the checks every page must pass, and the
//! generators that turn fuzz bytes into HTML and trees.
//!
//! Every target ends in [`check`]: the tree passes [`Doc::validate`], and laid
//! out at each width it passes [`Layout::check`] without running out of fuel
//! or cutting off recursion, and keeping intrinsic widths between layouts (as
//! a window being resized does) gives the same layout as starting fresh.

use libfuzzer_sys::arbitrary::{Result, Unstructured};
use simplehtml::layout::{FixedMeasure, Intrinsics, Layout, LayoutStats, fitting_width, layout_in_view};
use simplehtml::style::{
    Border, BorderStyle, Display, Family, Length, LineHeight, ListStyle, Style, TextAlign, TextTransform,
    VerticalAlign, WhiteSpace,
};
use simplehtml::{Doc, Image, ImageSrc, Kind, Limits, Node, NodeId, Rgba, Role, VERSION};

pub mod email;

/// Widths every page is laid out at, besides the ones the input picks.
const WIDTHS: [f32; 3] = [1.0, 360.0, 600.0];

/// Up to four widths from the input, after [`WIDTHS`].
pub fn widths(u: &mut Unstructured) -> Vec<f32> {
    let mut out = WIDTHS.to_vec();
    for _ in 0..u.int_in_range(0..=4).unwrap_or(0) {
        out.push(match u.int_in_range(0..=3).unwrap_or(0) {
            0 => u.int_in_range(1..=2400).unwrap_or(1) as f32,
            1 => u.int_in_range(1..=20_000).unwrap_or(1) as f32,
            _ => u.int_in_range(100..=1000).unwrap_or(100) as f32 + 0.5,
        });
    }
    out
}

/// A layout without what's expected to differ between a fresh layout and one
/// with kept caches.
fn result(mut l: Layout) -> Layout {
    l.stats = LayoutStats::default();
    l.fuel_used = 0;
    l
}

/// Panics, for the fuzzer to report, if `doc` or any of its layouts at
/// `widths` breaks what must hold. `image_size` gives images' natural sizes.
pub fn check(doc: &Doc, widths: &[f32], image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>) {
    if let Err(e) = doc.validate(&Limits::default()) {
        panic!("tree fails validation: {e}");
    }
    let mut kept = Intrinsics::default();
    for &width in widths {
        let measure = &mut FixedMeasure;
        let at = fitting_width(doc, width, measure, image_size, &mut kept);
        let fresh_at = fitting_width(doc, width, measure, image_size, &mut Intrinsics::default());
        assert_eq!(at, fresh_at, "at {width}px: kept caches changed the fitting width");
        for (w, view) in [(width, width), (at, width)] {
            let l = layout_in_view(doc, w, view, measure, image_size, &mut Intrinsics::default());
            if let Err(e) = l.check(doc) {
                panic!("at {w}px in {view}px: {e}");
            }
            assert!(!l.truncated, "at {w}px in {view}px: ran out of fuel ({} used)", l.fuel_used);
            assert_eq!(l.cut_offs, 0, "at {w}px in {view}px: recursion cut off");
            let kept_layout = layout_in_view(doc, w, view, measure, image_size, &mut kept);
            assert!(result(kept_layout) == result(l), "at {w}px in {view}px: kept caches changed the layout");
        }
    }
}

/// Natural sizes for images, from the input: none, or a size by node.
pub fn image_sizes(u: &mut Unstructured) -> Vec<Option<(f32, f32)>> {
    let mut out = Vec::new();
    for _ in 0..u.int_in_range(0..=8).unwrap_or(0) {
        out.push(if u.arbitrary().unwrap_or(false) {
            Some((u.int_in_range(0..=4000).unwrap_or(0) as f32, u.int_in_range(0..=4000).unwrap_or(0) as f32))
        } else {
            None
        });
    }
    out
}

// --- Trees -------------------------------------------------------------------

fn pick<T: Copy>(u: &mut Unstructured, from: &[T]) -> Result<T> {
    Ok(*u.choose(from)?)
}

/// A number for a length: usually a plausible one, sometimes anything at all,
/// as a tree from a misbehaving worker could hold.
fn number(u: &mut Unstructured, plausible: std::ops::RangeInclusive<i32>) -> Result<f32> {
    Ok(match u.int_in_range(0..=9)? {
        0 => u.arbitrary::<f32>()?,
        1 => pick(u, &[0.0, -0.0, 0.5, -1.0, 1e-30, 9999.5, 10_000.0, 10_001.0])?,
        _ => u.int_in_range(plausible)? as f32,
    })
}

fn length(u: &mut Unstructured) -> Result<Length> {
    Ok(match u.int_in_range(0..=3)? {
        0 => Length::Auto,
        1 => Length::Percent(number(u, -10..=200)?),
        _ => Length::Px(number(u, -50..=1200)?),
    })
}

fn rgba(u: &mut Unstructured) -> Result<Rgba> {
    Ok(Rgba(u.arbitrary()?))
}

/// A style with any of its fields changed, within what [`Doc::validate`] checks.
fn style(u: &mut Unstructured) -> Result<Style> {
    use Display::*;
    let display = pick(
        u,
        &[
            None,
            Block,
            Inline,
            InlineBlock,
            ListItem,
            Table,
            TableRowGroup,
            TableRow,
            TableCell,
            TableCaption,
            TableColumn,
        ],
    )?;
    let mut s = Style { display, ..Style::default() };
    for _ in 0..u.int_in_range(0..=12)? {
        match u.int_in_range(0..=27)? {
            0 => s.color = rgba(u)?,
            1 => s.background = rgba(u)?,
            2 => s.family = pick(u, &[Family::Sans, Family::Serif, Family::Mono])?,
            3 => s.font_size = u.int_in_range(6..=96)? as f32,
            4 => s.font_weight = u.int_in_range(100..=900)?,
            5 => s.italic = u.arbitrary()?,
            6 => {
                s.line_height = match u.int_in_range(0..=2)? {
                    0 => LineHeight::Normal,
                    1 => LineHeight::Px(number(u, 0..=200)?),
                    _ => LineHeight::Factor(number(u, 0..=4)?),
                }
            }
            7 => s.letter_spacing = u.int_in_range(-20..=40)? as f32,
            8 => {
                s.text_align = pick(
                    u,
                    &[
                        TextAlign::Start,
                        TextAlign::Left,
                        TextAlign::Right,
                        TextAlign::Center,
                        TextAlign::Justify,
                    ],
                )?
            }
            9 => {
                use VerticalAlign::*;
                s.vertical_align = pick(u, &[Baseline, Top, Middle, Bottom, Sub, Super])?
            }
            10 => s.underline = u.arbitrary()?,
            11 => {
                use TextTransform::*;
                s.text_transform = pick(u, &[None, Uppercase, Lowercase, Capitalize])?
            }
            12 => {
                use WhiteSpace::*;
                s.white_space = pick(u, &[Normal, NoWrap, Pre, PreWrap, PreLine])?
            }
            13 => s.text_indent = length(u)?,
            14 => s.margin[u.int_in_range(0..=3)?] = length(u)?,
            15 => s.padding[u.int_in_range(0..=3)?] = length(u)?,
            16 => {
                s.border[u.int_in_range(0..=3)?] = Border {
                    width: number(u, 0..=40)?,
                    style: pick(
                        u,
                        &[BorderStyle::None, BorderStyle::Solid, BorderStyle::Dashed, BorderStyle::Dotted],
                    )?,
                    color: if u.arbitrary()? { Some(rgba(u)?) } else { Option::None },
                }
            }
            17 => s.border_radius = u.int_in_range(0..=100)? as f32,
            18 => s.width = length(u)?,
            19 => s.height = length(u)?,
            20 => s.min_width = length(u)?,
            21 => s.max_width = length(u)?,
            22 => {
                use ListStyle::*;
                s.list_style = pick(
                    u,
                    &[None, Disc, Circle, Square, Decimal, LowerAlpha, UpperAlpha, LowerRoman, UpperRoman],
                )?
            }
            23 => s.visible = u.arbitrary()?,
            24 => s.overflow_hidden = u.arbitrary()?,
            25 => s.border_collapse = u.arbitrary()?,
            26 => s.border_spacing = u.int_in_range(0..=50)? as f32,
            _ => s.rtl = u.arbitrary()?,
        }
    }
    Ok(s)
}

const WORDS: [&str; 12] = [
    "a",
    "word",
    "longerwordwithoutanybreaks",
    " ",
    "  ",
    "\n",
    "\t",
    "שלום",
    "日本語のテキスト",
    "x\u{00AD}y",
    "\u{200B}",
    "1,234.56",
];

fn text(u: &mut Unstructured) -> Result<String> {
    let mut t = String::new();
    for _ in 0..u.int_in_range(0..=12)? {
        t.push_str(pick(u, &WORDS)?);
        if u.arbitrary()? {
            t.push(' ');
        }
    }
    Ok(t)
}

fn kind(u: &mut Unstructured) -> Result<Kind> {
    Ok(match u.int_in_range(0..=11)? {
        0..=4 => Kind::Element,
        5..=7 => Kind::Text(text(u)?),
        8 => Kind::Break,
        9 => Kind::Image(Image {
            src: ImageSrc::None,
            alt: text(u)?,
            width: if u.arbitrary()? { Some(u.int_in_range(0..=20_000)?) } else { None },
            height: if u.arbitrary()? { Some(u.int_in_range(0..=20_000)?) } else { None },
        }),
        10 => Kind::Cell { colspan: u.int_in_range(1..=20)?, rowspan: u.int_in_range(1..=20)? },
        _ => match u.int_in_range(0..=2)? {
            0 => Kind::Column { span: u.int_in_range(1..=20)? },
            1 => Kind::Details { open: u.arbitrary()? },
            _ => Kind::Placeholder(text(u)?),
        },
    })
}

/// Any tree [`Doc::validate`] accepts, or one it should: nodes of any kind
/// under any other (text with children, cells outside tables), styles with
/// any display, and lengths with any value.
pub fn doc(u: &mut Unstructured) -> Result<Doc> {
    let limits = Limits::default();
    let mut bands = vec![0];
    for _ in 0..u.int_in_range(0..=2)? {
        let next = bands.last().copied().unwrap_or(0) + u.int_in_range(1..=1200)?;
        bands.push(next);
    }
    let styles: Vec<Style> = (0..u.int_in_range(1..=8)?).map(|_| style(u)).collect::<Result<_>>()?;
    let sets: Vec<Vec<u16>> = (0..u.int_in_range(1..=8)?)
        .map(|_| (0..bands.len()).map(|_| u.int_in_range(0..=styles.len() as u16 - 1)).collect())
        .collect::<Result<_>>()?;
    let links = vec!["https://example.com/".to_string()];
    let count = u.int_in_range(1..=200usize)?;
    let mut nodes: Vec<Node> = Vec::with_capacity(count);
    let mut depth: Vec<usize> = Vec::with_capacity(count);
    for i in 0..count {
        let kind = if i == 0 { Kind::Element } else { kind(u)? };
        nodes.push(Node {
            kind,
            role: pick(
                u,
                &[Role::Generic, Role::Paragraph, Role::Table, Role::LayoutTable, Role::Cell, Role::List],
            )?,
            style: u.int_in_range(0..=sets.len() as u16 - 1)?,
            children: Vec::new(),
            link: if u.ratio(1, 8)? { Some(0) } else { None },
            anchor: None,
            label: None,
            title: None,
            a11y_hidden: false,
        });
        if i == 0 {
            depth.push(0);
            continue;
        }
        // Mostly one of the last few nodes, for trees deeper than random ones.
        let parent = if u.ratio(3, 4)? {
            i - 1 - u.int_in_range(0..=(i - 1).min(3))?
        } else {
            u.int_in_range(0..=i - 1)?
        };
        let parent = if depth[parent] >= limits.depth { 0 } else { parent };
        nodes[parent].children.push(i as NodeId);
        depth.push(depth[parent] + 1);
    }
    Ok(Doc { version: VERSION, title: None, lang: None, bands, styles, sets, nodes, links, truncated: false })
}
