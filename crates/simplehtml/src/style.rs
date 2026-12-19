//! Computed styles: the properties the renderer understands, their values
//! after the cascade, and how one declaration changes them.
//!
//! Values are resolved as far as they can be without a layout: `em`, `rem`
//! and `pt` become pixels, keywords become enums, colours become RGBA.
//! Percentages stay percentages, since they depend on the width laid out at.
//! Anything the renderer doesn't support is ignored, never guessed at.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::color::{self, Rgba};
use crate::css::split_number;

/// Lengths past this many pixels are clamped: nothing in a message needs more,
/// and it keeps layout arithmetic finite.
pub const MAX_LENGTH: f32 = 10_000.0;
/// The smallest font size, in CSS pixels: smaller ones are raised to it.
pub const MIN_FONT_SIZE: f32 = 6.0;
/// The largest font size, in CSS pixels: larger ones are lowered to it.
pub const MAX_FONT_SIZE: f32 = 96.0;

/// A length as a style holds it, before layout knows what it's a share of.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Length {
    /// `auto`, or what a field says it stands for instead.
    Auto,
    /// CSS pixels.
    Px(f32),
    /// A percentage, as written (50.0 is 50%), of a length layout knows.
    Percent(f32),
}

/// `display`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Display {
    /// `none`: not laid out, nor anything in it.
    None,
    /// `block`, `flow-root`, and `grid` (laid out as blocks); `flex` too in untrusted documents.
    Block,
    /// `inline` (and `contents`).
    Inline,
    /// `inline-block` (and `inline-flex`, `inline-grid` and `inline-table`).
    InlineBlock,
    /// `list-item`: a block with a marker.
    ListItem,
    /// `table`.
    Table,
    /// `table-row-group`, `table-header-group` or `table-footer-group`.
    TableRowGroup,
    /// `table-row`.
    TableRow,
    /// `table-cell`.
    TableCell,
    /// `table-caption`.
    TableCaption,
    /// `table-column` or `table-column-group`.
    TableColumn,
    /// A flex container (`display: flex`), in first-party documents only:
    /// in untrusted ones it's a block, as before profiles. See [`Flex`].
    Flex,
}

/// Flexbox's properties, on a flex container (`display: flex`) and on its
/// items. Kept apart from the rest of [`Style`], and only where a first-party
/// page sets one, so untrusted documents' styles are as they were.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Flex {
    // The container's.
    /// `flex-direction`.
    pub direction: FlexDirection,
    /// `flex-wrap`: whether items wrap onto more lines (`wrap-reverse` too).
    pub wrap: bool,
    /// `justify-content`.
    pub justify: Justify,
    /// `align-items`.
    pub align_items: Align,
    /// `row-gap`, in CSS pixels.
    pub row_gap: f32,
    /// `column-gap`, in CSS pixels.
    pub column_gap: f32,
    // An item's.
    /// `flex-grow`: its share of the free space, from 0 to [`MAX_FLEX`].
    pub grow: f32,
    /// `flex-shrink`: its share of the overflow, from 0 to [`MAX_FLEX`].
    pub shrink: f32,
    /// `Auto` is `flex-basis: auto`: the item's width (or height), or its content's.
    pub basis: Length,
    /// `None` is `auto`: the container's `align-items`.
    pub align_self: Option<Align>,
}

impl Default for Flex {
    fn default() -> Flex {
        Flex {
            direction: FlexDirection::Row,
            wrap: false,
            justify: Justify::Start,
            align_items: Align::Stretch,
            row_gap: 0.0,
            column_gap: 0.0,
            grow: 0.0,
            shrink: 1.0,
            basis: Length::Auto,
            align_self: None,
        }
    }
}

/// `flex-direction`: which way a flex container's items go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum FlexDirection {
    /// Side by side, in order.
    Row,
    /// Side by side, in reverse order.
    RowReverse,
    /// Stacked, in order.
    Column,
    /// Stacked, in reverse order.
    ColumnReverse,
}

/// `justify-content`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Justify {
    /// Packed at the start.
    Start,
    /// Packed at the end.
    End,
    /// Packed in the middle.
    Center,
    /// Spread out, the first and last at the edges.
    SpaceBetween,
    /// Spread out, half a gap at each edge.
    SpaceAround,
    /// Spread out, a whole gap at each edge.
    SpaceEvenly,
}

/// `align-items` and `align-self`. `baseline` is taken as `flex-start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Align {
    /// Stretched across the line.
    Stretch,
    /// At the start.
    Start,
    /// At the end.
    End,
    /// In the middle.
    Center,
}

/// A typeface, from `font-family`: the first one named that there's a face for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Family {
    /// A sans-serif face; also what a list of unknown faces gets.
    Sans,
    /// A serif face.
    Serif,
    /// A monospace face.
    Mono,
    // The faces email names most, each drawn with a built-in font whose glyphs
    // are as wide as the named one's, so lines break and columns fit as the
    // sender saw them. Added after version 1 of the tree format, at the end.
    /// Arial or Helvetica (drawn with Liberation Sans).
    Arial,
    /// Times or Times New Roman (Liberation Serif).
    Times,
    /// Courier or Courier New (Liberation Mono).
    Courier,
    /// Georgia (Gelasio).
    Georgia,
    /// Calibri (Carlito).
    Calibri,
    /// Cambria (Caladea).
    Cambria,
}

/// `line-height`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum LineHeight {
    /// `normal`: 1.2 times the font size.
    Normal,
    /// CSS pixels.
    Px(f32),
    /// A multiple of the font size.
    Factor(f32),
}

/// `text-align`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TextAlign {
    /// `start` (or `end`): left, or right in right-to-left text.
    Start,
    /// `left`.
    Left,
    /// `right`.
    Right,
    /// `center`.
    Center,
    /// `justify`.
    Justify,
}

/// `vertical-align`, of an inline box or a table cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum VerticalAlign {
    /// `baseline`.
    Baseline,
    /// `top` (or `text-top`).
    Top,
    /// `middle`.
    Middle,
    /// `bottom` (or `text-bottom`).
    Bottom,
    /// `sub`: lowered, as a subscript.
    Sub,
    /// `super`: raised, as a superscript.
    Super,
}

/// How a text decoration's lines are drawn (`text-decoration-style`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum DecorationStyle {
    /// One line.
    Solid,
    /// Two lines.
    Double,
    /// Dots.
    Dotted,
    /// Dashes.
    Dashed,
    /// Drawn as a solid line: a wave is a curve layout's paints don't have.
    Wavy,
}

/// What a line too wide for a box that clips its overflow shows at its end
/// (`text-overflow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TextOverflow {
    /// Cut off at the box's edge.
    Clip,
    /// Ended with "…" where it fits.
    Ellipsis,
}

/// `text-transform`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TextTransform {
    /// As written.
    None,
    /// Upper case.
    Uppercase,
    /// Lower case.
    Lowercase,
    /// Each word's first letter in upper case.
    Capitalize,
}

/// `white-space`: whether spaces collapse and lines wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum WhiteSpace {
    /// Spaces collapse; lines wrap.
    Normal,
    /// Spaces collapse; lines don't wrap.
    NoWrap,
    /// Spaces and line breaks kept; lines don't wrap.
    Pre,
    /// Spaces and line breaks kept; lines wrap (`break-spaces` too).
    PreWrap,
    /// Spaces collapse, line breaks kept; lines wrap.
    PreLine,
}

/// Where a word too long for its line may break (`overflow-wrap`, or
/// `word-wrap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum OverflowWrap {
    /// Never: it overflows its line.
    Normal,
    /// Between any two letters, when it doesn't fit on a line of its own.
    BreakWord,
    /// The same, and its narrowest is one letter, so a box that shrinks to
    /// fit its content can be that narrow.
    Anywhere,
}

/// Which side a box floats to (`float`), or which floats a box goes below
/// (`clear`): `Both` is only a clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Side {
    /// Neither.
    None,
    /// The left.
    Left,
    /// The right.
    Right,
    /// Both sides (only for `clear`).
    Both,
}

/// `background-size`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum BackgroundSize {
    /// The picture's own size.
    Auto,
    /// As small as covers the box.
    Cover,
    /// As large as fits in it.
    Contain,
    /// A width and height, either `Auto` (from the other, by the picture's
    /// proportions).
    Size(Length, Length),
}

/// `list-style-type`: a list item's marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum ListStyle {
    /// No marker.
    None,
    /// A filled circle.
    Disc,
    /// A hollow circle.
    Circle,
    /// A filled square.
    Square,
    /// 1., 2., 3.
    Decimal,
    /// a., b., c.
    LowerAlpha,
    /// A., B., C.
    UpperAlpha,
    /// i., ii., iii.
    LowerRoman,
    /// I., II., III.
    UpperRoman,
}

/// A border's `border-style`: `double`, `groove`, `ridge`, `inset` and `outset` are drawn `Solid`, `hidden` is `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum BorderStyle {
    /// No border.
    None,
    /// One line.
    Solid,
    /// Dashes.
    Dashed,
    /// Dots.
    Dotted,
}

/// One side's border.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Border {
    /// `border-width`, in CSS pixels, from 0 to [`MAX_BORDER`].
    pub width: f32,
    /// `border-style`.
    pub style: BorderStyle,
    /// `None` is `currentcolor` until the style is finished.
    pub color: Option<Rgba>,
}

impl Border {
    /// No border: CSS's initial `medium none` (3 pixels, not drawn).
    pub const NONE: Border = Border { width: 3.0, style: BorderStyle::None, color: None };

    /// The width that's drawn: none when the style is none.
    pub fn used_width(&self) -> f32 {
        if self.style == BorderStyle::None { 0.0 } else { self.width }
    }
}

/// Sides in CSS order: top, right, bottom, left.
pub type Sides<T> = [T; 4];

/// Serialized with only what differs from [`Style::default`]: a document has
/// thousands of styles, most of them mostly initial values.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Style {
    /// `display`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::display"))]
    pub display: Display,
    /// `color`: the text's colour.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::color"))]
    pub color: Rgba,
    /// `background-color`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::background"))]
    pub background: Rgba,
    /// A `background-image` in this band. The picture itself is the box's
    /// first child: an image node marked as its background.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::background_image"))]
    pub background_image: bool,
    /// `background-size`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::background_size"))]
    pub background_size: BackgroundSize,
    /// Across and down, from the padding box's top left: a percentage puts
    /// that point of the picture at that point of the box.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::background_position"))]
    pub background_position: [Length; 2],
    /// Repeated across, and down.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::background_repeat"))]
    pub background_repeat: [bool; 2],
    /// `font-family`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::family"))]
    pub family: Family,
    /// `font-size`, in CSS pixels, from [`MIN_FONT_SIZE`] to [`MAX_FONT_SIZE`].
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::font_size"))]
    pub font_size: f32,
    /// `font-weight`: 1 to 1000, 400 normal and 700 bold.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::font_weight"))]
    pub font_weight: u16,
    /// `font-style: italic` (or `oblique`).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::italic"))]
    pub italic: bool,
    /// `line-height`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::line_height"))]
    pub line_height: LineHeight,
    /// `letter-spacing`, in CSS pixels: added between letters; may be negative.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::letter_spacing"))]
    pub letter_spacing: f32,
    /// `text-align`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::text_align"))]
    pub text_align: TextAlign,
    /// `vertical-align`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::vertical_align"))]
    pub vertical_align: VerticalAlign,
    /// `text-decoration-line`: `underline`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::underline"))]
    pub underline: bool,
    /// `text-decoration-line`: `line-through`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::line_through"))]
    pub line_through: bool,
    /// `text-decoration-line`: `overline`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::overline"))]
    pub overline: bool,
    /// The decoration lines' colour; `None` is the text's own (`currentcolor`).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::decoration_color"))]
    pub decoration_color: Option<Rgba>,
    /// `text-decoration-style`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::decoration_style"))]
    pub decoration_style: DecorationStyle,
    /// `text-transform`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::text_transform"))]
    pub text_transform: TextTransform,
    /// Not inherited: it applies to the lines of the box that sets it, with
    /// `overflow_hidden` (#804).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::text_overflow"))]
    pub text_overflow: TextOverflow,
    /// `white-space`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::white_space"))]
    pub white_space: WhiteSpace,
    /// Break-word to begin with, not CSS's `normal`: mail clients set it on
    /// a message (Apple Mail does), as one long address would otherwise
    /// make a whole email wider than its pane.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::overflow_wrap"))]
    pub overflow_wrap: OverflowWrap,
    /// `word-break: break-all`: a line breaks between any two letters, to
    /// fill it.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::break_all"))]
    pub break_all: bool,
    /// `text-indent`: how far a block's first line is indented.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::text_indent"))]
    pub text_indent: Length,
    /// `margin`: top, right, bottom, left. `Auto` is `auto`; may be negative.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::margin"))]
    pub margin: Sides<Length>,
    /// `padding`: top, right, bottom, left; never negative, never `Auto`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::padding"))]
    pub padding: Sides<Length>,
    /// `border`: top, right, bottom, left.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::border"))]
    pub border: Sides<Border>,
    /// `border-radius`, in CSS pixels: one radius for every corner.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::border_radius"))]
    pub border_radius: f32,
    /// `width`: of the content box. `Auto` is `auto`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::width"))]
    pub width: Length,
    /// `height`: of the content box. `Auto` is `auto`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::height"))]
    pub height: Length,
    /// `min-width`. `Auto` is `0`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::min_width"))]
    pub min_width: Length,
    /// `Auto` is `none`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::max_width"))]
    pub max_width: Length,
    /// `Auto` is `0`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::min_height"))]
    pub min_height: Length,
    /// `Auto` is `none`. With `overflow: hidden`, `max-height: 0` hides an
    /// email's preheader.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::max_height"))]
    pub max_height: Length,
    /// `list-style-type`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::list_style"))]
    pub list_style: ListStyle,
    /// `visibility`: false for `hidden` (or `collapse`): laid out, but not drawn.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::visible"))]
    pub visible: bool,
    /// `overflow` (or `overflow-x`, `-y`) other than `visible`: its content is cut to the box.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::overflow_hidden"))]
    pub overflow_hidden: bool,
    /// `float`: `None`, `Left` or `Right`. From HTML's `align` on a picture
    /// or a table too.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::float"))]
    pub float: Side,
    /// `clear`: which floats it goes below.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::clear"))]
    pub clear: Side,
    /// `opacity`, from 0 (unseen) to 1.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::opacity"))]
    pub opacity: f32,
    /// `border-collapse: collapse`: neighbouring cells share their borders.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::border_collapse"))]
    pub border_collapse: bool,
    /// `border-spacing`, in CSS pixels: the room between a table's cells.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::border_spacing"))]
    pub border_spacing: f32,
    /// `direction: rtl`: right-to-left.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "initial::rtl"))]
    pub rtl: bool,
    /// Flexbox's properties, only where a first-party page sets one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub flex: Option<Box<Flex>>,
}

/// Whether each of a style's fields has its initial value, to leave it out.
#[cfg(feature = "serde")]
mod initial {
    use super::*;

    fn style() -> &'static Style {
        static INITIAL: std::sync::OnceLock<Style> = std::sync::OnceLock::new();
        INITIAL.get_or_init(Style::default)
    }

    pub fn display(v: &Display) -> bool {
        *v == style().display
    }
    pub fn color(v: &Rgba) -> bool {
        *v == style().color
    }
    pub fn background(v: &Rgba) -> bool {
        *v == style().background
    }
    pub fn background_image(v: &bool) -> bool {
        *v == style().background_image
    }
    pub fn background_size(v: &BackgroundSize) -> bool {
        *v == style().background_size
    }
    pub fn background_position(v: &[Length; 2]) -> bool {
        *v == style().background_position
    }
    pub fn background_repeat(v: &[bool; 2]) -> bool {
        *v == style().background_repeat
    }
    pub fn family(v: &Family) -> bool {
        *v == style().family
    }
    pub fn font_size(v: &f32) -> bool {
        *v == style().font_size
    }
    pub fn font_weight(v: &u16) -> bool {
        *v == style().font_weight
    }
    pub fn italic(v: &bool) -> bool {
        *v == style().italic
    }
    pub fn line_height(v: &LineHeight) -> bool {
        *v == style().line_height
    }
    pub fn letter_spacing(v: &f32) -> bool {
        *v == style().letter_spacing
    }
    pub fn text_align(v: &TextAlign) -> bool {
        *v == style().text_align
    }
    pub fn vertical_align(v: &VerticalAlign) -> bool {
        *v == style().vertical_align
    }
    pub fn underline(v: &bool) -> bool {
        *v == style().underline
    }
    pub fn line_through(v: &bool) -> bool {
        *v == style().line_through
    }
    pub fn overline(v: &bool) -> bool {
        *v == style().overline
    }
    pub fn decoration_color(v: &Option<Rgba>) -> bool {
        *v == style().decoration_color
    }
    pub fn decoration_style(v: &DecorationStyle) -> bool {
        *v == style().decoration_style
    }
    pub fn text_overflow(v: &TextOverflow) -> bool {
        *v == style().text_overflow
    }
    pub fn text_transform(v: &TextTransform) -> bool {
        *v == style().text_transform
    }
    pub fn white_space(v: &WhiteSpace) -> bool {
        *v == style().white_space
    }
    pub fn overflow_wrap(v: &OverflowWrap) -> bool {
        *v == style().overflow_wrap
    }
    pub fn break_all(v: &bool) -> bool {
        *v == style().break_all
    }
    pub fn text_indent(v: &Length) -> bool {
        *v == style().text_indent
    }
    pub fn margin(v: &Sides<Length>) -> bool {
        *v == style().margin
    }
    pub fn padding(v: &Sides<Length>) -> bool {
        *v == style().padding
    }
    pub fn border(v: &Sides<Border>) -> bool {
        *v == style().border
    }
    pub fn border_radius(v: &f32) -> bool {
        *v == style().border_radius
    }
    pub fn width(v: &Length) -> bool {
        *v == style().width
    }
    pub fn height(v: &Length) -> bool {
        *v == style().height
    }
    pub fn min_width(v: &Length) -> bool {
        *v == style().min_width
    }
    pub fn max_width(v: &Length) -> bool {
        *v == style().max_width
    }
    pub fn min_height(v: &Length) -> bool {
        *v == style().min_height
    }
    pub fn max_height(v: &Length) -> bool {
        *v == style().max_height
    }
    pub fn list_style(v: &ListStyle) -> bool {
        *v == style().list_style
    }
    pub fn visible(v: &bool) -> bool {
        *v == style().visible
    }
    pub fn overflow_hidden(v: &bool) -> bool {
        *v == style().overflow_hidden
    }
    pub fn float(v: &Side) -> bool {
        *v == style().float
    }
    pub fn clear(v: &Side) -> bool {
        *v == style().clear
    }
    pub fn opacity(v: &f32) -> bool {
        *v == style().opacity
    }
    pub fn border_collapse(v: &bool) -> bool {
        *v == style().border_collapse
    }
    pub fn border_spacing(v: &f32) -> bool {
        *v == style().border_spacing
    }
    pub fn rtl(v: &bool) -> bool {
        *v == style().rtl
    }
}

impl Default for Style {
    /// The root's style before any rule: CSS's initial values, with the
    /// browser's 16 px text.
    fn default() -> Style {
        Style {
            display: Display::Inline,
            color: Rgba::BLACK,
            background: Rgba::TRANSPARENT,
            background_image: false,
            background_size: BackgroundSize::Auto,
            background_position: [Length::Percent(0.0); 2],
            background_repeat: [true; 2],
            family: Family::Serif,
            font_size: 16.0,
            font_weight: 400,
            italic: false,
            line_height: LineHeight::Normal,
            letter_spacing: 0.0,
            text_align: TextAlign::Start,
            vertical_align: VerticalAlign::Baseline,
            underline: false,
            line_through: false,
            overline: false,
            decoration_color: None,
            decoration_style: DecorationStyle::Solid,
            text_overflow: TextOverflow::Clip,
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            overflow_wrap: OverflowWrap::BreakWord,
            break_all: false,
            text_indent: Length::Px(0.0),
            margin: [Length::Px(0.0); 4],
            padding: [Length::Px(0.0); 4],
            border: [Border::NONE; 4],
            border_radius: 0.0,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            min_height: Length::Auto,
            max_height: Length::Auto,
            list_style: ListStyle::Disc,
            visible: true,
            overflow_hidden: false,
            float: Side::None,
            clear: Side::None,
            opacity: 1.0,
            border_collapse: false,
            border_spacing: 2.0,
            rtl: false,
            flex: None,
        }
    }
}

/// The largest `flex-grow` or `flex-shrink`.
pub const MAX_FLEX: f32 = 1000.0;

/// The largest percentage a length may be, either way, as normalizing keeps it.
pub const MAX_PERCENT: f32 = 1000.0;

/// The thickest a border may be.
pub const MAX_BORDER: f32 = 100.0;

/// The largest unitless `line-height`.
pub const MAX_LINE_FACTOR: f32 = 10.0;

impl Style {
    /// Checks that every value is one normalizing could have made: finite,
    /// and within the ranges it clamps to. A tree from another process
    /// ([`crate::Doc::validate`]) could hold anything, and layout relies on
    /// these (a negative padding would make a negative height).
    pub fn check(&self) -> Result<(), String> {
        let within = |what: &str, v: f32, range: std::ops::RangeInclusive<f32>| {
            if v.is_finite() && range.contains(&v) { Ok(()) } else { Err(format!("{what} {v}")) }
        };
        let length = |what: &str, l: Length, least: f32| match l {
            Length::Auto => Ok(()),
            Length::Px(v) => within(what, v, least..=MAX_LENGTH),
            Length::Percent(v) => within(what, v, least.max(-MAX_PERCENT)..=MAX_PERCENT),
        };
        within("font size", self.font_size, MIN_FONT_SIZE..=MAX_FONT_SIZE)?;
        within("letter spacing", self.letter_spacing, -MAX_LENGTH..=MAX_LENGTH)?;
        within("border radius", self.border_radius, 0.0..=MAX_LENGTH)?;
        within("opacity", self.opacity, 0.0..=1.0)?;
        within("border spacing", self.border_spacing, 0.0..=MAX_LENGTH)?;
        match self.line_height {
            LineHeight::Normal => {}
            LineHeight::Px(v) => within("line height", v, 0.0..=MAX_LENGTH)?,
            LineHeight::Factor(v) => within("line height", v, 0.0..=MAX_LINE_FACTOR)?,
        }
        length("text indent", self.text_indent, -MAX_LENGTH)?;
        if let Some(f) = &self.flex {
            within("flex grow", f.grow, 0.0..=MAX_FLEX)?;
            within("flex shrink", f.shrink, 0.0..=MAX_FLEX)?;
            within("row gap", f.row_gap, 0.0..=MAX_LENGTH)?;
            within("column gap", f.column_gap, 0.0..=MAX_LENGTH)?;
            length("flex basis", f.basis, 0.0)?;
        }
        for l in [self.width, self.height, self.min_width, self.max_width, self.min_height, self.max_height] {
            length("size", l, 0.0)?;
        }
        if let BackgroundSize::Size(w, h) = self.background_size {
            length("background size", w, 0.0)?;
            length("background size", h, 0.0)?;
        }
        for l in self.background_position {
            length("background position", l, -MAX_LENGTH)?;
        }
        for i in 0..4 {
            length("margin", self.margin[i], -MAX_LENGTH)?;
            length("padding", self.padding[i], 0.0)?;
            within("border width", self.border[i].width, 0.0..=MAX_BORDER)?;
        }
        Ok(())
    }

    /// A child's style before its own rules: the inherited properties copied,
    /// the rest at their initial values.
    pub fn inherit(&self) -> Style {
        let init = Style::default();
        Style {
            color: self.color,
            family: self.family,
            font_size: self.font_size,
            font_weight: self.font_weight,
            italic: self.italic,
            line_height: self.line_height,
            letter_spacing: self.letter_spacing,
            text_align: self.text_align,
            // Decorations aren't inherited in CSS, but they're drawn through
            // every inline box inside, which comes to the same for text.
            underline: self.underline,
            line_through: self.line_through,
            overline: self.overline,
            decoration_color: self.decoration_color,
            decoration_style: self.decoration_style,
            text_transform: self.text_transform,
            white_space: self.white_space,
            overflow_wrap: self.overflow_wrap,
            break_all: self.break_all,
            text_indent: self.text_indent,
            list_style: self.list_style,
            visible: self.visible,
            border_collapse: self.border_collapse,
            border_spacing: self.border_spacing,
            rtl: self.rtl,
            ..init
        }
    }

    /// Resolves what waits on the rest of the style (`currentcolor` borders).
    pub fn finish(&mut self) {
        for b in &mut self.border {
            if b.used_width() <= 0.0 {
                // Nothing drawn: all such borders are alike, so styles that
                // differ only in them are one.
                *b = Border::NONE;
            } else if b.color.is_none() {
                b.color = Some(self.color);
            }
        }
    }

    /// Whether this style has what only first-party pages get (flexbox).
    pub fn first_party_only(&self) -> bool {
        self.display == Display::Flex || self.flex.is_some()
    }

    /// This style as untrusted content gets it: a flex container is a block.
    pub fn untrusted(&mut self) {
        if self.display == Display::Flex {
            self.display = Display::Block;
        }
        self.flex = None;
    }

    /// Whether its box is block-level: anything but `inline`, `inline-block` and `none`.
    pub fn is_block_level(&self) -> bool {
        !matches!(self.display, Display::Inline | Display::InlineBlock | Display::None)
    }

    /// Applies one declaration. `parent_size` is the parent's font size, for
    /// `em` in `font-size` and for percentages of it. Unknown properties and
    /// values that don't parse change nothing.
    pub fn apply(&mut self, name: &str, value: &str, parent_size: f32) {
        let v = value.trim();
        let lower = v.to_ascii_lowercase();
        let lower = lower.as_str();
        if matches!(lower, "inherit" | "initial" | "unset" | "revert") {
            return;
        }
        let size = self.font_size;
        match name {
            "display" => {
                if let Some(d) = display(lower) {
                    self.display = d;
                }
            }
            "color" => set(&mut self.color, color::parse(v)),
            "background-color" => set(&mut self.background, color::parse(v)),
            "background" => {
                if lower == "none" {
                    self.background = Rgba::TRANSPARENT;
                } else if let Some(c) = tokens(v).find_map(color::parse) {
                    self.background = c;
                }
                // The shorthand sets the picture's properties too, to their
                // initial values where it doesn't give them.
                self.background_image = tokens(v).any(|t| url_of(t).is_some());
                // `position / size`: the slash outside `url(…)`, which may
                // have slashes of its own.
                let (mut at, mut sized) = (Vec::new(), String::new());
                for t in tokens(lower) {
                    if !sized.is_empty() || (t.contains('/') && !t.contains('(')) {
                        let (before, after) = t.split_once('/').unwrap_or(("", t));
                        if sized.is_empty() {
                            if !before.is_empty() {
                                at.push(before);
                            }
                            sized.push(' ');
                        }
                        sized.push_str(after);
                        sized.push(' ');
                    } else {
                        at.push(t);
                    }
                }
                self.background_repeat = at.iter().copied().find_map(repeat).unwrap_or([true; 2]);
                self.background_position = position(at.iter().copied(), |t: &str| length(t, size))
                    .unwrap_or([Length::Percent(0.0); 2]);
                self.background_size =
                    background_size(&sized, |t: &str| dimension(t, size)).unwrap_or(BackgroundSize::Auto);
            }
            "background-image" => self.background_image = tokens(v).any(|t| url_of(t).is_some()),
            "background-repeat" => set(&mut self.background_repeat, tokens(lower).find_map(repeat)),
            "background-position" => {
                set(&mut self.background_position, position(tokens(lower), |t: &str| length(t, size)))
            }
            "background-size" => {
                set(&mut self.background_size, background_size(lower, |t: &str| dimension(t, size)))
            }
            "font-family" => self.family = family(lower),
            "font-size" => set(&mut self.font_size, font_size(lower, parent_size)),
            "font-weight" => {
                let w = weight(lower, self.font_weight);
                set(&mut self.font_weight, w)
            }
            "font-style" => self.italic = matches!(lower, "italic" | "oblique"),
            "font" => self.font_shorthand(lower, parent_size),
            "line-height" => set(&mut self.line_height, line_height(lower, size)),
            "letter-spacing" => {
                set(&mut self.letter_spacing, if lower == "normal" { Some(0.0) } else { px(lower, size) })
            }
            "text-align" => set(&mut self.text_align, text_align(lower)),
            "vertical-align" => set(&mut self.vertical_align, vertical_align(lower)),
            "text-decoration" | "text-decoration-line" => {
                if tokens(lower).any(|t| t == "none") {
                    (self.underline, self.line_through, self.overline) = (false, false, false);
                }
                for t in tokens(lower) {
                    match t {
                        "underline" => self.underline = true,
                        "line-through" => self.line_through = true,
                        "overline" => self.overline = true,
                        _ => {}
                    }
                }
                // The shorthand sets the lines' colour and style too: what it
                // leaves out goes back to the text's colour, solid. (Lines
                // are carried down to children as one set, so a child's
                // decoration restyles its parent's lines under its text.)
                if name == "text-decoration" {
                    self.decoration_style =
                        tokens(lower).find_map(decoration_style).unwrap_or(DecorationStyle::Solid);
                    self.decoration_color = tokens(v)
                        .filter(|t| !is_decoration_word(t))
                        .find_map(decoration_color)
                        .unwrap_or(None);
                }
            }
            "text-decoration-color" => set(&mut self.decoration_color, decoration_color(v)),
            "text-decoration-style" => set(&mut self.decoration_style, decoration_style(lower)),
            "text-overflow" => set(
                &mut self.text_overflow,
                match lower {
                    "clip" => Some(TextOverflow::Clip),
                    "ellipsis" => Some(TextOverflow::Ellipsis),
                    _ => None,
                },
            ),
            "text-transform" => set(
                &mut self.text_transform,
                match lower {
                    "none" => Some(TextTransform::None),
                    "uppercase" => Some(TextTransform::Uppercase),
                    "lowercase" => Some(TextTransform::Lowercase),
                    "capitalize" => Some(TextTransform::Capitalize),
                    _ => None,
                },
            ),
            "white-space" => set(
                &mut self.white_space,
                match lower {
                    "normal" => Some(WhiteSpace::Normal),
                    "nowrap" => Some(WhiteSpace::NoWrap),
                    "pre" => Some(WhiteSpace::Pre),
                    "pre-wrap" | "break-spaces" => Some(WhiteSpace::PreWrap),
                    "pre-line" => Some(WhiteSpace::PreLine),
                    _ => None,
                },
            ),
            "overflow-wrap" | "word-wrap" => set(
                &mut self.overflow_wrap,
                match lower {
                    "normal" => Some(OverflowWrap::Normal),
                    "break-word" => Some(OverflowWrap::BreakWord),
                    "anywhere" => Some(OverflowWrap::Anywhere),
                    _ => None,
                },
            ),
            // `break-word` is `normal` with `overflow-wrap: anywhere` (CSS
            // Text 3); `keep-all` only differs in Chinese, Japanese and
            // Korean text, which isn't broken between letters here anyway.
            "word-break" => match lower {
                "normal" | "keep-all" => self.break_all = false,
                "break-all" => self.break_all = true,
                "break-word" => {
                    self.break_all = false;
                    self.overflow_wrap = OverflowWrap::Anywhere;
                }
                _ => {}
            },
            "text-indent" => set(&mut self.text_indent, length(lower, size)),
            "margin" => self.margin = sides(lower, size, true).unwrap_or(self.margin),
            "padding" => self.padding = sides(lower, size, false).unwrap_or(self.padding),
            "border" => {
                let b = border(lower, size);
                if let Some(b) = b {
                    self.border = [b; 4];
                }
            }
            "border-width" => {
                if let Some(w) = four(lower, |t| border_width(t, size)) {
                    for (b, w) in self.border.iter_mut().zip(w) {
                        b.width = w;
                    }
                }
            }
            "border-style" => {
                if let Some(s) = four(lower, border_style) {
                    for (b, s) in self.border.iter_mut().zip(s) {
                        b.style = s;
                    }
                }
            }
            "border-color" => {
                if let Some(c) = four(v, color::parse) {
                    for (b, c) in self.border.iter_mut().zip(c) {
                        b.color = Some(c);
                    }
                }
            }
            "border-radius" => {
                if let Some(r) = tokens(lower).next().and_then(|t| px(t, size)) {
                    self.border_radius = r.max(0.0);
                }
            }
            "width" => set(&mut self.width, dimension(lower, size)),
            "height" => set(&mut self.height, dimension(lower, size)),
            "min-width" => set(&mut self.min_width, dimension(lower, size)),
            "max-width" => set(
                &mut self.max_width,
                if lower == "none" { Some(Length::Auto) } else { dimension(lower, size) },
            ),
            "min-height" => set(&mut self.min_height, dimension(lower, size)),
            "max-height" => set(
                &mut self.max_height,
                if lower == "none" { Some(Length::Auto) } else { dimension(lower, size) },
            ),
            "list-style-type" => set(&mut self.list_style, list_style(lower)),
            "list-style" => {
                if let Some(s) = tokens(lower).find_map(list_style) {
                    self.list_style = s;
                }
            }
            "visibility" => self.visible = lower == "visible",
            "overflow" | "overflow-x" | "overflow-y" => self.overflow_hidden = lower != "visible",
            "float" => set(
                &mut self.float,
                match lower {
                    "none" => Some(Side::None),
                    "left" => Some(Side::Left),
                    "right" => Some(Side::Right),
                    _ => None,
                },
            ),
            "clear" => set(
                &mut self.clear,
                match lower {
                    "none" => Some(Side::None),
                    "left" => Some(Side::Left),
                    "right" => Some(Side::Right),
                    "both" => Some(Side::Both),
                    _ => None,
                },
            ),
            "opacity" => {
                if let Some(o) = number(lower) {
                    self.opacity = o.clamp(0.0, 1.0);
                }
            }
            "border-collapse" => self.border_collapse = lower == "collapse",
            "border-spacing" => {
                if let Some(s) = tokens(lower).next().and_then(|t| px(t, size)) {
                    self.border_spacing = s.max(0.0);
                }
            }
            "direction" => self.rtl = lower == "rtl",
            _ => self.apply_side(name, lower, v, size),
        }
    }

    /// [`Style::apply`], with what first-party documents get besides:
    /// flexbox. Anything else goes to `apply`.
    pub fn apply_first_party(&mut self, name: &str, value: &str, parent_size: f32) {
        let lower = value.trim().to_ascii_lowercase();
        let lower = lower.as_str();
        if matches!(lower, "inherit" | "initial" | "unset" | "revert") {
            return;
        }
        let size = self.font_size;
        fn flex(s: &mut Style) -> &mut Flex {
            s.flex.get_or_insert_with(Default::default)
        }
        let gap = |t: &str| px(t, size).filter(|g| *g >= 0.0);
        match name {
            "display" if lower == "flex" => {
                self.display = Display::Flex;
                flex(self);
            }
            "flex-direction" => {
                let d = match lower {
                    "row" => FlexDirection::Row,
                    "row-reverse" => FlexDirection::RowReverse,
                    "column" => FlexDirection::Column,
                    "column-reverse" => FlexDirection::ColumnReverse,
                    _ => return,
                };
                flex(self).direction = d;
            }
            "flex-wrap" => match lower {
                "wrap" | "wrap-reverse" => flex(self).wrap = true,
                "nowrap" => flex(self).wrap = false,
                _ => {}
            },
            "flex-flow" => {
                for t in tokens(lower) {
                    self.apply_first_party(
                        if t.contains("wrap") { "flex-wrap" } else { "flex-direction" },
                        t,
                        parent_size,
                    );
                }
            }
            "justify-content" => {
                let j = match lower {
                    "flex-start" | "start" | "left" | "normal" => Justify::Start,
                    "flex-end" | "end" | "right" => Justify::End,
                    "center" => Justify::Center,
                    "space-between" => Justify::SpaceBetween,
                    "space-around" => Justify::SpaceAround,
                    "space-evenly" => Justify::SpaceEvenly,
                    _ => return,
                };
                flex(self).justify = j;
            }
            "align-items" => {
                if let Some(a) = align(lower) {
                    flex(self).align_items = a;
                }
            }
            "align-self" => {
                if lower == "auto" {
                    flex(self).align_self = None;
                } else if let Some(a) = align(lower) {
                    flex(self).align_self = Some(a);
                }
            }
            "gap" => {
                let mut t = tokens(lower);
                let Some(row) = t.next().and_then(gap) else { return };
                let column = match t.next() {
                    Some(c) => match gap(c) {
                        Some(c) => c,
                        None => return,
                    },
                    None => row,
                };
                let f = flex(self);
                (f.row_gap, f.column_gap) = (row, column);
            }
            "row-gap" => {
                if let Some(g) = gap(lower) {
                    flex(self).row_gap = g;
                }
            }
            "column-gap" => {
                if let Some(g) = gap(lower) {
                    flex(self).column_gap = g;
                }
            }
            "flex-grow" => {
                if let Some(g) = number(lower).filter(|g| *g >= 0.0) {
                    flex(self).grow = g.min(MAX_FLEX);
                }
            }
            "flex-shrink" => {
                if let Some(g) = number(lower).filter(|g| *g >= 0.0) {
                    flex(self).shrink = g.min(MAX_FLEX);
                }
            }
            "flex-basis" => {
                let b = if matches!(lower, "auto" | "content") {
                    Some(Length::Auto)
                } else {
                    dimension(lower, size)
                };
                if let Some(b) = b {
                    flex(self).basis = b;
                }
            }
            "flex" => {
                // `none`, `auto`, or up to a grow, a shrink and a basis.
                let (grow, shrink, basis) = match lower {
                    "none" => (0.0, 0.0, Length::Auto),
                    "auto" => (1.0, 1.0, Length::Auto),
                    _ => {
                        let mut numbers = Vec::new();
                        let mut basis = None;
                        for t in tokens(lower) {
                            match number(t) {
                                Some(n) if basis.is_none() && numbers.len() < 2 && n >= 0.0 => {
                                    numbers.push(n)
                                }
                                _ => match dimension(t, size).or((t == "auto").then_some(Length::Auto)) {
                                    Some(b) if basis.is_none() => basis = Some(b),
                                    _ => return,
                                },
                            }
                        }
                        match (numbers.as_slice(), basis) {
                            ([], None) => return,
                            // `flex: 1` is `1 1 0`.
                            (n, None) => (n[0], n.get(1).copied().unwrap_or(1.0), Length::Px(0.0)),
                            ([], Some(b)) => (1.0, 1.0, b),
                            (n, Some(b)) => (n[0], n.get(1).copied().unwrap_or(1.0), b),
                        }
                    }
                };
                let f = flex(self);
                (f.grow, f.shrink, f.basis) = (grow.min(MAX_FLEX), shrink.min(MAX_FLEX), basis);
            }
            _ => self.apply(name, value, parent_size),
        }
    }

    /// The per-side longhands: `margin-top`, `border-left-color`, ...
    fn apply_side(&mut self, name: &str, lower: &str, original: &str, size: f32) {
        let rtl = self.rtl;
        let side = |s: &str| match s {
            "top" => Some(0),
            "right" => Some(1),
            "bottom" => Some(2),
            "left" => Some(3),
            // Logical sides, by the direction set so far (`direction` is
            // applied before the rest).
            "inline-start" => Some(if rtl { 1 } else { 3 }),
            "inline-end" => Some(if rtl { 3 } else { 1 }),
            _ => None,
        };
        if let Some(rest) = name.strip_prefix("margin-") {
            if let (Some(i), Some(l)) = (side(rest), length(lower, size)) {
                self.margin[i] = l;
            }
        } else if let Some(rest) = name.strip_prefix("padding-") {
            if let (Some(i), Some(l)) = (side(rest), length(lower, size)) {
                self.padding[i] = nonnegative(l);
            }
        } else if let Some(rest) = name.strip_prefix("border-") {
            let (s, part) = rest.split_once('-').unwrap_or((rest, ""));
            let Some(i) = side(s) else { return };
            match part {
                "" => {
                    if let Some(b) = border(lower, size) {
                        self.border[i] = b;
                    }
                }
                "width" => set(&mut self.border[i].width, border_width(lower, size)),
                "style" => set(&mut self.border[i].style, border_style(lower)),
                "color" => {
                    if let Some(c) = color::parse(original) {
                        self.border[i].color = Some(c);
                    }
                }
                _ => {}
            }
        }
    }

    /// `font: [style] [weight] size[/line-height] family`.
    fn font_shorthand(&mut self, lower: &str, parent_size: f32) {
        let words: Vec<&str> = lower.split_whitespace().collect();
        let Some(at) =
            words.iter().position(|w| font_size(w.split('/').next().unwrap_or(""), parent_size).is_some())
        else {
            return;
        };
        let mut italic = false;
        let mut weight_value = 400;
        for w in &words[..at] {
            match *w {
                "italic" | "oblique" => italic = true,
                "normal" | "small-caps" => {}
                w => match weight(w, self.font_weight) {
                    Some(n) => weight_value = n,
                    None => return,
                },
            }
        }
        let (size_word, lh) = match words[at].split_once('/') {
            Some((s, l)) => (s, Some(l)),
            None => (words[at], None),
        };
        let Some(size) = font_size(size_word, parent_size) else { return };
        self.italic = italic;
        self.font_weight = weight_value;
        self.font_size = size;
        self.line_height = lh.and_then(|l| line_height(l, size)).unwrap_or(LineHeight::Normal);
        let family_text = words[at + 1..].join(" ");
        if !family_text.is_empty() {
            self.family = family(&family_text);
        }
    }
}

/// The properties [`Style::apply`] reads; per-side longhands (`margin-top`,
/// `border-left-color`) are recognized by [`known_property`].
const PROPERTIES: &[&str] = &[
    "display",
    "color",
    "background-color",
    "background",
    "background-image",
    "background-repeat",
    "background-position",
    "background-size",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "font",
    "line-height",
    "letter-spacing",
    "text-align",
    "vertical-align",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-color",
    "text-decoration-style",
    "text-overflow",
    "text-transform",
    "white-space",
    "overflow-wrap",
    "word-wrap",
    "word-break",
    "text-indent",
    "margin",
    "padding",
    "border",
    "border-width",
    "border-style",
    "border-color",
    "border-radius",
    "width",
    "height",
    "min-width",
    "max-width",
    "min-height",
    "max-height",
    "list-style-type",
    "list-style",
    "visibility",
    "overflow",
    "float",
    "clear",
    "overflow-x",
    "overflow-y",
    "opacity",
    "border-collapse",
    "border-spacing",
    "direction",
];

/// Whether [`Style::apply`] reads property `name` at all.
pub fn known_property(name: &str) -> bool {
    const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
    if PROPERTIES.contains(&name) {
        return true;
    }
    if let Some(side) = name.strip_prefix("margin-").or_else(|| name.strip_prefix("padding-")) {
        return SIDES.contains(&side) || matches!(side, "inline-start" | "inline-end");
    }
    if let Some(rest) = name.strip_prefix("border-") {
        let (side, part) = rest.split_once('-').unwrap_or((rest, ""));
        return SIDES.contains(&side) && matches!(part, "" | "width" | "style" | "color");
    }
    false
}

/// What [`Style::apply`] makes of a declaration, for the dropped-feature census.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It changes the style (or would, from some other style).
    Applied,
    /// A property it doesn't read.
    UnknownProperty,
    /// A property it reads, with a value it can't use.
    UnusedValue,
    /// Used, but as something simpler: `display: flex` lays out as a block.
    Approximated,
}

/// Whether declaration `name: value` changes anything: tried on the initial
/// style and on one that differs from it in every property, so a value that
/// happens to equal one of them still shows up as used.
pub fn verdict(name: &str, value: &str) -> Verdict {
    static OTHER: std::sync::OnceLock<Style> = std::sync::OnceLock::new();
    if !known_property(name) {
        return Verdict::UnknownProperty;
    }
    let approximated = ["flex", "grid", "inline-flex", "inline-grid", "inline-table", "contents"];
    if name == "display" && approximated.contains(&value.trim().to_ascii_lowercase().as_str()) {
        return Verdict::Approximated;
    }
    let other = OTHER.get_or_init(|| {
        let mut s = Style::default();
        for (n, v) in [
            ("display", "inline-block"),
            ("color", "#123456"),
            ("background-color", "#654321"),
            ("background-image", "url(a.png)"),
            ("background-repeat", "no-repeat"),
            ("background-position", "center"),
            ("background-size", "cover"),
            ("font-family", "monospace"),
            ("font-size", "31px"),
            ("font-weight", "900"),
            ("font-style", "italic"),
            ("line-height", "3.3"),
            ("letter-spacing", "3px"),
            ("text-align", "justify"),
            ("vertical-align", "super"),
            ("text-decoration", "underline overline line-through"),
            ("text-decoration-color", "red"),
            ("text-decoration-style", "dotted"),
            ("text-overflow", "ellipsis"),
            ("text-transform", "capitalize"),
            ("white-space", "pre-line"),
            ("overflow-wrap", "anywhere"),
            ("word-break", "break-all"),
            ("text-indent", "33px"),
            ("margin", "33px"),
            ("padding", "33px"),
            ("border", "3px dashed #222"),
            ("border-radius", "3px"),
            ("width", "333px"),
            ("height", "333px"),
            ("min-width", "33px"),
            ("max-width", "3333px"),
            ("min-height", "33px"),
            ("max-height", "3333px"),
            ("list-style-type", "upper-roman"),
            ("visibility", "hidden"),
            ("overflow", "hidden"),
            ("float", "left"),
            ("clear", "both"),
            ("opacity", "0.33"),
            ("border-collapse", "collapse"),
            ("border-spacing", "3px"),
            ("direction", "rtl"),
        ] {
            s.apply(n, v, 16.0);
        }
        s
    });
    for base in [&Style::default(), other] {
        let mut s = base.clone();
        s.apply(name, value, 16.0);
        if s != *base {
            return Verdict::Applied;
        }
    }
    Verdict::UnusedValue
}

/// A value's kind, for counting unused values together: a function's name
/// (`calc()`, `var()`, `url()`), a number's unit (`<number>vw`), or the first
/// keyword (`flex`).
pub fn value_class(value: &str) -> String {
    let v = value.trim().to_ascii_lowercase();
    if let Some(open) = v.find('(') {
        let name = v[..open].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).next().unwrap_or("");
        return format!("{name}()");
    }
    let first = v.split_whitespace().next().unwrap_or("");
    let numeric = first.trim_start_matches(['-', '+']).starts_with(|c: char| c.is_ascii_digit() || c == '.');
    if numeric {
        let unit: String = first.chars().skip_while(|c| !c.is_ascii_alphabetic() && *c != '%').collect();
        return format!("<number>{unit}");
    }
    first.chars().take(32).collect()
}

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(v) = value {
        *slot = v;
    }
}

/// Space-separated words, keeping functions such as `rgb(1, 2, 3)` whole.
/// A `background` or `background-image` value's picture, if it has one:
/// `Some(None)` where it sets none (`none`, a gradient, a colour alone).
/// `None` for any other property, or a value that keeps what was there.
pub fn background_url<'v>(name: &str, value: &'v str) -> Option<Option<&'v str>> {
    let keeps = |v: &str| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "inherit" | "initial" | "unset" | "revert")
    };
    match name {
        "background" | "background-image" if !keeps(value) => Some(tokens(value).find_map(url_of)),
        _ => None,
    }
}

/// `url(…)`'s address, unquoted.
fn url_of(t: &str) -> Option<&str> {
    t.get(..4).filter(|p| p.eq_ignore_ascii_case("url("))?;
    let rest = t[4..].strip_suffix(')')?.trim();
    let rest = rest
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| rest.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
        .unwrap_or(rest)
        .trim();
    (!rest.is_empty()).then_some(rest)
}

fn repeat(t: &str) -> Option<[bool; 2]> {
    match t {
        "repeat" => Some([true, true]),
        "no-repeat" => Some([false, false]),
        "repeat-x" => Some([true, false]),
        "repeat-y" => Some([false, true]),
        _ => None,
    }
}

/// `background-position` from its words: up to two, keywords or lengths.
/// With one, the other is `center`.
fn position<'v>(
    words: impl Iterator<Item = &'v str>,
    size: impl Fn(&str) -> Option<Length>,
) -> Option<[Length; 2]> {
    let (mut x, mut y) = (None, None);
    let mut lengths = Vec::new();
    let mut any = false;
    for w in words {
        match w {
            "left" => x = Some(Length::Percent(0.0)),
            "right" => x = Some(Length::Percent(100.0)),
            "top" => y = Some(Length::Percent(0.0)),
            "bottom" => y = Some(Length::Percent(100.0)),
            "center" => lengths.push(Length::Percent(50.0)),
            _ => match size(w) {
                Some(l) if l != Length::Auto => lengths.push(l),
                _ => continue,
            },
        }
        any = true;
    }
    if !any {
        return None;
    }
    let mut more = lengths.into_iter();
    let x = x.or_else(|| more.next());
    let y = y.or_else(|| more.next());
    Some([x.unwrap_or(Length::Percent(50.0)), y.unwrap_or(Length::Percent(50.0))])
}

fn background_size(v: &str, size: impl Fn(&str) -> Option<Length>) -> Option<BackgroundSize> {
    let mut words = tokens(v);
    let first = words.next()?;
    match first {
        "cover" => return Some(BackgroundSize::Cover),
        "contain" => return Some(BackgroundSize::Contain),
        _ => {}
    }
    let w = size(first)?;
    let h = words.next().map_or(Some(Length::Auto), &size)?;
    Some(if (w, h) == (Length::Auto, Length::Auto) {
        BackgroundSize::Auto
    } else {
        BackgroundSize::Size(w, h)
    })
}

fn tokens(v: &str) -> impl Iterator<Item = &str> {
    let mut rest = v.trim();
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let mut depth = 0;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                c if c.is_whitespace() && depth <= 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        let t = &rest[..end];
        rest = &rest[end..];
        Some(t)
    })
}

/// One to four values, expanded to four sides as CSS does.
fn four<T: Copy>(v: &str, parse: impl Fn(&str) -> Option<T>) -> Option<[T; 4]> {
    let vals: Option<Vec<T>> = tokens(v).map(&parse).collect();
    let vals = vals?;
    Some(match vals[..] {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

fn sides(v: &str, size: f32, auto_ok: bool) -> Option<Sides<Length>> {
    let s = four(v, |t| length(t, size))?;
    if !auto_ok && s.contains(&Length::Auto) {
        return None;
    }
    Some(if auto_ok { s } else { s.map(nonnegative) })
}

fn nonnegative(l: Length) -> Length {
    match l {
        Length::Px(p) => Length::Px(p.max(0.0)),
        Length::Percent(p) => Length::Percent(p.max(0.0)),
        Length::Auto => Length::Auto,
    }
}

fn number(v: &str) -> Option<f32> {
    let n: f32 = v.trim().parse().ok()?;
    n.is_finite().then_some(n)
}

/// A length in pixels; `em` is of the element's own font size.
pub fn px(v: &str, em: f32) -> Option<f32> {
    let (n, unit) = split_number(v)?;
    let px = match unit {
        "px" => n,
        "" if n == 0.0 => 0.0,
        "pt" => n * 4.0 / 3.0,
        "pc" => n * 16.0,
        "in" => n * 96.0,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        "em" => n * em,
        "rem" => n * 16.0,
        "ex" | "ch" => n * em * 0.5,
        _ => return None,
    };
    Some(px.clamp(-MAX_LENGTH, MAX_LENGTH))
}

/// A `width`, `height`, `min-width` or `max-width`: a [`length`] that isn't
/// negative, as CSS has no negative sizes (the declaration is ignored).
fn dimension(v: &str, em: f32) -> Option<Length> {
    length(v, em).filter(|l| !matches!(l, Length::Px(p) | Length::Percent(p) if *p < 0.0))
}

/// A length as CSS writes it: `auto`, a percentage, or a number with a unit
/// (`px`, `pt`, `em`, `rem` and so on) turned into CSS pixels. The `em`
/// argument is the font size one `em` stands for, in CSS pixels. `None` if
/// it doesn't parse.
pub fn length(v: &str, em: f32) -> Option<Length> {
    let v = v.trim();
    if v == "auto" {
        return Some(Length::Auto);
    }
    if let Some(p) = v.strip_suffix('%') {
        return number(p).map(|p| Length::Percent(p.clamp(-MAX_PERCENT, MAX_PERCENT)));
    }
    px(v, em).map(Length::Px)
}

/// A length as an HTML attribute writes it: `600`, `600px` or `50%`.
pub fn attr_length(v: &str) -> Option<Length> {
    let v = v.trim();
    if let Some(p) = v.strip_suffix('%') {
        return number(p).filter(|p| *p >= 0.0).map(|p| Length::Percent(p.min(MAX_PERCENT)));
    }
    let (n, unit) = split_number(v)?;
    (n >= 0.0 && matches!(unit, "" | "px")).then(|| Length::Px(n.min(MAX_LENGTH)))
}

fn font_size(v: &str, parent: f32) -> Option<f32> {
    let px = match v {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        v => match v.strip_suffix('%') {
            Some(p) => number(p)? / 100.0 * parent,
            None => px(v, parent)?,
        },
    };
    (px > 0.0).then(|| px.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE))
}

fn weight(v: &str, parent: u16) -> Option<u16> {
    Some(match v {
        "normal" => 400,
        "bold" => 700,
        "bolder" => (parent + 300).min(900),
        "lighter" => parent.saturating_sub(300).max(100),
        v => {
            let n = number(v)?;
            if !(1.0..=1000.0).contains(&n) {
                return None;
            }
            n.round() as u16
        }
    })
}

fn line_height(v: &str, size: f32) -> Option<LineHeight> {
    if v == "normal" {
        return Some(LineHeight::Normal);
    }
    if let Some(n) = number(v) {
        return (n >= 0.0).then(|| LineHeight::Factor(n.min(MAX_LINE_FACTOR)));
    }
    if let Some(p) = v.strip_suffix('%') {
        return number(p).filter(|p| *p >= 0.0).map(|p| LineHeight::Px((p / 100.0 * size).min(MAX_LENGTH)));
    }
    px(v, size).filter(|p| *p >= 0.0).map(LineHeight::Px)
}

fn family(v: &str) -> Family {
    let names = || v.split(',').map(|n| n.trim().trim_matches(|c| c == '"' || c == '\'').trim());
    // As a browser does: the first name there's a face for, a generic one
    // included.
    for name in names() {
        let found = match name {
            "monospace" | "ui-monospace" => Family::Mono,
            "serif" | "ui-serif" => Family::Serif,
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
                Family::Sans
            }
            "arial" | "helvetica" => Family::Arial,
            "times" | "times new roman" => Family::Times,
            "courier" | "courier new" => Family::Courier,
            "georgia" => Family::Georgia,
            "calibri" => Family::Calibri,
            "cambria" => Family::Cambria,
            _ => continue,
        };
        return found;
    }
    // None: the first named face's kind (a browser would fall back to its
    // default font, but the kind is closer to what the sender saw).
    for name in names() {
        const MONO: [&str; 6] = ["mono", "courier", "consolas", "menlo", "monaco", "fixed"];
        const SERIF: [&str; 8] =
            ["times", "georgia", "garamond", "palatino", "cambria", "baskerville", "book antiqua", "didot"];
        if MONO.iter().any(|m| name.contains(m)) {
            return Family::Mono;
        }
        if SERIF.iter().any(|s| name.contains(s)) {
            return Family::Serif;
        }
        // Any other named face (Verdana, Roboto, ...) reads as sans-serif.
        if !name.is_empty() {
            return Family::Sans;
        }
    }
    Family::Sans
}

fn align(v: &str) -> Option<Align> {
    Some(match v {
        "stretch" | "normal" => Align::Stretch,
        "flex-start" | "start" | "self-start" | "baseline" | "first baseline" => Align::Start,
        "flex-end" | "end" | "self-end" => Align::End,
        "center" => Align::Center,
        _ => return None,
    })
}

fn display(v: &str) -> Option<Display> {
    Some(match v {
        "none" => Display::None,
        "block" | "flex" | "grid" | "flow-root" => Display::Block,
        "inline" | "contents" => Display::Inline,
        "inline-block" | "inline-flex" | "inline-grid" | "inline-table" => Display::InlineBlock,
        "list-item" => Display::ListItem,
        "table" => Display::Table,
        "table-row-group" | "table-header-group" | "table-footer-group" => Display::TableRowGroup,
        "table-row" => Display::TableRow,
        "table-cell" => Display::TableCell,
        "table-caption" => Display::TableCaption,
        "table-column" | "table-column-group" => Display::TableColumn,
        _ => return None,
    })
}

/// `text-align`'s value `v`, in lower case, or `None` if it isn't one.
pub fn text_align(v: &str) -> Option<TextAlign> {
    Some(match v {
        "left" | "-webkit-left" | "-moz-left" => TextAlign::Left,
        "right" | "-webkit-right" | "-moz-right" => TextAlign::Right,
        "center" | "middle" | "-webkit-center" | "-moz-center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        "start" | "end" => TextAlign::Start,
        _ => return None,
    })
}

/// `vertical-align`'s value `v`, in lower case, or `None` if it isn't one.
pub fn vertical_align(v: &str) -> Option<VerticalAlign> {
    Some(match v {
        "baseline" => VerticalAlign::Baseline,
        "top" | "text-top" => VerticalAlign::Top,
        "middle" | "center" => VerticalAlign::Middle,
        "bottom" | "text-bottom" => VerticalAlign::Bottom,
        "sub" => VerticalAlign::Sub,
        "super" => VerticalAlign::Super,
        _ => return None,
    })
}

fn list_style(v: &str) -> Option<ListStyle> {
    Some(match v {
        "none" => ListStyle::None,
        "disc" => ListStyle::Disc,
        "circle" => ListStyle::Circle,
        "square" => ListStyle::Square,
        "decimal" | "decimal-leading-zero" => ListStyle::Decimal,
        "lower-alpha" | "lower-latin" => ListStyle::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyle::UpperAlpha,
        "lower-roman" => ListStyle::LowerRoman,
        "upper-roman" => ListStyle::UpperRoman,
        _ => return None,
    })
}

fn border_width(v: &str, size: f32) -> Option<f32> {
    match v {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        v => px(v, size).map(|w| w.clamp(0.0, MAX_BORDER)),
    }
}

fn decoration_style(v: &str) -> Option<DecorationStyle> {
    Some(match v {
        "solid" => DecorationStyle::Solid,
        "double" => DecorationStyle::Double,
        "dotted" => DecorationStyle::Dotted,
        "dashed" => DecorationStyle::Dashed,
        "wavy" => DecorationStyle::Wavy,
        _ => return None,
    })
}

/// A decoration colour: `currentcolor` is the text's own (`None`).
fn decoration_color(v: &str) -> Option<Option<Rgba>> {
    if v.eq_ignore_ascii_case("currentcolor") {
        return Some(None);
    }
    color::parse(v).map(Some)
}

/// A `text-decoration` word that isn't a colour: a line or a style.
fn is_decoration_word(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    matches!(t.as_str(), "none" | "underline" | "overline" | "line-through" | "blink")
        || decoration_style(&t).is_some()
}

fn border_style(v: &str) -> Option<BorderStyle> {
    Some(match v {
        "none" | "hidden" => BorderStyle::None,
        "solid" | "double" | "groove" | "ridge" | "inset" | "outset" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        _ => return None,
    })
}

/// `border: [width] [style] [color]` in any order; what's left out takes its
/// initial value, as in CSS.
fn border(v: &str, size: f32) -> Option<Border> {
    let mut b = Border::NONE;
    if v == "none" || v == "0" {
        return Some(Border { width: 0.0, ..b });
    }
    for t in tokens(v) {
        if let Some(s) = border_style(t) {
            b.style = s;
        } else if let Some(w) = border_width(t, size) {
            b.width = w;
        } else {
            b.color = Some(color::parse(t)?);
        }
    }
    Some(b)
}

/// HTML's `align` attribute (on a `<p>`, `<div>` or cell, say), as a [`TextAlign`].
pub fn text_align_attr(v: &str) -> Option<TextAlign> {
    text_align(&v.trim().to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_property_the_census_knows_is_read() {
        // A value each listed property uses: if apply stops reading one, or
        // reads a new one, the census would count it wrongly.
        for &p in PROPERTIES {
            let value = match p {
                "display" => "inline",
                "color" | "background-color" | "background" | "border-color" => "#abcdef",
                "background-image" => "url(a.png)",
                "background-repeat" => "no-repeat",
                "background-position" => "center",
                "background-size" => "cover",
                "font-family" => "serif",
                "font" => "italic 20px serif",
                "font-weight" => "bold",
                "font-style" => "italic",
                "text-align" => "center",
                "vertical-align" => "middle",
                "text-decoration" | "text-decoration-line" => "underline",
                "text-decoration-color" => "red",
                "text-decoration-style" => "dotted",
                "text-transform" => "uppercase",
                "text-overflow" => "ellipsis",
                "white-space" => "pre",
                "overflow-wrap" | "word-wrap" => "normal",
                "word-break" => "break-all",
                "border" => "2px solid red",
                "border-style" => "dotted",
                "list-style-type" | "list-style" => "square",
                "visibility" => "hidden",
                "overflow" | "overflow-x" | "overflow-y" => "hidden",
                "float" => "left",
                "clear" => "both",
                "opacity" => "0.5",
                "border-collapse" => "collapse",
                "direction" => "rtl",
                _ => "7px",
            };
            assert_eq!(verdict(p, value), Verdict::Applied, "{p}: {value}");
        }
        assert_eq!(verdict("margin-left", "7px"), Verdict::Applied);
        assert_eq!(verdict("border-top-color", "red"), Verdict::Applied);
        assert_eq!(verdict("position", "absolute"), Verdict::UnknownProperty);
        assert_eq!(verdict("border-top-left-radius", "4px"), Verdict::UnknownProperty);
        assert_eq!(verdict("display", "flex"), Verdict::Approximated);
        assert_eq!(verdict("display", "-webkit-box"), Verdict::UnusedValue);
        assert_eq!(verdict("width", "calc(100% - 2px)"), Verdict::UnusedValue);
        // A value the initial style has already is still a value it uses.
        assert_eq!(verdict("text-align", "left"), Verdict::Applied);
        assert_eq!(verdict("font-weight", "normal"), Verdict::Applied);
        assert_eq!(value_class("calc(100% - 2px)"), "calc()");
        assert_eq!(value_class("10VW"), "<number>vw");
        assert_eq!(value_class("-webkit-box"), "-webkit-box");
        assert_eq!(value_class("url(x.png) no-repeat"), "url()");
    }

    fn styled(decls: &[(&str, &str)]) -> Style {
        let mut s = Style::default();
        for (n, v) in decls {
            s.apply(n, v, 16.0);
        }
        s.finish();
        s
    }

    #[test]
    fn units_resolve_to_pixels() {
        let s = styled(&[
            ("font-size", "12pt"),
            ("margin", "1em 10px"),
            ("padding-left", "5%"),
            ("width", "auto"),
        ]);
        assert_eq!(s.font_size, 16.0);
        assert_eq!(s.margin, [Length::Px(16.0), Length::Px(10.0), Length::Px(16.0), Length::Px(10.0)]);
        assert_eq!(s.padding[3], Length::Percent(5.0));
        assert_eq!(s.width, Length::Auto);
        assert_eq!(styled(&[("font-size", "200%")]).font_size, 32.0);
        assert_eq!(styled(&[("font-size", "small")]).font_size, 13.0);
        assert_eq!(styled(&[("font-size", "1000px")]).font_size, MAX_FONT_SIZE, "clamped");
        assert_eq!(styled(&[("font-size", "0")]).font_size, 16.0, "zero is refused");
    }

    #[test]
    fn shorthands_expand_and_bad_values_change_nothing() {
        let s = styled(&[("border", "1px solid #ccc"), ("border-left", "4px dashed red")]);
        assert_eq!(
            s.border[0],
            Border { width: 1.0, style: BorderStyle::Solid, color: Some(Rgba([204, 204, 204, 255])) }
        );
        assert_eq!(s.border[3].style, BorderStyle::Dashed);
        assert_eq!(s.border[3].width, 4.0);
        let s = styled(&[("color", "red"), ("color", "not a colour"), ("margin", "1px 2px 3px 4px 5px")]);
        assert_eq!(s.color, Rgba([255, 0, 0, 255]));
        assert_eq!(s.margin, [Length::Px(0.0); 4]);
        // A border with no colour takes the text colour.
        let s = styled(&[("color", "blue"), ("border-bottom", "2px solid")]);
        assert_eq!(s.border[2].color, Some(Rgba([0, 0, 255, 255])));
    }

    #[test]
    fn fonts_from_their_families_and_the_shorthand() {
        // The first name there's a face for: a face email names most, or a
        // generic family.
        assert_eq!(styled(&[("font-family", "'Helvetica Neue', Arial, sans-serif")]).family, Family::Arial);
        assert_eq!(styled(&[("font-family", "Georgia, serif")]).family, Family::Georgia);
        assert_eq!(styled(&[("font-family", "\"Courier New\", monospace")]).family, Family::Courier);
        assert_eq!(styled(&[("font-family", "Helvetica")]).family, Family::Arial);
        assert_eq!(styled(&[("font-family", "'Times New Roman', Times, serif")]).family, Family::Times);
        assert_eq!(styled(&[("font-family", "Calibri, Candara, sans-serif")]).family, Family::Calibri);
        assert_eq!(styled(&[("font-family", "Cambria")]).family, Family::Cambria);
        assert_eq!(styled(&[("font-family", "Verdana, sans-serif")]).family, Family::Sans);
        assert_eq!(styled(&[("font-family", "-apple-system, Helvetica, Arial")]).family, Family::Sans);
        assert_eq!(styled(&[("font-family", "'Segoe UI', Roboto, Helvetica, Arial")]).family, Family::Arial);
        // No face for any name: the first one's kind, as before.
        assert_eq!(styled(&[("font-family", "Garamond, 'Some Font'")]).family, Family::Serif);
        assert_eq!(styled(&[("font-family", "Consolas")]).family, Family::Mono);
        let s = styled(&[("font", "italic bold 14px/20px Arial, sans-serif")]);
        assert!(s.italic);
        assert_eq!((s.font_weight, s.font_size, s.line_height), (700, 14.0, LineHeight::Px(20.0)));
        assert_eq!(s.family, Family::Arial);
        assert_eq!(styled(&[("background", "#fff url(x.png) no-repeat")]).background, Rgba([255; 4]));
    }

    #[test]
    fn inheritance_copies_text_properties_only() {
        let parent =
            styled(&[("color", "red"), ("font-size", "20px"), ("margin", "5px"), ("background", "blue")]);
        let child = parent.inherit();
        assert_eq!(child.color, parent.color);
        assert_eq!(child.font_size, 20.0);
        assert_eq!(child.margin, [Length::Px(0.0); 4]);
        assert!(child.background.is_transparent());
    }
}
