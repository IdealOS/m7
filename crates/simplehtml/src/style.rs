//! Computed styles: the properties the renderer understands, their values
//! after the cascade, and how one declaration changes them.
//!
//! Values are resolved as far as they can be without a layout: `em`, `rem`
//! and `pt` become pixels, keywords become enums, colours become RGBA.
//! Percentages stay percentages, since they depend on the width laid out at.
//! Anything the renderer doesn't support is ignored, never guessed at.

use serde::{Deserialize, Serialize};

use crate::color::{self, Rgba};
use crate::css::split_number;

/// Lengths past this many pixels are clamped: nothing in a message needs more,
/// and it keeps layout arithmetic finite.
pub const MAX_LENGTH: f32 = 10_000.0;
pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 96.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Length {
    Auto,
    Px(f32),
    Percent(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Display {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Family {
    Sans,
    Serif,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum LineHeight {
    Normal,
    Px(f32),
    /// A multiple of the font size.
    Factor(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextAlign {
    Start,
    Left,
    Right,
    Center,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerticalAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
    Sub,
    Super,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhiteSpace {
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderStyle {
    None,
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Border {
    pub width: f32,
    pub style: BorderStyle,
    /// `None` is `currentcolor` until the style is finished.
    pub color: Option<Rgba>,
}

impl Border {
    pub const NONE: Border = Border { width: 3.0, style: BorderStyle::None, color: None };

    /// The width that's drawn: none when the style is none.
    pub fn used_width(&self) -> f32 {
        if self.style == BorderStyle::None { 0.0 } else { self.width }
    }
}

/// Sides in CSS order: top, right, bottom, left.
pub type Sides<T> = [T; 4];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub display: Display,
    pub color: Rgba,
    pub background: Rgba,
    pub family: Family,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub line_height: LineHeight,
    pub letter_spacing: f32,
    pub text_align: TextAlign,
    pub vertical_align: VerticalAlign,
    pub underline: bool,
    pub line_through: bool,
    pub overline: bool,
    pub text_transform: TextTransform,
    pub white_space: WhiteSpace,
    pub text_indent: Length,
    pub margin: Sides<Length>,
    pub padding: Sides<Length>,
    pub border: Sides<Border>,
    pub border_radius: f32,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    /// `Auto` is `none`.
    pub max_width: Length,
    pub list_style: ListStyle,
    pub visible: bool,
    pub overflow_hidden: bool,
    pub opacity: f32,
    pub border_collapse: bool,
    pub border_spacing: f32,
    pub rtl: bool,
}

impl Default for Style {
    /// The root's style before any rule: CSS's initial values, with the
    /// browser's 16 px text.
    fn default() -> Style {
        Style {
            display: Display::Inline,
            color: Rgba::BLACK,
            background: Rgba::TRANSPARENT,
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
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            text_indent: Length::Px(0.0),
            margin: [Length::Px(0.0); 4],
            padding: [Length::Px(0.0); 4],
            border: [Border::NONE; 4],
            border_radius: 0.0,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            list_style: ListStyle::Disc,
            visible: true,
            overflow_hidden: false,
            opacity: 1.0,
            border_collapse: false,
            border_spacing: 2.0,
            rtl: false,
        }
    }
}

impl Style {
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
            text_transform: self.text_transform,
            white_space: self.white_space,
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
            if b.color.is_none() {
                b.color = Some(self.color);
            }
        }
    }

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
            }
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
            "width" => set(&mut self.width, length(lower, size)),
            "height" => set(&mut self.height, length(lower, size)),
            "min-width" => set(&mut self.min_width, length(lower, size)),
            "max-width" => set(
                &mut self.max_width,
                if lower == "none" { Some(Length::Auto) } else { length(lower, size) },
            ),
            "list-style-type" => set(&mut self.list_style, list_style(lower)),
            "list-style" => {
                if let Some(s) = tokens(lower).find_map(list_style) {
                    self.list_style = s;
                }
            }
            "visibility" => self.visible = lower == "visible",
            "overflow" | "overflow-x" | "overflow-y" => self.overflow_hidden = lower != "visible",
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

    /// The per-side longhands: `margin-top`, `border-left-color`, ...
    fn apply_side(&mut self, name: &str, lower: &str, original: &str, size: f32) {
        let side = |s: &str| match s {
            "top" => Some(0),
            "right" => Some(1),
            "bottom" => Some(2),
            "left" => Some(3),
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

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(v) = value {
        *slot = v;
    }
}

/// Space-separated words, keeping functions such as `rgb(1, 2, 3)` whole.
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

pub fn length(v: &str, em: f32) -> Option<Length> {
    let v = v.trim();
    if v == "auto" {
        return Some(Length::Auto);
    }
    if let Some(p) = v.strip_suffix('%') {
        return number(p).map(|p| Length::Percent(p.clamp(-1000.0, 1000.0)));
    }
    px(v, em).map(Length::Px)
}

/// A length as an HTML attribute writes it: `600`, `600px` or `50%`.
pub fn attr_length(v: &str) -> Option<Length> {
    let v = v.trim();
    if let Some(p) = v.strip_suffix('%') {
        return number(p).filter(|p| *p >= 0.0).map(|p| Length::Percent(p.min(1000.0)));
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
        return (n >= 0.0).then(|| LineHeight::Factor(n.min(10.0)));
    }
    if let Some(p) = v.strip_suffix('%') {
        return number(p).filter(|p| *p >= 0.0).map(|p| LineHeight::Px((p / 100.0 * size).min(MAX_LENGTH)));
    }
    px(v, size).filter(|p| *p >= 0.0).map(LineHeight::Px)
}

fn family(v: &str) -> Family {
    for name in v.split(',') {
        let name = name.trim().trim_matches(|c| c == '"' || c == '\'').trim();
        match name {
            "monospace" | "ui-monospace" => return Family::Mono,
            "serif" | "ui-serif" => return Family::Serif,
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
                return Family::Sans;
            }
            _ => {}
        }
        const MONO: [&str; 6] = ["mono", "courier", "consolas", "menlo", "monaco", "fixed"];
        const SERIF: [&str; 8] =
            ["times", "georgia", "garamond", "palatino", "cambria", "baskerville", "book antiqua", "didot"];
        if MONO.iter().any(|m| name.contains(m)) {
            return Family::Mono;
        }
        if SERIF.iter().any(|s| name.contains(s)) {
            return Family::Serif;
        }
        // Any other named face (Arial, Helvetica, Roboto, ...) reads as sans-serif.
        if !name.is_empty() {
            return Family::Sans;
        }
    }
    Family::Sans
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

pub fn text_align(v: &str) -> Option<TextAlign> {
    Some(match v {
        "left" => TextAlign::Left,
        "right" => TextAlign::Right,
        "center" | "middle" | "-webkit-center" | "-moz-center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        "start" | "end" => TextAlign::Start,
        _ => return None,
    })
}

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
        v => px(v, size).map(|w| w.clamp(0.0, 100.0)),
    }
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

pub fn text_align_attr(v: &str) -> Option<TextAlign> {
    text_align(&v.trim().to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(styled(&[("font-family", "'Helvetica Neue', Arial, sans-serif")]).family, Family::Sans);
        assert_eq!(styled(&[("font-family", "Georgia, serif")]).family, Family::Serif);
        assert_eq!(styled(&[("font-family", "\"Courier New\", monospace")]).family, Family::Mono);
        let s = styled(&[("font", "italic bold 14px/20px Arial, sans-serif")]);
        assert!(s.italic);
        assert_eq!((s.font_weight, s.font_size, s.line_height), (700, 14.0, LineHeight::Px(20.0)));
        assert_eq!(s.family, Family::Sans);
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
