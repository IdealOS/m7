//! What each node draws, from its props, its computed style ([`crate::style`]) and
//! the rectangle layout gave it. A colour prop the node sets (`color`,
//! `text_color`, ...) beats its style; otherwise colours and fonts come from the
//! style sheets, so a theme change restyles everything.
//!
//! Widgets keep their interactive state in props the compositor sets itself, all
//! starting with `_` (apps can't set those): `_focus` (keyboard focus), `_value`
//! (a text field's current text, or a slider's value while it's dragged), `_caret`
//! and `_sel` (caret and selection, measured by the widget code with the layout
//! fonts), `_scroll` and `_scroll_x` (scroll offsets), `_shown` (a password shown as
//! it is, by its button). Drawing reads them and does
//! no measuring of its own.

use protocol::scene::MAX_GRAPH_VALUES;
use protocol::{NodeId, NodeKind, Props};
use serde_json::Value;

use crate::layout::DIVIDER;
use crate::scene::{
    Align, BorderGradient, BorderMode, Extent, Gradient, GradientShape, ImageItem, Inset, Layer, Length,
    MAX_STOPS, Node, QuadItem, Radii, Rect, Rgba, TextFill, TextItem, color, num,
};
use crate::style::{Font, Rounding, Style};
use crate::theme;

/// The font a node's text is drawn and measured in: its style's, with the
/// node's own `size` and `weight: "bold"` props on top.
pub fn text_font(style: &Style, p: &Props) -> Font {
    let mut font = style.font.clone();
    if let Some(size) = p.get("size").and_then(Value::as_f64) {
        font.size = theme::size::clamp(size as f32);
    }
    if p.get("weight").and_then(Value::as_str) == Some("bold") {
        font.weight = font.weight.max(600);
    }
    font
}

fn flag(p: &Props, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool) == Some(true)
}

/// A label's text: its `text`, or its runs' texts end to end.
pub fn label_text(p: &Props) -> String {
    match p.get("runs").and_then(Value::as_array) {
        Some(runs) => runs.iter().filter_map(|r| r.get("text").and_then(Value::as_str)).collect(),
        None => text_of(p, "text"),
    }
}

fn text_of(p: &Props, key: &str) -> String {
    p.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// The character of the icon a node names in its `icon` prop (a Lucide name),
/// if it names one that exists.
pub fn icon_of(p: &Props, style: &Style) -> Option<char> {
    icon_named(p.get("icon")?.as_str()?, style)
}

/// Icon `name`'s character: a Lucide name, or a style variable's (`$disclosure-icon`),
/// whose icon is the style's to choose.
pub fn icon_named(name: &str, style: &Style) -> Option<char> {
    match name.strip_prefix('$') {
        Some(variable) => style.icons.get(variable).copied(),
        None => crate::fonts::icon(name),
    }
}

/// What a selection in a label with props `p`, drawn in `rect`, was measured
/// against: its width and its text's length. Either changing drops it.
pub fn label_shape(p: &Props, rect: Rect) -> [f64; 2] {
    [rect.w as f64, label_text(p).chars().count() as f64]
}

/// A label's or text's `align` prop.
pub fn align_of(p: &Props) -> Align {
    match p.get("align").and_then(Value::as_str) {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        Some("justify") => Align::Justified,
        _ => Align::Left,
    }
}

/// A Rect's gradient from its props named with `prefix` (`""` for its fill's,
/// `"border_"` for its border's). Its `gradient` prop names one colour, to shade
/// from `base` (the Rect's `color`, or its `border_color`) to, or a list of up to
/// [`MAX_STOPS`] colours to shade through, placed where its `gradient_stops`
/// (fractions of its length, one per colour) put them or else by CSS's rules
/// ([`Gradient::stops`]). A colour that doesn't resolve means no gradient. Its
/// shape is [`gradient_shape`]'s; its `gradient_grain` (0 to 1) is how much still
/// grain goes over it ([`Gradient::grain`]).
fn gradient_of(p: &Props, style: &Style, prefix: &str, base: Rgba) -> Option<Gradient> {
    let prop = |name: &str| p.get(&format!("{prefix}{name}"));
    let colors: Vec<Rgba> = match prop("gradient")? {
        Value::String(to) => vec![base, style.resolve(to)?],
        list => gradient_colors(list, style)?,
    };
    let at: Option<Vec<f32>> = prop("gradient_stops")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().take(MAX_STOPS).map(|v| v.as_f64().map(|n| n as f32)).collect());
    let grain = num(p, &format!("{prefix}gradient_grain"), 0.0);
    Gradient::new(&colors, at.as_deref(), 180.0)
        .map(|g| g.with_shape(gradient_shape(p, prefix)).with_grain(grain))
}

/// Give `quad` the corners `r`.
fn round(quad: &mut QuadItem, r: Rounding) {
    (quad.radius, quad.square, quad.corners) = (r.radius, r.square, r.corners);
}

/// `quad` with `grain` (0 to 1) over its fill ([`Gradient::grain`]): its
/// gradient's, or a flat colour's, which becomes a gradient of that one colour,
/// as only the gradient pipelines draw grain. No grain takes its gradient's off.
fn with_grain(quad: &mut QuadItem, grain: f32) {
    if grain.is_nan() || grain <= 0.0 {
        quad.gradient = quad.gradient.take().map(|g| g.with_grain(0.0));
        return;
    }
    let gradient = match quad.gradient.take() {
        Some(g) => g,
        None => match Gradient::new(&[quad.color, quad.color], None, 180.0) {
            Some(g) => g,
            None => return,
        },
    };
    quad.gradient = Some(gradient.with_grain(grain));
}

/// A Rect's border gradient, from its `border_gradient` props as [`gradient_of`]
/// reads them, shading from `border` (its border colour). With a
/// `border_gradient_slice` (logical px, at least 0) it fills the border as CSS's
/// `border-image` does ([`BorderMode::Image`]); without, it lies under the fill
/// ([`BorderMode::Layered`]).
fn border_gradient_of(p: &Props, style: &Style, border: Rgba) -> Option<BorderGradient> {
    let gradient = gradient_of(p, style, "border_", border)?;
    let slice = p.get("border_gradient_slice").and_then(Value::as_f64).map(|n| n as f32);
    let mode = match slice.filter(|n| n.is_finite() && *n >= 0.0) {
        Some(slice) => BorderMode::Image { slice: Length::px(slice) },
        None => BorderMode::Layered,
    };
    Some(BorderGradient { gradient, mode })
}

/// A Rect's gradient's shape, from its props named with `prefix` (as
/// [`gradient_of`]'s):
///
/// - `gradient_shape`: `"linear"` (the default), `"circle"` or `"ellipse"`.
/// - Linear, `gradient_angle`: degrees as CSS reads them, 180 (downwards) by
///   default.
/// - Radial, `gradient_center`: `[x, y]`, fractions of the Rect, `[0.5, 0.5]` (its
///   middle) by default.
/// - Radial, `gradient_size`: an extent as CSS names it (`"closest-side"`,
///   `"farthest-side"`, `"closest-corner"`, `"farthest-corner"`, the default),
///   a radius in logical px, or for an ellipse `[x, y]` radii.
///
/// A value it doesn't know is taken as the default, as a style sheet ignores a
/// declaration it can't read.
fn gradient_shape(p: &Props, prefix: &str) -> GradientShape {
    let prop = |name: &str| p.get(&format!("{prefix}{name}"));
    let circle = match prop("gradient_shape").and_then(Value::as_str) {
        Some("circle") => true,
        Some("ellipse") => false,
        _ => return GradientShape::Linear { angle: num(p, &format!("{prefix}gradient_angle"), 180.0) },
    };
    let pair = |v: &Value| -> Option<[f32; 2]> {
        let [x, y] = v.as_array()?.as_slice() else { return None };
        let n = |v: &Value| v.as_f64().map(|n| n as f32).filter(|n| n.is_finite());
        Some([n(x)?, n(y)?])
    };
    let center = prop("gradient_center").and_then(pair).unwrap_or([0.5, 0.5]);
    let size = match prop("gradient_size") {
        Some(Value::String(s)) => match s.as_str() {
            "closest-side" => Some(Extent::ClosestSide),
            "farthest-side" => Some(Extent::FarthestSide),
            "closest-corner" => Some(Extent::ClosestCorner),
            "farthest-corner" => Some(Extent::FarthestCorner),
            _ => None,
        },
        Some(Value::Number(n)) => {
            n.as_f64().map(|r| r as f32).filter(|r| r.is_finite() && *r >= 0.0).map(|r| Extent::Px(r, r))
        }
        // Two radii are an ellipse's; CSS gives a circle only one.
        Some(v @ Value::Array(_)) if !circle => {
            pair(v).filter(|[x, y]| *x >= 0.0 && *y >= 0.0).map(|[x, y]| Extent::Px(x, y))
        }
        _ => None,
    };
    GradientShape::Radial {
        circle,
        center: center.map(Length::fraction),
        size: size.unwrap_or(Extent::FarthestCorner),
    }
}

/// The colours a `gradient` prop's list names, up to [`MAX_STOPS`] of them, each
/// resolved in `style`; `None` if it isn't a list or any of them doesn't resolve.
pub fn gradient_colors(list: &Value, style: &Style) -> Option<Vec<Rgba>> {
    let list = list.as_array()?;
    list.iter().take(MAX_STOPS).map(|v| v.as_str().and_then(|s| style.resolve(s))).collect()
}

/// Padding inside text fields and areas.
pub const FIELD_PAD: f32 = 8.0;
/// The room left of a select's or menu's text where no rule sets `padding-left`.
pub const SELECT_PAD: f32 = 10.0;
/// The room right of a select's or menu's text, for its caret.
pub const CARET_ROOM: f32 = 30.0;

/// The room left and right of a text field's text: its `padding-left` and
/// `padding-right`, [`FIELD_PAD`] where no rule sets them.
pub fn field_pad(style: &Style) -> (f32, f32) {
    (style.pad(3, FIELD_PAD), style.pad(1, FIELD_PAD))
}

/// The room left and right of a text widget's text, with its props: a text
/// area's line numbers (`_gutter`, which the desktop sets) go left of its text,
/// inside its padding, and a password's button right of it.
pub fn text_pad(style: &Style, p: &Props) -> (f32, f32) {
    let (l, r) = field_pad(style);
    (l + gutter_width(p), if flag(p, "secret") { r.max(SHOW_W) } else { r })
}

/// How wide the button at the right of a password field is, which shows what was typed.
const SHOW_W: f32 = 32.0;

/// Where the button that shows or hides what was typed is in a text field at `rect`
/// with props `p`: at its right edge, as tall as it is. None unless it's a password.
pub fn show_button(rect: Rect, p: &Props) -> Option<Rect> {
    flag(p, "secret").then_some(Rect { x: rect.x + rect.w - SHOW_W, w: SHOW_W, ..rect })
}

/// Whether a text field with props `p` draws bullets for its text: a password, unless
/// its button shows it.
pub fn bulleted(p: &Props) -> bool {
    flag(p, "secret") && !flag(p, "_shown")
}

/// How wide a text area's line numbers are, from its `_gutter`: 0 without.
fn gutter_width(p: &Props) -> f32 {
    p.get("_gutter").and_then(|g| g.get("w")).and_then(Value::as_f64).unwrap_or(0.0) as f32
}

struct Out<'a> {
    id: NodeId,
    clip: Rect,
    layer: &'a mut Layer,
}

impl Out<'_> {
    fn quad(&mut self, rect: Rect, fill: Rgba, border: Rgba, border_width: f32, radius: f32) {
        self.quad_clipped(rect, fill, border, border_width, radius, self.clip);
    }

    /// A node's own background: `fill` with `style`'s `background-image` over
    /// it, as CSS paints them, and its border, which may be a gradient.
    fn background(
        &mut self,
        rect: Rect,
        style: &Style,
        fill: Rgba,
        border: Rgba,
        border_width: f32,
        radius: f32,
    ) -> usize {
        self.background_clipped(rect, style, fill, border, border_width, radius, self.clip)
    }

    #[allow(clippy::too_many_arguments)]
    fn background_clipped(
        &mut self,
        rect: Rect,
        style: &Style,
        fill: Rgba,
        border: Rgba,
        border_width: f32,
        radius: f32,
        clip: Rect,
    ) -> usize {
        // Its outer shadows first, under it.
        self.layer.quads.extend(outer_shadows(rect, style, radius, clip));
        let shadows = style.shadow.as_ref().map_or(&[][..], |l| l.as_slice());
        // Borders on some sides only: the fill, and a straight rule on each side
        // that has one, over it.
        let sides = style.border_sides;
        let border_width = if sides.is_some() { 0.0 } else { border_width };
        let own = self.layer.quads.len();
        self.quad_clipped(rect, fill, border, border_width, radius, clip);
        if let Some(quad) = self.layer.quads.last_mut() {
            quad.gradient = style.background_image.as_deref().map(|g| g.clone().over(fill));
            quad.border_gradient = style.border_gradient.as_deref().cloned();
            round(quad, style.rounding(radius, 0.0, &rect));
        }
        // Its grain goes over the top of its background: the top layer if it
        // has two, which covers the first inside the border.
        let grain = style.background_grain.unwrap_or(0.0);
        // The top of two background layers, over the first inside the border,
        // keeping the corners' curve, so the border still shows over both.
        if let Some(top) = style.background_top.as_deref() {
            let inner = Rect {
                x: rect.x + border_width,
                y: rect.y + border_width,
                w: (rect.w - 2.0 * border_width).max(0.0),
                h: (rect.h - 2.0 * border_width).max(0.0),
            };
            self.quad_clipped(inner, Rgba::TRANSPARENT, Rgba::TRANSPARENT, 0.0, 0.0, clip);
            if let Some(quad) = self.layer.quads.last_mut() {
                quad.gradient = Some(top.clone());
                round(quad, style.rounding(radius, -border_width, &inner));
                with_grain(quad, grain);
            }
        } else if let Some(quad) = self.layer.quads.get_mut(own) {
            with_grain(quad, grain);
        }
        // Its inset shadows over the background, inside the border (CSS's
        // padding box, keeping its corners' curve), the last listed lowest. The
        // shader draws them with one radius: the largest, so none shows past
        // the box's corners.
        let inner = Rect {
            x: rect.x + border_width,
            y: rect.y + border_width,
            w: (rect.w - 2.0 * border_width).max(0.0),
            h: (rect.h - 2.0 * border_width).max(0.0),
        };
        let Rounding { radius: inner_radius, square, .. } = style.rounding(radius, -border_width, &inner);
        for sh in shadows.iter().rev().filter(|sh| sh.inset && sh.color.0[3] > 0) {
            if inner.w > 0.0 && inner.h > 0.0 {
                self.layer.quads.push(QuadItem {
                    rect: inner,
                    color: sh.color,
                    border_color: Rgba::TRANSPARENT,
                    border_width: 0.0,
                    radius: inner_radius,
                    clip,
                    gradient: None,
                    blur: sh.blur / 2.0,
                    border_gradient: None,
                    square,
                    inset: Some(Inset { dx: sh.dx, dy: sh.dy, spread: sh.spread }),
                    corners: None,
                    dash: crate::scene::Dash::Solid,
                });
            }
        }
        if let Some([top, right, bottom, left]) = sides {
            let rules = [
                Rect { h: top, ..rect },
                Rect { x: rect.x + rect.w - right, w: right, ..rect },
                Rect { y: rect.y + rect.h - bottom, h: bottom, ..rect },
                Rect { w: left, ..rect },
            ];
            for rule in rules.into_iter().filter(|r| r.w > 0.0 && r.h > 0.0) {
                self.quad_clipped(rule, border, Rgba::TRANSPARENT, 0.0, 0.0, clip);
            }
        }
        own
    }

    fn quad_clipped(
        &mut self,
        rect: Rect,
        fill: Rgba,
        border: Rgba,
        border_width: f32,
        radius: f32,
        clip: Rect,
    ) {
        self.layer.quads.push(QuadItem {
            rect,
            color: fill,
            border_color: border,
            border_width,
            radius,
            clip,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        slot: u32,
        text: String,
        font: &Font,
        fill: Rgba,
        center: bool,
        rect: Rect,
        clip: Rect,
    ) {
        let align = if center { Align::Center } else { Align::Left };
        self.label(slot, None, text, font, fill, align, false, rect, clip);
    }

    /// Text after an optional icon, aligned across `rect`, on one line ending in
    /// "…" with `truncate`.
    #[allow(clippy::too_many_arguments)]
    fn label(
        &mut self,
        slot: u32,
        icon: Option<char>,
        text: String,
        font: &Font,
        fill: Rgba,
        align: Align,
        truncate: bool,
        rect: Rect,
        clip: Rect,
    ) {
        self.layer.texts.push(TextItem {
            node: self.id,
            slot,
            text,
            font: font.clone(),
            color: fill,
            align,
            icon,
            truncate,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect,
            clip,
        });
    }

    /// Unwrapped text at `rect`'s top left (a terminal's cells).
    fn cell_text(&mut self, slot: u32, text: String, font: Font, fill: Rgba, rect: Rect, clip: Rect) {
        let rect = Rect { w: 0.0, ..rect };
        self.layer.texts.push(TextItem {
            node: self.id,
            slot,
            text,
            font,
            color: fill,
            align: Align::Left,
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect,
            clip,
        });
    }
}

/// What scrolls in a scroll view or list at `rect` with props `p`: the part that
/// shows it (below a table's header), and how tall the content is (a list's
/// rows, whether made yet or not).
pub fn scroll_geometry(rect: Rect, p: &Props, m: crate::table::Metrics) -> (Rect, f32) {
    match p.get("count").and_then(Value::as_f64) {
        Some(count) => {
            (crate::table::body(rect, p, m), count.max(0.0) as f32 * num(p, "row_height", 28.0).max(1.0))
        }
        None => (rect, num(p, "_content", 0.0)),
    }
}

/// Which of a list's rows are drawn, and where.
#[derive(Clone, Copy)]
struct RowsView {
    /// The part of the list that shows rows.
    body: Rect,
    /// How far down its rows `body`'s top is.
    scrolled: f32,
    /// What clips them.
    shown: Rect,
}

impl RowsView {
    /// The rows a list at `rect` shows, clipped to `clip`.
    fn of(rect: Rect, clip: Rect, p: &Props, m: crate::table::Metrics) -> RowsView {
        let body = crate::table::body(rect, p, m);
        RowsView { body, scrolled: num(p, "_scroll", 0.0), shown: clip.intersect(&body) }
    }
}

/// What list `node` (a virtual list) draws under its rows, `width` wide, within
/// `wide`, both from its content's top left corner: for a picture of what scrolls
/// in it (see [`crate::scroll_plane`]).
pub fn rows_apart(
    id: NodeId,
    node: &Node,
    width: f32,
    wide: Rect,
    style: &Style,
    parts: Option<&Parts>,
    layer: &mut Layer,
) {
    let parts = Parts::list(parts);
    let mut o = Out { id, clip: wide, layer };
    let body = Rect { x: 0.0, w: width, ..wide };
    let view = RowsView { body, scrolled: wide.y, shown: wide };
    draw_rows(&mut o, &node.props, view, style, parts);
    if let Some(grid) = parts.and_then(|l| l.grid.as_ref()) {
        draw_grid(&mut o, &node.props, view, width, 0.0, style, grid);
    }
}

/// A list's row backgrounds, under the rows themselves: a table's stripes (or
/// a list's with `striped`), the selected rows, and, while the list has the
/// focus, an outline on the row the keyboard is on.
fn draw_rows(o: &mut Out, p: &Props, view: RowsView, style: &Style, parts: Option<&ListParts>) {
    let focused = flag(p, "_focus");
    use crate::selection;
    let RowsView { body, scrolled, shown } = view;
    let row = num(p, "row_height", 28.0).max(1.0);
    let count = num(p, "count", 0.0).max(0.0) as usize;
    let first = (scrolled / row).floor().max(0.0) as usize;
    let end = ((scrolled + body.h) / row).ceil().max(0.0) as usize;
    let at = |i: usize, n: usize| Rect {
        x: body.x,
        y: body.y + i as f32 * row - scrolled,
        w: body.w,
        h: n as f32 * row,
    };
    if crate::table::is_table(p) || flag(p, "striped") {
        // Every other row, down to the bottom whether there are rows there or not.
        let alt = parts.and_then(|l| l.odd.background).unwrap_or_else(|| style.var("row-alt"));
        for i in (first..end).filter(|i| i % 2 == 1) {
            o.quad_clipped(at(i, 1), alt, Rgba::TRANSPARENT, 0.0, 0.0, shown);
        }
    }
    if selection::Mode::of(p.get("selectable")).is_none() || count == 0 {
        return;
    }
    // The row under the pointer (`_hover_row`), over its stripe. A
    // selected one is painted over it.
    if let Some(h) = p.get("_hover_row").and_then(Value::as_u64).map(|h| h as usize)
        && (first..end.min(count)).contains(&h)
        && let Some(tint) = parts.and_then(|l| l.hover.background)
    {
        o.quad_clipped(at(h, 1), tint, Rgba::TRANSPARENT, 0.0, 0.0, shown);
    }
    let ink = if focused {
        parts
            .and_then(|l| l.selected.background)
            .or(style.selection)
            .unwrap_or_else(|| style.var("selection"))
    } else {
        style.var("row-inactive")
    };
    for (a, b) in selection::ranges_from(p.get("_selected").or(p.get("selected"))) {
        let (a, b) = (a.max(first), b.min(end).min(count - 1));
        if a <= b {
            o.quad_clipped(at(a, b - a + 1), ink, Rgba::TRANSPARENT, 0.0, 0.0, shown);
        }
    }
    if focused
        && let Some(c) =
            p.get("_cursor_row").and_then(Value::as_u64).map(|c| c as usize).filter(|&c| c < count)
    {
        o.quad_clipped(at(c, 1), Rgba::TRANSPARENT, style.accent, 1.0, 0.0, shown);
    }
}

/// A table's grid lines, as its `.table-grid` part says: `border-width` (or
/// `border-bottom` for the lines between rows alone, `border-right` for those
/// between columns) in its `border-color`. None unless the sheet sets a width.
fn draw_grid(o: &mut Out, p: &Props, view: RowsView, width: f32, shift: f32, style: &Style, grid: &Style) {
    let (across, down) = match (grid.border_sides, grid.border_width) {
        (Some([_, right, bottom, _]), _) => (bottom, right),
        (None, Some(w)) => (w, w),
        (None, None) => return,
    };
    let line = grid.border.unwrap_or_else(|| style.var("border"));
    let RowsView { body, scrolled, shown } = view;
    let row = num(p, "row_height", 28.0).max(1.0);
    let count = num(p, "count", 0.0).max(0.0) as usize;
    let first = (scrolled / row).floor().max(0.0) as usize;
    let end = (((scrolled + body.h) / row).ceil().max(0.0) as usize).min(count);
    if across > 0.0 {
        // Under each row there is.
        for i in first..end {
            let y = body.y + (i + 1) as f32 * row - scrolled - across;
            let at = Rect { x: body.x, y, w: body.w, h: across };
            o.quad_clipped(at, line, Rgba::TRANSPARENT, 0.0, 0.0, shown);
        }
    }
    if down > 0.0 {
        // Between columns, as far down as there are rows.
        let rows_h = ((count as f32 * row - scrolled).min(body.h)).max(0.0);
        let cols = crate::table::columns(p);
        let spans = crate::table::spans(&cols, width);
        for (x, w) in spans.iter().take(spans.len().saturating_sub(1)) {
            let at = Rect { x: body.x + x + w - shift - down, y: body.y, w: down, h: rows_h };
            o.quad_clipped(at, line, Rgba::TRANSPARENT, 0.0, 0.0, shown);
        }
    }
}

/// A table's header: each column's title (aligned as its cells are), the
/// dividers between columns, and an arrow on the column it's sorted by. `head`
/// is the style of its `.table-header` part: its background, its text's colour
/// and font, and its border colour for the line under it and the dividers.
fn draw_header(
    o: &mut Out,
    p: &Props,
    rect: Rect,
    clip: Rect,
    style: &Style,
    head_style: &Style,
    m: crate::table::Metrics,
) {
    use crate::table::{columns, sorted, spans};
    let pad = m.pad;
    let head = Rect { h: m.header.min(rect.h), ..rect };
    let head_clip = clip.intersect(&head);
    let fill = head_style.background.unwrap_or_else(|| style.var("surface-alt"));
    o.quad_clipped(head, fill, Rgba::TRANSPARENT, 0.0, 0.0, head_clip);
    let line = head_style.border.unwrap_or_else(|| style.var("border"));
    o.quad_clipped(
        Rect { y: head.y + head.h - 1.0, h: 1.0, ..head },
        line,
        Rgba::TRANSPARENT,
        0.0,
        0.0,
        head_clip,
    );
    let cols = columns(p);
    let pressed = p.get("_header_pressed").and_then(Value::as_u64).map(|n| n as usize);
    let sort = sorted(p);
    let font = head_style.font.clone();
    let muted = head_style.color;
    let n = cols.len();
    let shift = crate::table::scroll_x(p, rect);
    let width = crate::table::content_width(p, rect.w);
    for (i, (c, (x, w))) in cols.iter().zip(spans(&cols, width)).enumerate() {
        let cell = Rect { x: rect.x + x - shift, y: head.y, w, h: head.h - 1.0 };
        let cell_clip = head_clip.intersect(&cell);
        if pressed == Some(i) {
            o.quad_clipped(cell, style.var("control-pressed"), Rgba::TRANSPARENT, 0.0, 0.0, cell_clip);
        }
        if i + 1 < n {
            let divider = Rect { x: cell.x + w - 1.0, y: head.y + 6.0, w: 1.0, h: (head.h - 12.0).max(0.0) };
            o.quad_clipped(divider, line, Rgba::TRANSPARENT, 0.0, 0.0, head_clip);
        }
        let arrow = sort.as_ref().filter(|(key, _)| *key == c.key).map(|&(_, desc)| desc);
        let room = if arrow.is_some() { 16.0 } else { 0.0 };
        let title = Rect { x: cell.x + pad, w: (w - 2.0 * pad - room).max(0.0), ..line_in(cell, font.size) };
        o.label(100 + i as u32, None, c.title.clone(), &font, muted, c.align, true, title, cell_clip);
        if let Some(desc) = arrow
            && let Some(icon) = crate::fonts::icon(if desc { "chevron-down" } else { "chevron-up" })
        {
            let at = Rect { x: cell.x + w - pad - 14.0, w: 14.0, ..line_in(cell, font.size) };
            let icon_font = crate::fonts::icon_font(font.size);
            o.label(99, None, icon.to_string(), &icon_font, muted, Align::Center, false, at, cell_clip);
        }
    }
}

/// Where scroll view props `p` at `rect` draw their thumb, if the content is taller
/// than the view: `m.bar` wide (4 pixels), `m.bar_wide` (8) while hovered or
/// dragged (`_thumb`).
pub fn scroll_thumb(rect: Rect, p: &Props, m: crate::table::Metrics) -> Option<Rect> {
    let (rect, content) = scroll_geometry(rect, p, m);
    if content <= rect.h + 0.5 {
        return None;
    }
    let scrolled = num(p, "_scroll", 0.0);
    let h = (rect.h * rect.h / content).max(24.0);
    let y = rect.y + (rect.h - h) * (scrolled / (content - rect.h)).clamp(0.0, 1.0);
    let w = if p.contains_key("_thumb") && !p["_thumb"].is_null() { m.bar_wide } else { m.bar };
    Some(Rect { x: rect.x + rect.w - w - 2.0, y, w, h })
}

/// A scroll view's scrollbar, drawn after what the view holds so that an
/// opaque page doesn't cover it: thin when the content is taller than the
/// view, wider and darker while hovered or dragged (`_thumb`). Nothing when
/// the content fits.
pub fn scroll_bar(
    id: NodeId,
    node: &Node,
    rect: Rect,
    clip: Rect,
    style: &Style,
    parts: Option<&Parts>,
    layer: &mut Layer,
) {
    let p = &node.props;
    let m = scroll_metrics(parts);
    let Some(bar) = scroll_thumb(rect, p, m) else { return };
    let ink = match p.get("_thumb").and_then(Value::as_str) {
        Some("active") => style.var("scrollbar-active"),
        Some(_) => style.var("scrollbar-hover"),
        None => style.var("scrollbar"),
    };
    let mut o = Out { id, clip, layer };
    o.quad(bar, ink, Rgba::TRANSPARENT, 0.0, m.bar_corner(bar.w));
}

/// A scroll view's scrollbar sizes, from its parts.
pub fn scroll_metrics(parts: Option<&Parts>) -> crate::table::Metrics {
    match parts {
        Some(Parts::Scroll(m)) => *m,
        _ => crate::table::Metrics::default(),
    }
}

/// `rect` moved so a line centred in it is centred in the room its style's
/// `padding` leaves: down by half of what the top has more than the bottom.
fn in_padding(rect: Rect, style: &Style) -> Rect {
    let pad = |side| style.pad(side, crate::layout::CONTROL_PAD_Y);
    Rect { y: rect.y + (pad(0) - pad(2)) / 2.0, ..rect }
}

/// One line of text at `size`, vertically centered in `rect`.
fn line_in(rect: Rect, size: f32) -> Rect {
    let line = (size * 1.3).ceil();
    Rect { x: rect.x, y: rect.y + ((rect.h - line) / 2.0).max(0.0), w: rect.w, h: line }
}

/// The bars graph props `p` draw in `rect`: one per value (the newest
/// [`MAX_GRAPH_VALUES`]), right-aligned in `count` equal slots, as tall as the
/// value (0 to 1) of `rect`'s height, standing on its bottom. Bars wider than 4
/// pixels keep a pixel's gap between them. Zero (or bad) values draw nothing.
pub fn graph_bars(rect: Rect, p: &Props) -> Vec<Rect> {
    let values: Vec<f32> = match p.get("values") {
        Some(Value::Array(a)) => {
            let newest = &a[a.len().saturating_sub(MAX_GRAPH_VALUES)..];
            newest.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect()
        }
        _ => Vec::new(),
    };
    let count = p.get("count").and_then(Value::as_u64).unwrap_or(0).min(MAX_GRAPH_VALUES as u64) as usize;
    let slots = count.max(values.len());
    if slots == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return Vec::new();
    }
    let slot = rect.w / slots as f32;
    let gap = if slot > 4.0 { 1.0 } else { 0.0 };
    let first = slots - values.len();
    values
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| {
            let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
            let h = v * rect.h;
            (h > 0.0).then(|| Rect {
                x: rect.x + (first + i) as f32 * slot,
                y: rect.y + rect.h - h,
                w: slot - gap,
                h,
            })
        })
        .collect()
}

/// Append what node `id` draws at `rect` (on screen) within `clip`, in `style`.
/// The styles of a list's parts the compositor draws (see
/// `Scene::part_style`): a table's `.table-header`, and the `.list-row` it
/// paints under odd rows (`:odd`), a table's row under the pointer (`:hover`)
/// and selected ones (`:selected`).
pub struct ListParts {
    pub header: Option<Style>,
    /// A table's `.table-grid`: lines between its rows and columns.
    pub grid: Option<Style>,
    pub odd: Style,
    pub hover: Style,
    pub selected: Style,
    /// Its header's and scrollbar's sizes (`Scene::table_metrics`).
    pub metrics: crate::table::Metrics,
}

/// The parts of a node that the compositor draws and a sheet styles by class.
pub enum Parts {
    List(Box<ListParts>),
    /// A slider's `.slider-thumb` and `.slider-track`, or a toggle's
    /// `.toggle-thumb` (its track is the toggle itself). A part's `height` is
    /// the thumb's size or the track's thickness; its `background`,
    /// `border-color`, `border-width` and `border-radius` are the thumb's.
    Thumb {
        thumb: Box<Style>,
        track: Option<Box<Style>>,
    },
    /// A scroll view's scrollbar sizes.
    Scroll(crate::table::Metrics),
    /// A progress bar's `.progress-fill`.
    Fill(Box<Style>),
}

impl Parts {
    fn list(parts: Option<&Parts>) -> Option<&ListParts> {
        match parts {
            Some(Parts::List(l)) => Some(l),
            _ => None,
        }
    }

    fn thumb(parts: Option<&Parts>) -> (Option<&Style>, Option<&Style>) {
        match parts {
            Some(Parts::Thumb { thumb, track }) => (Some(thumb), track.as_deref()),
            _ => (None, None),
        }
    }
}

/// A page of text area `id`'s document, `d` of it (see [`crate::flow::Flow::page`]),
/// with its text's top left at `origin`.
pub fn document_page(
    id: NodeId,
    d: &Value,
    origin: (f32, f32),
    clip: Rect,
    style: &Style,
    p: &Props,
) -> Layer {
    let mut layer = Layer::default();
    let mut o = Out { id, clip, layer: &mut layer };
    document(&mut o, d, origin, clip, style, &text_font(style, p), None);
    layer
}

/// A page's paper: what goes under all that's on it.
pub fn blank_page(id: NodeId, page: Rect) -> Layer {
    let mut layer = Layer::default();
    let mut o = Out { id, clip: page, layer: &mut layer };
    o.quad(page, Rgba([255, 255, 255, 255]), Rgba::TRANSPARENT, 0.0, 0.0);
    layer
}

/// How far a text area's text stops short of its top and bottom, and starts under that.
const AREA_MARGIN: (f32, f32) = (4.0, 2.0);

/// How far down text area's text starts, before it's scrolled.
pub const AREA_TOP: f32 = AREA_MARGIN.0 + AREA_MARGIN.1;

/// The words of text area `node`'s document and all that goes with them but its paper:
/// what's drawn between the things placed behind them and those in front.
pub fn document_words(id: NodeId, node: &Node, rect: Rect, clip: Rect, style: &Style, layer: &mut Layer) {
    let p = &node.props;
    let Some(d) = p.get("_document") else { return };
    let (l, r) = text_pad(style, p);
    let inner = Rect {
        x: rect.x + l,
        y: rect.y + AREA_MARGIN.0,
        w: (rect.w - l - r).max(0.0),
        h: (rect.h - 2.0 * AREA_MARGIN.0).max(0.0),
    };
    let origin = (inner.x, inner.y + AREA_MARGIN.1 - num(p, "_scroll", 0.0));
    let clip = clip.intersect(&inner);
    let mut o = Out { id, clip, layer };
    let font = text_font(style, p);
    document(&mut o, d, origin, clip, style, &font, Some(p));
    if flag(p, "_focus") {
        area_caret(&mut o, p, origin, clip, style, (font.size * 1.3).ceil());
    }
}

fn area_caret(o: &mut Out, p: &Props, origin: (f32, f32), clip: Rect, style: &Style, line: f32) {
    let Some(Value::Array(c)) = p.get("_caret") else { return };
    // Nothing's typed on pages with no text.
    if p.get("pages").and_then(|p| p.get("bare")) == Some(&Value::Bool(true)) {
        return;
    }
    let n = |i: usize| c.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let caret = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: 1.5, h: n(2).max(line) };
    o.quad_clipped(caret, style.caret.unwrap_or(style.color), Rgba::TRANSPARENT, 0.0, 0.0, clip);
}

/// What the app points out in a text area (`_highlight`), and its marks (`_marks`).
fn pointed_out(o: &mut Out, p: &Props, origin: (f32, f32), clip: Rect, style: &Style) {
    // What the app points out (`highlight`): a tint in --accent.
    if let Some(Value::Array(stretches)) = p.get("_highlight") {
        let Rgba([r, g, b, _]) = style.var("accent");
        for m in stretches {
            let n = |i: usize| m.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let at = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2), h: n(3) };
            o.quad_clipped(at, Rgba([r, g, b, 90]), Rgba::TRANSPARENT, 0.0, 0.0, clip);
        }
    }
    // Marks (a checker's mistakes, `marks`): a line under each marked stretch, in
    // --danger, and a tint over it but on a document's paper, which is for reading.
    if let Some(Value::Array(marks)) = p.get("_marks") {
        let Rgba([r, g, b, _]) = style.var("danger");
        let (tint, line) = (Rgba([r, g, b, 40]), Rgba([r, g, b, 255]));
        for m in marks {
            let n = |i: usize| m.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let at = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2).max(4.0), h: n(3) };
            if !p.contains_key("_document") {
                o.quad_clipped(at, tint, Rgba::TRANSPARENT, 0.0, 0.0, clip);
            }
            let under = Rect { y: at.y + at.h - 2.0, h: 2.0, ..at };
            o.quad_clipped(under, line, Rgba::TRANSPARENT, 0.0, 0.0, clip);
        }
    }
}

/// A checkbox over each task that shows in a Markdown text area (`_tasks`), as a
/// checkbox widget looks.
fn checkboxes(o: &mut Out, p: &Props, origin: (f32, f32), clip: Rect, style: &Style) {
    let (accent, edge) = (style.var("accent"), style.var("muted"));
    for (i, t) in p.get("_tasks").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let n = |i: usize| t.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let at = Rect { x: (origin.0 + n(0)).round(), y: (origin.1 + n(1)).round(), w: n(2), h: n(2) };
        let on = t.get(3).and_then(Value::as_bool) == Some(true);
        let fill = if on { accent } else { Rgba::TRANSPARENT };
        o.quad_clipped(at, fill, if on { accent } else { edge }, 1.5, theme::radius::S.min(n(2) / 4.0), clip);
        if on && let Some(check) = crate::fonts::icon("check") {
            let size = (n(2) * 0.78).round();
            o.label(
                TASK_KEY + i as u32,
                None,
                check.to_string(),
                &crate::fonts::icon_font(size),
                style.var("accent-text"),
                Align::Center,
                false,
                line_in(at, size),
                clip,
            );
        }
    }
}

/// The first key of a text area's checkmarks, past any line number's.
const TASK_KEY: u32 = 1 << 16;

/// The paper of a text area's document, with its text's top left at `origin`.
fn papers(o: &mut Out, d: &Value, origin: (f32, f32), clip: Rect) {
    for r in d.get("papers").and_then(Value::as_array).into_iter().flatten() {
        let n = |i: usize| r.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let r = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2), h: n(3) };
        // A soft edge under it, as paper on a desk has.
        o.quad_clipped(
            Rect { y: r.y + 1.0, ..r.expand(1.0) },
            Rgba([0, 0, 0, 38]),
            Rgba::TRANSPARENT,
            0.0,
            2.0,
            clip,
        );
        o.quad_clipped(r, Rgba([255, 255, 255, 255]), Rgba::TRANSPARENT, 0.0, 0.0, clip);
    }
}

/// What shows of a text area's document (`_document`; see [`crate::flow`]), with its
/// text's top left at `origin`, over its paper ([`papers`]): what's behind the text, the
/// selection, pictures, the text itself, and the lines under and through it.
/// `marked` is the area whose `highlight` and `marks` go over the paper, under the text.
fn document(
    o: &mut Out,
    d: &Value,
    origin: (f32, f32),
    clip: Rect,
    style: &Style,
    font: &Font,
    marked: Option<&Props>,
) {
    let list = |k: &str| d.get(k).and_then(Value::as_array).into_iter().flatten();
    let rect = |r: &Value| {
        let n = |i: usize| r.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2), h: n(3) }
    };
    let ink = |v: Option<&Value>| v.and_then(Value::as_str).and_then(Rgba::parse);
    for l in list("links") {
        let shown = rect(l).intersect(&clip);
        if let Some(address) = l.get(4).and_then(Value::as_str).filter(|_| !shown.is_empty()) {
            o.layer.links.get_or_insert_default().push((shown, address.to_owned()));
        }
    }
    for r in list("under") {
        o.quad_clipped(
            rect(r),
            ink(r.get(4)).unwrap_or(Rgba::TRANSPARENT),
            Rgba::TRANSPARENT,
            0.0,
            0.0,
            clip,
        );
    }
    for i in list("pictures") {
        let n = |k: &str| num_in(i, k);
        let rect = Rect { x: origin.0 + n("x"), y: origin.1 + n("y"), w: n("w"), h: n("h") };
        match i.get("blob").and_then(Value::as_str) {
            Some(blob) if i.get("ready").and_then(Value::as_bool) == Some(true) => {
                o.layer.images.push(ImageItem {
                    node: o.id,
                    blob: blob.to_owned(),
                    pixels: None,
                    shared: None,
                    rect,
                    clip,
                    radius: 0.0,
                    uv: Rect::UNIT,
                    turn: 0,
                    shader: None,
                    group: None,
                });
            }
            _ => o.quad_clipped(rect, Rgba([0, 0, 0, 16]), Rgba([0, 0, 0, 60]), 1.0, 0.0, clip),
        }
    }
    if let Some(p) = marked {
        pointed_out(o, p, origin, clip, style);
    }
    let selection = style.selection.unwrap_or(style.var("selection"));
    for r in list("sel") {
        o.quad_clipped(rect(r), selection, Rgba::TRANSPARENT, 0.0, 0.0, clip);
    }
    for t in list("texts") {
        let n = |k: &str| num_in(t, k);
        let said = |k: &str| t.get(k).and_then(Value::as_str);
        let (top, bottom) = (origin.1 + n("top"), origin.1 + n("bottom"));
        let at = Rect { x: origin.0 + n("x"), y: origin.1 + n("y"), w: n("w"), h: n("bottom") - n("y") };
        // Its own rows, with room at the sides for a slanted letter.
        let clip = clip.intersect(&Rect { x: at.x - 8.0, y: top, w: at.w + 16.0, h: bottom - top });
        let mut font = font.clone();
        font.size = n("size").max(1.0);
        font.weight = 400;
        let align = match said("align") {
            Some("center") => Align::Center,
            Some("right") => Align::Right,
            Some("justify") => Align::Justified,
            _ => Align::Left,
        };
        let one = Value::Array(vec![t.clone()]);
        let runs = t.get("runs").unwrap_or(&one);
        let Some((text, runs)) = crate::rich::parse(runs, Rgba::parse) else { continue };
        let slot = t.get("slot").and_then(Value::as_u64).unwrap_or(0) as u32;
        o.label(slot, None, text, &font, style.color, align, false, at, clip);
        if let Some(item) = o.layer.texts.last_mut() {
            item.runs = Some(runs);
        }
    }
    for r in list("over") {
        o.quad_clipped(rect(r), ink(r.get(4)).unwrap_or(style.color), Rgba::TRANSPARENT, 0.0, 0.0, clip);
    }
}

fn num_in(v: &Value, key: &str) -> f32 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0) as f32
}

/// `parts` are the node's parts (see [`Parts`]): a list's, slider's or toggle's.
pub fn draw(
    id: NodeId,
    node: &Node,
    rect: Rect,
    clip: Rect,
    style: &Style,
    parts: Option<&Parts>,
    layer: &mut Layer,
) {
    let p = &node.props;
    let mut o = Out { id, clip, layer };
    let font = text_font(style, p);
    let size = font.size;
    let focused = flag(p, "_focus");
    let accent = style.accent;
    let fill = style.background.unwrap_or(Rgba::TRANSPARENT);
    let border = style.border.unwrap_or(Rgba::TRANSPARENT);
    match node.kind {
        NodeKind::Rect => {
            // Its `color` replaces only the colour under the style's gradient;
            // its own `gradient` replaces the gradient.
            let fill = color(p, "color", style, fill);
            let border = color(p, "border_color", style, border);
            let first = o.layer.quads.len();
            let at = o.background(
                rect,
                style,
                fill,
                border,
                num(p, "border_width", style.border_width.unwrap_or(0.0)),
                radius(p, style, 0.0),
            );
            // Its own quad: after its shadow, if it has one, and before any side
            // rules.
            if let Some(quad) = o.layer.quads.get_mut(at) {
                let sheets = quad.gradient.as_ref().map_or(0.0, |g| g.grain);
                if let Some(own) = gradient_of(p, style, "", fill) {
                    quad.gradient = Some(own);
                }
                if let Some(own) = border_gradient_of(p, style, border) {
                    quad.border_gradient = Some(own);
                }
                // Its own `gradient_grain` beats the sheet's, and goes on
                // whatever it's filled with, a flat colour too.
                let grain = p.get("gradient_grain").and_then(Value::as_f64).map_or(sheets, |g| g as f32);
                with_grain(quad, grain);
            }
            // A window's title bar: the sheet's radius rounds its top only.
            if flag(p, "_square_bottom") {
                for quad in &mut o.layer.quads[first..] {
                    quad.square |= QuadItem::SQUARE_BOTTOM;
                    quad.corners = quad.corners.map(|c| {
                        let [tl, tr, ..] = c.get();
                        Radii::new([tl, tr, [0.0; 2], [0.0; 2]])
                    });
                    round_top(quad);
                }
            }
        }
        NodeKind::Text | NodeKind::Label => {
            // `background-clip: text`: its gradient (over its background colour)
            // fills its glyphs, laid out across its box inside the border, and
            // not the box. Not rich text's.
            let rich = p.get("runs").is_some_and(|r| !r.is_null()) && !flag(p, "truncate");
            let text_fill = match (&style.background_image, style.background_clip_text) {
                (Some(g), Some(true)) if !rich => {
                    let inset = edge(style);
                    let inner = Rect {
                        x: rect.x + inset,
                        y: rect.y + inset,
                        w: (rect.w - 2.0 * inset).max(0.0),
                        h: (rect.h - 2.0 * inset).max(0.0),
                    };
                    Some(std::sync::Arc::new(TextFill { gradient: (**g).clone().over(fill), rect: inner }))
                }
                _ => None,
            };
            if text_fill.is_some() {
                // Only what's left of its background: a gradient border.
                let boxed = Style {
                    background: None,
                    background_image: None,
                    background_top: None,
                    background_grain: None,
                    ..style.clone()
                };
                if boxed.has_background() {
                    o.background(rect, &boxed, Rgba::TRANSPARENT, border, edge(style), radius(p, style, 0.0));
                }
            } else if style.has_background() {
                o.background(rect, style, fill, border, edge(style), radius(p, style, 0.0));
            }
            let ink = style.ink(p.get("color").and_then(Value::as_str));
            let truncate = flag(p, "truncate");
            // One line, centered down its rectangle, clipped to it.
            let (at, clip) =
                if truncate { (line_in(rect, size), clip.intersect(&rect)) } else { (rect, clip) };
            // Selected text (`selectable: true`), measured at this width and text.
            if p.contains_key("_sel_for")
                && let Some(sel) = crate::html::selection(p, &label_shape(p, rect))
            {
                let ink = style.selection.unwrap_or(style.var("selection"));
                for r in sel {
                    let r = Rect { x: rect.x + r.x, y: rect.y + r.y, ..r };
                    o.quad_clipped(r, ink, Rgba::TRANSPARENT, 0.0, 0.0, clip);
                }
            }
            // Rich text: its runs, end to end, each styled its own way. One
            // line cut off with "…" is styled the label's way.
            match p
                .get("runs")
                .filter(|_| !truncate)
                .and_then(|v| crate::rich::parse(v, |c| style.resolve(c).map(|_| style.ink(Some(c)))))
            {
                Some((text, runs)) => {
                    o.label(0, None, text, &font, ink, align_of(p), false, at, clip);
                    if let Some(t) = o.layer.texts.last_mut() {
                        t.runs = Some(runs);
                    }
                }
                None => o.label(0, None, label_text(p), &font, ink, align_of(p), truncate, at, clip),
            }
            // An outline round each glyph: `stroke` and the path's `stroke_*` props.
            let ink = p.get("stroke").and_then(Value::as_str).and_then(|s| style.resolve(s));
            let s = stroke_of(p);
            if let (Some(ink), Some(t)) = (ink.filter(|_| s.width > 0.0), o.layer.texts.last_mut()) {
                t.stroke = Some((ink, std::sync::Arc::new(s)));
            }
            // Outlines and shadows behind the glyphs: its props', or its sheet's.
            if let (Some(fx), Some(t)) = (effects_of(p, style, true), o.layer.texts.last_mut()) {
                t.effects = Some(std::sync::Arc::new(fx));
            }
            if let (Some(fill), Some(t)) = (text_fill, o.layer.texts.last_mut()) {
                t.fill = Some(fill);
            }
        }
        NodeKind::Icon => {
            if let Some(icon) = p.get("name").and_then(Value::as_str).and_then(|n| icon_named(n, style)) {
                let ink = style.ink(p.get("color").and_then(Value::as_str));
                let font = crate::fonts::icon_font(size);
                o.label(
                    0,
                    None,
                    icon.to_string(),
                    &font,
                    ink,
                    Align::Center,
                    false,
                    line_in(rect, size),
                    clip,
                );
            }
        }
        NodeKind::Path => {
            if style.has_background() || style.border.is_some() {
                o.background(rect, style, fill, border, edge(style), radius(p, style, 0.0));
            }
            if let Some(geometry) = path_geometry(p) {
                let (scale, origin) = crate::paths::placement(view_box(p), rect);
                let b = geometry.bounds;
                let placed = |reach: f32| Rect {
                    x: origin.0 + (b.x - reach) * scale,
                    y: origin.1 + (b.y - reach) * scale,
                    w: (b.w + reach * 2.0) * scale,
                    h: (b.h + reach * 2.0) * scale,
                };
                // Painted with a gradient or a colour.
                type Ink = (Rgba, Option<std::sync::Arc<Gradient>>);
                let gradient = |text: &str| {
                    style.resolve_gradient(text).map(|g| (Rgba::TRANSPARENT, Some(std::sync::Arc::new(g))))
                };
                let item = |(color, gradient): Ink, paint, rect| crate::scene::PathItem {
                    node: id,
                    geometry: geometry.clone(),
                    origin,
                    scale,
                    color,
                    gradient,
                    paint,
                    rect,
                    clip,
                };
                // Filled when it says how, or when it isn't stroked; then stroked.
                let given = |k: &str| p.get(k).and_then(Value::as_str);
                let stroke: Option<Ink> = given("stroke")
                    .filter(|s| *s != "none")
                    .and_then(|s| gradient(s).or_else(|| Some((style.resolve(s)?, None))));
                let filled = given("fill") != Some("none") && (given("fill").is_some() || stroke.is_none());
                let even_odd = given("fill_rule") == Some("evenodd");
                // Its shadow, then its outlines, outermost first, under it all.
                if let Some(fx) = effects_of(p, style, false) {
                    let s = stroke.as_ref().map(|_| stroke_of(p)).filter(|s| s.width > 0.0);
                    // Round what's filled, and its stroke's outer edge; or, only
                    // stroked, round the stroke's outline.
                    let (base, even_odd, from) = match &s {
                        Some(s) if !filled => match crate::paths::stroked(&geometry, s, s.width) {
                            Some(g) => (g, false, 0.0),
                            None => (geometry.clone(), even_odd, 0.0),
                        },
                        Some(s) => (geometry.clone(), even_odd, s.width / 2.0),
                        None => (geometry.clone(), even_odd, 0.0),
                    };
                    let bb = base.bounds;
                    let spread = |color, by: f32, blur: f32, (dx, dy): (f32, f32)| {
                        let reach = from + by + blur;
                        crate::scene::PathItem {
                            node: id,
                            geometry: base.clone(),
                            origin: (origin.0 + dx * scale, origin.1 + dy * scale),
                            scale,
                            color,
                            gradient: None,
                            paint: crate::scene::Paint::Spread { by: from + by, even_odd, blur },
                            rect: Rect {
                                x: origin.0 + (bb.x + dx - reach) * scale,
                                y: origin.1 + (bb.y + dy - reach) * scale,
                                w: (bb.w + reach * 2.0) * scale,
                                h: (bb.h + reach * 2.0) * scale,
                            },
                            clip,
                        }
                    };
                    for h in fx.shadows.iter().rev() {
                        o.layer.paths.push(spread(h.color, fx.spread() + h.spread, h.blur, (h.dx, h.dy)));
                    }
                    for &(color, by) in fx.outlines.iter().rev() {
                        o.layer.paths.push(spread(color, by, 0.0, (0.0, 0.0)));
                    }
                }
                if filled {
                    let paint = crate::scene::Paint::Fill { even_odd };
                    let ink = given("fill")
                        .and_then(gradient)
                        .unwrap_or_else(|| (color(p, "fill", style, style.color), None));
                    o.layer.paths.push(item(ink, paint, placed(0.0)));
                }
                if let Some(ink) = stroke {
                    let s = stroke_of(p);
                    // A hairline reaches a device pixel out, under 2 logical px.
                    let rect = placed(s.reach()).expand(if s.width == 0.0 { 2.0 } else { 0.0 });
                    o.layer.paths.push(item(ink, crate::scene::Paint::Stroke(std::sync::Arc::new(s)), rect));
                }
            }
        }
        NodeKind::Button => {
            o.background(
                rect,
                style,
                color(p, "color", style, fill),
                border,
                width(style, 1.0),
                radius(p, style, theme::radius::M),
            );
            let label_clip = clip.intersect(&rect);
            let text = color(p, "text_color", style, style.color);
            o.label(
                0,
                icon_of(p, style),
                text_of(p, "label"),
                &font,
                text,
                Align::Center,
                true,
                line_in(in_padding(rect, style), size),
                label_clip,
            );
        }
        NodeKind::Checkbox | NodeKind::Toggle => {
            let on = flag(p, "checked");
            let line = line_in(rect, size);
            let label_x = if node.kind == NodeKind::Checkbox {
                let b = Rect { x: rect.x, y: rect.y + (rect.h - 18.0) / 2.0, w: 18.0, h: 18.0 };
                o.quad(
                    b,
                    if on { accent } else { fill },
                    if on { accent } else { border },
                    width(style, 1.5),
                    style.radius.unwrap_or(theme::radius::S),
                );
                if on && let Some(check) = crate::fonts::icon("check") {
                    let mark = crate::fonts::icon_font(14.0);
                    let ink = style.var("accent-text");
                    o.label(
                        1,
                        None,
                        check.to_string(),
                        &mark,
                        ink,
                        Align::Center,
                        false,
                        line_in(b, 14.0),
                        clip,
                    );
                }
                b.x + 26.0
            } else {
                // The track fits the thumb (`.toggle-thumb`'s height) with 2px
                // around it, and room to move its own width.
                let (thumb, _) = Parts::thumb(parts);
                let k = thumb.and_then(|t| t.height).unwrap_or(16.0).clamp(4.0, 64.0);
                let track =
                    Rect { x: rect.x, y: rect.y + (rect.h - k - 4.0) / 2.0, w: 2.0 * k + 2.0, h: k + 4.0 };
                o.quad(track, if on { accent } else { fill }, Rgba::TRANSPARENT, 0.0, track.h / 2.0);
                let knob_x = if on { track.x + k } else { track.x + 2.0 };
                let knob = Rect { x: knob_x, y: track.y + 2.0, w: k, h: k };
                draw_thumb(&mut o, thumb, knob, style.var("surface"), Rgba::TRANSPARENT, 0.0);
                track.x + track.w + 8.0
            };
            let label = Rect { x: label_x, w: (rect.x + rect.w - label_x).max(0.0), ..line };
            o.text(0, text_of(p, "label"), &font, style.color, false, label, clip);
        }
        NodeKind::Slider => {
            let (min, max) = (num(p, "min", 0.0), num(p, "max", 100.0));
            let value = p.get("value").and_then(Value::as_f64).unwrap_or(min as f64) as f32;
            let t = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
            // `.slider-thumb`'s height is the thumb's size, `.slider-track`'s the
            // track's thickness.
            let (thumb, track_part) = Parts::thumb(parts);
            let k = thumb.and_then(|t| t.height).unwrap_or(16.0).clamp(4.0, 64.0);
            let th = track_part.and_then(|t| t.height).unwrap_or(4.0).clamp(1.0, 64.0);
            let tr = track_part.and_then(|t| t.radius).unwrap_or(th / 2.0);
            let (x0, x1) = (rect.x + k / 2.0, rect.x + rect.w - k / 2.0);
            let cy = rect.y + rect.h / 2.0;
            let track = Rect { x: x0, y: cy - th / 2.0, w: (x1 - x0).max(0.0), h: th };
            o.quad(track, fill, Rgba::TRANSPARENT, 0.0, tr);
            o.quad(Rect { w: track.w * t, ..track }, accent, Rgba::TRANSPARENT, 0.0, tr);
            let knob = Rect { x: x0 + track.w * t - k / 2.0, y: cy - k / 2.0, w: k, h: k };
            let ring = if focused { accent } else { style.var("control-border") };
            draw_thumb(&mut o, thumb, knob, style.var("surface"), ring, 1.5);
        }
        NodeKind::Select | NodeKind::Menu => {
            o.background(rect, style, fill, border, width(style, 1.0), radius(p, style, theme::radius::M));
            let options: Vec<String> = p
                .get("options")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            // A select shows its value; a menu, its label.
            let chosen = if node.kind == NodeKind::Menu {
                Some(text_of(p, "label"))
            } else {
                p.get("value").and_then(Value::as_str).map(str::to_owned).or_else(|| options.first().cloned())
            };
            let inner = clip.intersect(&rect);
            let chosen = chosen.unwrap_or_default();
            let icon = icon_of(p, style);
            if icon.is_some() && chosen.is_empty() {
                // Just an icon (a ⋯ menu): drawn like an icon button, without the caret.
                o.label(
                    0,
                    icon,
                    chosen,
                    &font,
                    style.color,
                    Align::Center,
                    false,
                    line_in(in_padding(rect, style), size),
                    inner,
                );
            } else {
                let pad = style.pad(3, SELECT_PAD);
                let text_rect = Rect {
                    x: rect.x + pad,
                    w: (rect.w - pad - CARET_ROOM + 6.0).max(0.0),
                    ..line_in(in_padding(rect, style), size)
                };
                o.label(0, icon, chosen, &font, style.color, Align::Left, true, text_rect, inner);
                if let Some(chevron) = crate::fonts::icon("chevron-down") {
                    let caret = Rect { x: rect.x + rect.w - 24.0, w: 16.0, ..line_in(rect, size) };
                    let font = crate::fonts::icon_font(size);
                    o.label(
                        1,
                        None,
                        chevron.to_string(),
                        &font,
                        style.var("muted"),
                        Align::Center,
                        false,
                        caret,
                        inner,
                    );
                }
            }
        }
        NodeKind::TextField | NodeKind::TextArea => {
            o.background(
                rect,
                style,
                fill,
                border,
                width(style, if focused { 2.0 } else { 1.0 }),
                radius(p, style, theme::radius::M),
            );
            let (pad_l, pad_r) = text_pad(style, p);
            let multiline = node.kind == NodeKind::TextArea;
            let line = (size * 1.3).ceil();
            // Text stops 4px short of the top and bottom, or a field's one line
            // would be cut off where its padding is less than that.
            let margin = if multiline { AREA_MARGIN.0 } else { ((rect.h - line) / 2.0).clamp(0.0, 4.0) };
            let inner = Rect {
                x: rect.x + pad_l,
                y: rect.y + margin,
                w: (rect.w - pad_l - pad_r).max(0.0),
                h: (rect.h - 2.0 * margin).max(0.0),
            };
            // One as tall as its words is all shown, before its app has made it so.
            let inner_clip = if flag(p, "fits") { clip } else { clip.intersect(&inner) };
            let value =
                p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned();
            // A password: one bullet per character (the desktop measures the same).
            let value = if bulleted(p) { "•".repeat(value.chars().count()) } else { value };
            if let Some(button) = show_button(rect, p).filter(|_| !multiline)
                && let Some(eye) = crate::fonts::icon(if bulleted(p) { "eye" } else { "eye-off" })
            {
                let font = crate::fonts::icon_font(size);
                let (ink, at) = (style.var("muted"), line_in(button, size));
                o.label(2, None, eye.to_string(), &font, ink, Align::Center, false, at, clip);
            }
            let (sx, sy) = (num(p, "_scroll_x", 0.0), num(p, "_scroll", 0.0));
            // The text's origin: one line centered in a field, the top of an area.
            let origin = if multiline {
                (inner.x, inner.y + AREA_MARGIN.1 - sy)
            } else {
                (inner.x - sx, line_in(in_padding(rect, style), size).y)
            };
            // Code's line numbers (`_gutter`: each shown paragraph's top and
            // number, and the caret's), and a faint band on the caret's row.
            if multiline && let Some(g) = p.get("_gutter") {
                let gutter = Rect { x: rect.x + field_pad(style).0, w: gutter_width(p) - 8.0, ..inner };
                let at = g.get("at").and_then(Value::as_u64);
                let rows = g.get("rows").and_then(Value::as_array).into_iter().flatten();
                for (i, row) in rows.enumerate() {
                    let n = |i: usize| row.get(i).and_then(Value::as_f64).unwrap_or(0.0);
                    let number = n(1) as u64;
                    let ink = if Some(number) == at { style.color } else { style.var("muted") };
                    let r = Rect { y: origin.1 + n(0) as f32, h: line, ..gutter };
                    let clip = clip.intersect(&gutter);
                    o.label(
                        16 + i as u32,
                        None,
                        number.to_string(),
                        &font,
                        ink,
                        Align::Right,
                        false,
                        r,
                        clip,
                    );
                }
                if focused && let Some(Value::Array(c)) = p.get("_caret") {
                    let n = |i: usize| c.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let Rgba([r, g, b, _]) = style.color;
                    let band = Rect { y: origin.1 + n(1), h: n(2).max(line), ..inner };
                    o.quad_clipped(band, Rgba([r, g, b, 12]), Rgba::TRANSPARENT, 0.0, 0.0, inner_clip);
                }
            }
            if let Some(Value::Array(sel)) = p.get("_sel") {
                let selection = style.selection.unwrap_or(style.var("selection"));
                for r in sel {
                    let n = |i: usize| r.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let r = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2), h: n(3) };
                    o.quad_clipped(r, selection, Rgba::TRANSPARENT, 0.0, 0.0, inner_clip);
                }
            }
            // (A document's are drawn over its paper.)
            let on_paper = multiline && p.contains_key("_document");
            if !on_paper {
                pointed_out(&mut o, p, origin, inner_clip, style);
            }
            // Code's bracket by the caret and its pair (`_brackets`): outlined,
            // while the area has the focus.
            if focused && let Some(Value::Array(brackets)) = p.get("_brackets") {
                let Rgba([r, g, b, _]) = style.var("accent");
                for m in brackets {
                    let n = |i: usize| m.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let at = Rect { x: origin.0 + n(0), y: origin.1 + n(1), w: n(2).max(4.0), h: n(3) };
                    let (fill, edge) = (Rgba([r, g, b, 30]), Rgba([r, g, b, 200]));
                    o.quad_clipped(at, fill, edge, 1.0, 2.0, inner_clip);
                }
            }
            let holds = p.get("_document").filter(|_| multiline);
            // Things placed on its pages go between its paper and its words, which the
            // canvas of those in front draws (see [`document_words`]).
            let apart = holds.is_some() && !node.children.is_empty();
            if let Some(d) = holds {
                papers(&mut o, d, origin, inner_clip);
                if !apart {
                    document(&mut o, d, origin, inner_clip, style, &font, Some(p));
                }
            }
            let width = if multiline { inner.w } else { 0.0 };
            let text_rect =
                Rect { x: origin.0, y: origin.1, w: width, h: if multiline { inner.h + sy } else { line } };
            if holds.is_some() {
                // Drawn above.
            } else if value.is_empty() {
                let placeholder = text_of(p, "placeholder");
                let muted = style.placeholder.unwrap_or(style.var("muted"));
                o.text(1, placeholder, &font, muted, false, text_rect, inner_clip);
            } else {
                o.text(0, value, &font, style.color, false, text_rect, inner_clip);
                // A text area styled as its syntax says (a password never is).
                if multiline
                    && !flag(p, "secret")
                    && let Some(syntax) = crate::syntax::Syntax::of(p)
                    && let Some(item) = o.layer.texts.last_mut()
                {
                    let var = |name: &str| style.var(name);
                    item.highlight = Some(crate::syntax::Highlight {
                        syntax,
                        palette: crate::syntax::Palette {
                            text: style.color,
                            muted: var("muted"),
                            accent: var("accent"),
                            task: if p.contains_key("_tasks") { Rgba::TRANSPARENT } else { var("accent") },
                            code: var("syntax-code"),
                            keyword: var("syntax-keyword"),
                            string: var("syntax-string"),
                            comment: var("syntax-comment"),
                            number: var("syntax-number"),
                            kind: var("syntax-type"),
                            function: var("syntax-function"),
                        },
                    });
                }
            }
            checkboxes(&mut o, p, origin, inner_clip, style);
            if focused && !apart {
                area_caret(&mut o, p, origin, inner_clip, style, line);
            }
        }
        NodeKind::Terminal => {
            use crate::terminal::PAD;
            let font = crate::terminal::font(style, p);
            o.background(
                rect,
                style,
                fill,
                if focused { accent } else { fill },
                width(style, 1.0),
                style.radius.unwrap_or(theme::radius::S),
            );
            let cursor = style.caret.unwrap_or(accent);
            let cell = p.get("_cell").and_then(Value::as_array);
            let n = |i: usize, d: f32| {
                cell.and_then(|c| c.get(i)).and_then(Value::as_f64).map_or(d, |v| v as f32)
            };
            let (cw, ch) = (n(0, 8.0), n(1, 18.0));
            let inner = clip.intersect(&rect);
            let at = |row: f32, col: f32, cols: f32| Rect {
                x: rect.x + PAD + col * cw,
                y: rect.y + PAD + row * ch,
                w: cols * cw,
                h: ch,
            };
            if let Some(Value::Array(c)) = p.get("_cursor") {
                let (r, col) = (
                    c.first().and_then(Value::as_f64).unwrap_or(0.0),
                    c.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                );
                let block = at(r as f32, col as f32, 1.0);
                if focused {
                    o.quad_clipped(block, cursor, Rgba::TRANSPARENT, 0.0, 0.0, inner);
                } else {
                    o.quad_clipped(block, Rgba::TRANSPARENT, cursor, 1.0, 0.0, inner);
                }
            }
            if let Some(Value::Array(rows)) = p.get("_lines") {
                for (r, runs) in rows.iter().enumerate() {
                    let mut col = 0.0;
                    for (i, run) in runs.as_array().into_iter().flatten().enumerate() {
                        let text = run.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
                        let cols = text.chars().count() as f32;
                        let rect = at(r as f32, col, cols);
                        if let Some(bg) = run.get("bg").and_then(Value::as_str).and_then(Rgba::parse) {
                            o.quad_clipped(rect, bg, Rgba::TRANSPARENT, 0.0, 0.0, inner);
                        }
                        let fg = run
                            .get("fg")
                            .and_then(Value::as_str)
                            .and_then(Rgba::parse)
                            .unwrap_or(style.color);
                        if run.get("underline").and_then(Value::as_bool) == Some(true) {
                            o.quad_clipped(
                                Rect { y: rect.y + ch - 2.0, h: 1.0, ..rect },
                                fg,
                                Rgba::TRANSPARENT,
                                0.0,
                                0.0,
                                inner,
                            );
                        }
                        if !text.trim().is_empty() {
                            let bold = run.get("bold").and_then(Value::as_bool) == Some(true);
                            let f = Font { weight: if bold { 700 } else { font.weight }, ..font.clone() };
                            o.cell_text((r as u32) << 12 | i as u32, text, f, fg, rect, inner);
                        }
                        col += cols;
                    }
                }
            }
            // The selection (`_sel`: row, column, row, column), over the cells'
            // backgrounds and under their text; middle rows are selected across.
            if let Some(Value::Array(s)) = p.get("_sel")
                && let [r0, c0, r1, c1] =
                    s.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect::<Vec<_>>()[..]
            {
                let across = ((rect.w - 2.0 * PAD) / cw.max(1.0)).floor().max(0.0);
                let ink = style.selection.unwrap_or(style.var("selection"));
                let mut row = r0;
                while row <= r1 {
                    let from = if row == r0 { c0 } else { 0.0 };
                    let to = if row == r1 { c1 } else { across };
                    if to > from {
                        o.quad_clipped(at(row, from, to - from), ink, Rgba::TRANSPARENT, 0.0, 0.0, inner);
                    }
                    row += 1.0;
                }
            }
        }
        NodeKind::Surface => {
            // The service's latest frame, or a plain box until the first comes.
            match p.get("_frame").and_then(Value::as_str) {
                Some(frame) if num(p, "_iw", 0.0) > 0.0 => o.layer.images.push(ImageItem {
                    node: id,
                    blob: frame.to_owned(),
                    pixels: None,
                    shared: None,
                    rect,
                    clip,
                    radius: 0.0,
                    uv: Rect::UNIT,
                    turn: 0,
                    shader: None,
                    group: None,
                }),
                _ => o.quad(rect, fill, Rgba::TRANSPARENT, 0.0, 0.0),
            }
        }
        NodeKind::Image => {
            // `_px` once the desktop has its pixels; `_iw` and `_ih` (its own size)
            // may be known before that, from the blob's header.
            match p.get("blob").and_then(Value::as_str) {
                Some(blob) if p.get("_px").and_then(Value::as_bool) == Some(true) => {
                    let (rect, uv) = fitted(rect, turned_size(p, 0.0), Fit::of(p));
                    o.layer.images.push(ImageItem {
                        node: id,
                        blob: blob.to_owned(),
                        pixels: None,
                        shared: None,
                        rect,
                        clip,
                        radius: radius(p, style, 0.0),
                        uv,
                        turn: turn(p),
                        shader: None,
                        group: None,
                    });
                }
                // Not loaded (yet): a placeholder box.
                _ => o.quad(rect, fill, border, width(style, 1.0), radius(p, style, theme::radius::S)),
            }
        }
        NodeKind::Shader => {
            // The built-in effect it names, over the source; the desktop fills in
            // the pictures, the time and the pointer (Desktop::draw_list). An
            // effect it doesn't know draws nothing.
            if let (Some(code), Some(source)) = (
                p.get("effect").and_then(Value::as_str).and_then(crate::effects::effect),
                p.get("blob").and_then(Value::as_str),
            ) {
                let spec = crate::effects::ShaderSpec {
                    node: id,
                    code,
                    params: p.get("params").cloned().unwrap_or(Value::Null),
                    source: source.to_owned(),
                    source_px: None,
                    backdrop: p.get("backdrop").and_then(Value::as_str).map(str::to_owned),
                    backdrop_px: None,
                    progress: num(p, "progress", 1.0).clamp(0.0, 1.0),
                    seconds: 0.0,
                    padding: num(p, "padding", 0.0).clamp(0.0, 400.0),
                    mouse: [0.0; 4],
                    click: [0.0; 4],
                };
                o.layer.images.push(ImageItem {
                    node: id,
                    blob: format!("shader:{id}"),
                    pixels: None,
                    shared: None,
                    rect,
                    clip,
                    radius: radius(p, style, 0.0),
                    uv: Rect::UNIT,
                    turn: 0,
                    shader: Some(std::sync::Arc::new(spec)),
                    group: None,
                });
            }
        }
        // What's under it is put in when the whole frame is known (Desktop::draw_list).
        NodeKind::Magnifier => {
            let zoom = num(p, "zoom", crate::lens::DEFAULT_ZOOM as f32);
            o.layer.images.push(crate::lens::item(id, zoom, rect, clip));
        }
        // Drawn from its laid-out page: see `crate::html::draw`.
        NodeKind::Html => {}
        NodeKind::Progress => {
            // The track, then the part filled: `.progress-fill`'s background,
            // a gradient going across the part filled (the accent without one),
            // and radius (the track's without one).
            let r = radius(p, style, rect.h / 2.0);
            let fill_part = match parts {
                Some(Parts::Fill(f)) => Some(&**f),
                _ => None,
            };
            let ink = fill_part.and_then(|f| f.background).unwrap_or(accent);
            let fill_r = fill_part.and_then(|f| f.radius).unwrap_or(r);
            let track = style.background.unwrap_or_else(|| style.var("track"));
            o.background(rect, style, track, border, edge(style), r);
            match p.get("value").and_then(Value::as_f64) {
                Some(v) => {
                    let w = rect.w * (v as f32).clamp(0.0, 1.0);
                    let done = Rect { w, ..rect };
                    match fill_part {
                        _ if w <= 0.0 => {}
                        Some(f) => {
                            o.background(done, f, ink, Rgba::TRANSPARENT, 0.0, fill_r);
                        }
                        None => o.quad_clipped(done, ink, Rgba::TRANSPARENT, 0.0, fill_r, clip),
                    }
                }
                // Indeterminate: the fill fading in and out across the track,
                // in a gradient's middle colour if it has one.
                None => {
                    let ink = fill_part
                        .and_then(|f| f.background_image.as_deref())
                        .and_then(|g| g.colors().nth(g.color_stops().len() / 2))
                        .unwrap_or(ink);
                    o.quad_clipped(rect, ink, Rgba::TRANSPARENT, 0.0, fill_r, clip);
                    if let Some(q) = o.layer.quads.last_mut() {
                        q.gradient = crate::scene::Gradient::new(&[track, ink, track], None, 90.0);
                    }
                }
            }
        }
        NodeKind::Graph => {
            o.background(rect, style, fill, border, edge(style), radius(p, style, theme::radius::S));
            let ink = color(p, "color", style, accent);
            let inner = Rect { x: rect.x + 1.0, y: rect.y + 1.0, w: rect.w - 2.0, h: rect.h - 2.0 };
            let inner_clip = clip.intersect(&inner);
            for bar in graph_bars(inner, p) {
                o.quad_clipped(bar, ink, Rgba::TRANSPARENT, 0.0, 0.0, inner_clip);
            }
        }
        NodeKind::Dialog => {
            // A backdrop over the rest of the window (fading in as the dialog
            // appears, `_appear` going from 0 to 1), then the panel.
            let mut backdrop = style.var("backdrop");
            backdrop.0[3] = (backdrop.0[3] as f32 * num(p, "_appear", 1.0).clamp(0.0, 1.0)).round() as u8;
            o.quad(clip, backdrop, Rgba::TRANSPARENT, 0.0, 0.0);
            o.background_clipped(
                rect,
                style,
                fill,
                border,
                width(style, 1.0),
                style.radius.unwrap_or(theme::radius::L),
                Rect::INFINITE.intersect(&clip),
            );
        }
        NodeKind::Split => {
            // The divider sits between the two panes; layout left a gap for it.
            let vertical = flag(p, "vertical");
            let at = num(p, "_divider", -1.0);
            if at >= 0.0 {
                let d = if vertical {
                    Rect { x: rect.x, y: rect.y + at, w: rect.w, h: DIVIDER }
                } else {
                    Rect { x: rect.x + at, y: rect.y, w: DIVIDER, h: rect.h }
                };
                o.quad(d, border, Rgba::TRANSPARENT, 0.0, 0.0);
            }
        }
        NodeKind::Vlist => {
            if style.has_background() {
                o.background(rect, style, fill, border, edge(style), radius(p, style, 0.0));
            }
            let parts = Parts::list(parts);
            let header = parts.and_then(|l| l.header.as_ref());
            let m = parts.map(|l| l.metrics).unwrap_or_default();
            let view = RowsView::of(rect, clip, p, m);
            draw_rows(&mut o, p, view, style, parts);
            if let Some(grid) = parts.and_then(|l| l.grid.as_ref()) {
                let width = crate::table::content_width(p, rect.w);
                draw_grid(&mut o, p, view, width, crate::table::scroll_x(p, rect), style, grid);
            }
            if crate::table::is_table(p) {
                draw_header(&mut o, p, rect, clip, style, header.unwrap_or(style), m);
            }
            if let Some(bar) = scroll_thumb(rect, p, m) {
                let ink = match p.get("_thumb").and_then(Value::as_str) {
                    Some("active") => style.var("scrollbar-active"),
                    Some(_) => style.var("scrollbar-hover"),
                    None => style.var("scrollbar"),
                };
                o.quad(bar, ink, Rgba::TRANSPARENT, 0.0, m.bar_corner(bar.w));
            }
            if let Some(bar) = crate::table::x_thumb(rect, p, m) {
                let active = p.get("_thumb_x").is_some_and(|v| !v.is_null());
                let ink = style.var(if active { "scrollbar-active" } else { "scrollbar" });
                o.quad(bar, ink, Rgba::TRANSPARENT, 0.0, m.bar_corner(bar.h));
            }
        }
        NodeKind::Scroll => {
            if style.has_background() {
                o.background(rect, style, fill, border, edge(style), radius(p, style, 0.0));
            }
            // Its scrollbar goes over what it holds: [`scroll_bar`].
        }
        // Containers draw only what a style gives them: `.card { background: ... }`.
        NodeKind::Group
        | NodeKind::Canvas
        | NodeKind::Vstack
        | NodeKind::Hstack
        | NodeKind::Grid
        | NodeKind::Toolbar => {
            if style.has_background() || style.border.is_some() {
                o.background(rect, style, fill, border, edge(style), radius(p, style, 0.0));
            }
        }
    }
    // The outline a sheet gives it (`outline`, `outline-offset`), or where it
    // gives none, a focus ring around whatever has keyboard focus (text fields
    // show theirs in their border).
    let ring = match style.outline_width {
        Some(w) => Some(w),
        None if focused
            && !matches!(
                node.kind,
                NodeKind::TextField
                    | NodeKind::TextArea
                    | NodeKind::Slider
                    | NodeKind::Terminal
                    | NodeKind::Surface
            ) =>
        {
            Some(2.0)
        }
        None => None,
    };
    if let Some(w) = ring.filter(|&w| w > 0.0) {
        let out = style.outline_offset.unwrap_or(1.0) + w;
        let at = Rect { x: rect.x - out, y: rect.y - out, w: rect.w + 2.0 * out, h: rect.h + 2.0 * out };
        if at.w > 0.0 && at.h > 0.0 {
            let color = style.outline_color.unwrap_or_else(|| style.var("focus"));
            o.quad(at, Rgba::TRANSPARENT, color, w, 0.0);
            if let Some(ring) = o.layer.quads.last_mut() {
                round(ring, style.rounding(style.radius.unwrap_or(theme::radius::M), out, &at));
            }
        }
    }
}

/// A border's width: the style's `border-width`, else `default`.
/// A slider's or toggle's thumb at `knob`, styled by its part where it says,
/// else in `fill` with a `ring` `ring_w` wide, and round.
fn draw_thumb(o: &mut Out, part: Option<&Style>, knob: Rect, fill: Rgba, ring: Rgba, ring_w: f32) {
    let fill = part.and_then(|t| t.background).unwrap_or(fill);
    let ring = part.and_then(|t| t.border).unwrap_or(ring);
    let ring_w = part.and_then(|t| t.border_width).unwrap_or(if part.is_some_and(|t| t.border.is_some()) {
        ring_w.max(1.0)
    } else {
        ring_w
    });
    let r = part.and_then(|t| t.radius).unwrap_or(knob.w / 2.0).min(knob.w / 2.0);
    o.quad(knob, fill, ring, ring_w, r);
}

fn width(style: &Style, default: f32) -> f32 {
    style.border_width.unwrap_or(default)
}

/// A panel's border (a label, list, scroll view, container or graph): the
/// style's `border-width`, else a hairline if it has a `border-color`.
fn edge(style: &Style) -> f32 {
    width(style, if style.border.is_some() { 1.0 } else { 0.0 })
}

/// A corner radius: the node's `radius` prop (an app's own choice wins), else the
/// style's `border-radius`, else `default`.
///
/// No more than its `_max_radius`, if it has one: a window's frame's, so its
/// corners don't reach past its title bar.
pub fn radius(p: &Props, style: &Style, default: f32) -> f32 {
    num(p, "radius", style.radius.unwrap_or(default)).min(num(p, "_max_radius", f32::INFINITY))
}

/// Let the top corners of `quad`, whose bottom ones are square, be as round as it
/// is tall. The shader keeps a radius within half a quad's height, so a rounder one
/// is drawn as the top of a taller quad, clipped to where this one is. Not one with
/// a border (its bottom edge would go), a shadow or corners of their own.
fn round_top(quad: &mut QuadItem) {
    let Rect { w, h, .. } = quad.rect;
    if quad.radius <= h / 2.0 || quad.border_width > 0.0 || quad.is_shadow() || quad.corners.is_some() {
        return;
    }
    quad.radius = quad.radius.min(h);
    let taller = quad.radius * 2.0;
    quad.gradient = quad.gradient.take().map(|g| g.in_taller(w, h, taller));
    quad.clip = quad.clip.intersect(&quad.rect);
    quad.rect.h = taller;
}

/// A title bar's height until the style sheet says otherwise. Each window's
/// frame has its own in its `title_height` prop.
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

/// How wide the border round a window is (`.window`'s `border-width`): the title
/// bar and the content area are this far inside the frame.
pub const FRAME_BORDER: f32 = 1.0;

/// The least a window's content is rounded by, logical px: any less, as at the
/// system sheet's `--radius`, and a square corner is under a pixel past the
/// window's curve, so nothing is changed.
const LEAST_CUT: f32 = 4.0;

/// How much further right and down `to` starts than `from`, and how much wider and
/// taller it is, to 1/64 px: exactly the same wherever on screen the two are, so
/// that a window that only moved is drawn as it was ([`crate::buffered`]).
fn past(from: &Rect, to: &Rect) -> [f32; 4] {
    [to.x - from.x, to.y - from.y, to.w - from.w, to.h - from.h].map(|d| (d * 64.0).round() / 64.0)
}

/// The rounded inside of a window's border, which what its app fills keeps to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inside {
    rect: Rect,
    radius: f32,
}

impl Inside {
    /// Inside the border of a window whose frame is `frame`, drawn with corners of
    /// `radius`. `None` if they're too little round to matter.
    pub fn of(frame: Rect, radius: f32) -> Option<Inside> {
        let rect = frame.expand(-FRAME_BORDER);
        let radius = (radius - FRAME_BORDER).min(rect.w / 2.0).min(rect.h / 2.0);
        (radius >= LEAST_CUT).then_some(Inside { rect, radius })
    }

    /// Whether `r` reaches into the corners' height at the top and at the bottom,
    /// and into their width at the left and at the right.
    fn reaches(&self, r: &Rect) -> [bool; 4] {
        let (i, by) = (&self.rect, self.radius);
        let [top, bottom] = [r.y < i.y + by, r.y + r.h > i.y + i.h - by];
        let [left, right] = [r.x < i.x + by, r.x + r.w > i.x + i.w - by];
        [top, bottom, left, right]
    }

    /// Which of the corners `shown` is in, in the order of [`QuadItem::square`]'s
    /// bits, and the box to draw it as with those of its own there: `spare` further
    /// out at an end that's in none, and at least two corners long. `None` if it's
    /// in none.
    fn boxed(&self, shown: &Rect, spare: f32) -> Option<([bool; 4], Rect)> {
        let [top, bottom, left, right] = self.reaches(shown);
        let cut = [top && left, top && right, bottom && right, bottom && left];
        if shown.is_empty() || cut == [false; 4] {
            return None;
        }
        let least = self.radius * 2.0;
        let along = |(at, to): (f32, f32), (start, end): (f32, f32), first: bool, last: bool| {
            let (at, to) = (at - spare, to + spare);
            match (first, last) {
                (true, true) => (start, end),
                (true, false) => (start, to.max(start + least)),
                (false, true) => (at.min(end - least), end),
                (false, false) => (at, to),
            }
        };
        let i = &self.rect;
        let (x0, x1) = along((shown.x, shown.x + shown.w), (i.x, i.x + i.w), left, right);
        let (y0, y1) = along((shown.y, shown.y + shown.h), (i.y, i.y + i.h), top, bottom);
        Some((cut, Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }))
    }

    /// Round `quad` where it's in one of the corners. Only a square fill, flat or a
    /// gradient: it's drawn as a rounded box with the window's corner, clipped to
    /// where the quad was. The box reaches only as far past that as the shader needs
    /// to draw the corner, so it stays the same as the window's other sides move.
    pub fn round(&self, quad: &mut QuadItem) {
        let plain = quad.radius <= 0.0
            && quad.corners.is_none()
            && quad.border_width <= 0.0
            && !quad.is_shadow()
            && quad.dash == crate::scene::Dash::Solid;
        if !plain || (quad.gradient.is_none() && quad.color.0[3] == 0) {
            return;
        }
        let shown = quad.rect.intersect(&quad.clip);
        let Some((cut, to)) = self.boxed(&shown, 0.0) else { return };
        if let Some(g) = &mut quad.gradient {
            let [dx, dy, dw, dh] = past(&quad.rect, &to);
            // The same box, as a background filling its window has: the same gradient.
            if [dx, dy, dw, dh] != [0.0; 4] {
                let Rect { w, h, .. } = quad.rect;
                *g = g.in_box((w, h), (-dx, -dy), (w + dw, h + dh));
            }
        }
        quad.rect = to;
        quad.clip = shown;
        quad.radius = self.radius;
        quad.square = (0..4).filter(|&c| !cut[c]).fold(0, |bits, c| bits | 1 << c);
    }

    /// Round `image`, a picture or a surface's frame, likewise. All a picture's
    /// corners are as round, so its box has the others out of sight, and shows a
    /// part of the picture as much bigger. Not a group's or a shader's, which are
    /// drawn the size of their box.
    pub fn round_image(&self, image: &mut ImageItem) {
        let ImageItem { rect, uv, .. } = *image;
        if image.radius > 0.0 || image.shader.is_some() || image.group.is_some() || rect.is_empty() {
            return;
        }
        let shown = rect.intersect(&image.clip);
        let Some((_, to)) = self.boxed(&shown, self.radius) else { return };
        let [dx, dy, dw, dh] = past(&rect, &to);
        let (across, down) = (uv.w / rect.w, uv.h / rect.h);
        image.uv =
            Rect { x: uv.x + dx * across, y: uv.y + dy * down, w: uv.w + dw * across, h: uv.h + dh * down };
        image.rect = to;
        image.clip = shown;
        image.radius = self.radius;
    }

    /// `area`, which a display plane is to show, clear of the corners: a plane is
    /// square, so what's level with them stays in the frame.
    pub fn clear(&self, area: Rect) -> Rect {
        let [top, bottom, left, right] = self.reaches(&area);
        if !(left || right) {
            return area;
        }
        let (mut y0, mut y1) = (area.y, area.y + area.h);
        if top {
            y0 = y0.max((self.rect.y + self.radius).ceil());
        }
        if bottom {
            y1 = y1.min((self.rect.y + self.rect.h - self.radius).floor());
        }
        Rect { y: y0, h: (y1 - y0).max(0.0), ..area }
    }
}

/// The quads of `style`'s outer shadows round a box at `rect` with corners of
/// `radius` (where none has its own: [`Style::rounding`]), in drawing order: the last listed
/// lowest, each the shape offset and spread, its edge fading over the blur
/// (half either side, as CSS's). A window's and a menu's are cast this way too
/// (`Scene::cast_shadow`).
pub fn outer_shadows(rect: Rect, style: &Style, radius: f32, clip: Rect) -> Vec<QuadItem> {
    let shadows = style.shadow.as_ref().map_or(&[][..], |l| l.as_slice());
    let mut out = Vec::new();
    for sh in shadows.iter().rev().filter(|sh| !sh.inset && sh.color.0[3] > 0) {
        let shape = Rect { x: rect.x + sh.dx, y: rect.y + sh.dy, ..rect }.expand(sh.spread);
        let blur = (sh.blur / 2.0).max(0.5);
        if shape.w > 0.0 && shape.h > 0.0 {
            let Rounding { radius, square, corners } = style.rounding(radius, sh.spread, &shape);
            // A gradient border draws its box with one radius: so its shadow.
            let corners = corners.filter(|_| style.border_gradient.is_none());
            out.push(QuadItem {
                rect: shape.expand(blur),
                color: sh.color,
                border_color: Rgba::TRANSPARENT,
                border_width: 0.0,
                radius,
                clip,
                gradient: None,
                blur,
                border_gradient: None,
                square,
                inset: None,
                corners,
                dash: crate::scene::Dash::Solid,
            });
        }
    }
    out
}

/// How an image fills its node's box when their shapes differ (the `fit` prop).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// Stretched to the box (the default).
    Fill,
    /// Fills the box, cropping what's over: square cells of a photo grid.
    Cover,
    /// Fits inside the box, whole, centred: a photo shown full-window.
    Contain,
}

impl Fit {
    pub fn of(p: &Props) -> Fit {
        match p.get("fit").and_then(Value::as_str) {
            Some("cover") => Fit::Cover,
            Some("contain") => Fit::Contain,
            _ => Fit::Fill,
        }
    }
}

/// An image node's `turn`: how many quarter turns clockwise it's drawn turned
/// by, 0 to 3 (a negative turn is that many anticlockwise).
pub fn turn(p: &Props) -> u8 {
    (num(p, "turn", 0.0).round() as i64).rem_euclid(4) as u8
}

/// An image node's own size as drawn, turned: `_iw` by `_ih` (`or` when not
/// known), the other way round when it's turned a quarter.
pub fn turned_size(p: &Props, or: f32) -> (f32, f32) {
    let (w, h) = (num(p, "_iw", or), num(p, "_ih", or));
    if turn(p) % 2 == 1 { (h, w) } else { (w, h) }
}

/// Where a picture of size `natural` draws in box `rect` with `fit`, and the
/// part of it that shows there (in fractions of its size).
pub fn fitted(rect: Rect, natural: (f32, f32), fit: Fit) -> (Rect, Rect) {
    let (iw, ih) = natural;
    if fit == Fit::Fill || iw <= 0.0 || ih <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return (rect, Rect::UNIT);
    }
    let (box_shape, shape) = (rect.w / rect.h, iw / ih);
    match fit {
        Fit::Cover if shape > box_shape => {
            // Wider than the box: the middle of it, full height.
            let w = box_shape / shape;
            (rect, Rect { x: (1.0 - w) / 2.0, y: 0.0, w, h: 1.0 })
        }
        Fit::Cover => {
            let h = shape / box_shape;
            (rect, Rect { x: 0.0, y: (1.0 - h) / 2.0, w: 1.0, h })
        }
        Fit::Contain if shape > box_shape => {
            let h = rect.w / shape;
            (Rect { y: rect.y + (rect.h - h) / 2.0, h, ..rect }, Rect::UNIT)
        }
        Fit::Contain => {
            let w = rect.h * shape;
            (Rect { x: rect.x + (rect.w - w) / 2.0, w, ..rect }, Rect::UNIT)
        }
        Fit::Fill => unreachable!("returned above"),
    }
}

/// The pixels (upright) a picture of size `natural` needs to look sharp shown in
/// a box `w` by `h` screen pixels with `fit`: the size it's drawn at whole,
/// cropped parts included.
pub fn shown_size(w: f32, h: f32, natural: (f32, f32), fit: Fit) -> (u32, u32) {
    let (iw, ih) = natural;
    let (w, h) = if iw <= 0.0 || ih <= 0.0 {
        (w, h)
    } else {
        match fit {
            Fit::Fill => (w, h),
            Fit::Cover => {
                let s = (w / iw).max(h / ih);
                (iw * s, ih * s)
            }
            Fit::Contain => {
                let s = (w / iw).min(h / ih);
                (iw * s, ih * s)
            }
        }
    };
    // Whole pixels, not rounding 900.0000001 up to 901.
    let px = |v: f32| (v - 0.01).ceil().max(1.0) as u32;
    (px(w), px(h))
}

/// A path node's geometry: its `d`, or its `blob` once that's arrived. None
/// for one that's bad (refused at commit, or reported) or still coming.
pub fn path_geometry(p: &Props) -> Option<std::sync::Arc<crate::paths::Geometry>> {
    if let Some(d) = p.get("d").and_then(Value::as_str) {
        return crate::paths::inline(d).ok();
    }
    // Only once the desktop has checked the node's app may read it.
    if p.get("_path").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    crate::paths::blob(p.get("blob").and_then(Value::as_str)?)
}

/// A path node's stroke style, from its `stroke_*` props; what's missing or
/// out of range takes the default.
pub fn stroke_of(p: &Props) -> crate::paths::Stroke {
    use kurbo::{Cap, Join};
    let d = crate::paths::Stroke::default();
    let n = |k: &str| p.get(k).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite());
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    let dash: Vec<f32> = p
        .get("stroke_dash")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|v| v.as_f64().map_or(f32::NAN, |v| v as f32)).collect())
        .unwrap_or_default();
    crate::paths::Stroke {
        width: n("stroke_width").filter(|w| *w >= 0.0).unwrap_or(d.width),
        cap: match s("stroke_cap") {
            Some("round") => Cap::Round,
            Some("square") => Cap::Square,
            _ => Cap::Butt,
        },
        join: match s("stroke_join") {
            Some("round") => Join::Round,
            Some("bevel") => Join::Bevel,
            _ => Join::Miter,
        },
        miter_limit: n("stroke_miter").filter(|m| *m >= 1.0).unwrap_or(d.miter_limit).min(100.0),
        dash: crate::paths::Stroke::pattern(&dash),
        dash_offset: n("stroke_dash_offset").unwrap_or(0.0),
    }
}

/// Most outlines a label or path draws round itself.
pub const MAX_OUTLINES: usize = 16;
/// The widest an outline, the furthest a shadow's offset and the most its blur
/// can be: logical px for a label, path units for a path.
const MAX_EFFECT: f32 = 1000.0;

/// A label's or path's `outlines` (`[{width, color}, ...]`, innermost first)
/// and `shadow` (`{dx, dy, blur, spread, color}`). Outlines without a good colour, or
/// at most 0 wide, are left out; past [`MAX_OUTLINES`], the rest are too. With
/// `sheet` (a label), where it has no `outlines` or `shadow` prop, its style's
/// `text-outline` or `text-shadow` instead.
pub fn effects_of(p: &Props, style: &Style, sheet: bool) -> Option<crate::scene::Effects> {
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite());
    let ink = |v: &Value| v.get("color").and_then(Value::as_str).and_then(|c| style.resolve(c));
    let mut out = 0.0;
    let mut band = |(c, w): (Rgba, f32)| {
        out = (out + w).min(MAX_EFFECT);
        (c, out)
    };
    let outlines: Vec<(Rgba, f32)> = match (p.get("outlines"), style.text_outline.filter(|_| sheet)) {
        (None, Some(css)) => css.as_slice().iter().map(|o| band((o.color, o.spread))).collect(),
        (given, _) => given
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|o| Some((ink(o)?, n(o, "width").filter(|w| *w > 0.0)?.min(MAX_EFFECT))))
            .take(MAX_OUTLINES)
            .map(band)
            .collect(),
    };
    let shadows: Vec<crate::scene::Shadow> = match (p.get("shadow"), style.text_shadow.filter(|_| sheet)) {
        // A CSS blur fades over half its size each way, as `box-shadow`'s does.
        (None, Some(css)) => css
            .as_slice()
            .iter()
            .map(|h| crate::scene::Shadow {
                dx: h.dx,
                dy: h.dy,
                blur: h.blur / 2.0,
                spread: h.spread.max(0.0),
                color: h.color,
            })
            .collect(),
        (given, _) => given
            .filter(|v| v.is_object())
            .map(|v| crate::scene::Shadow {
                dx: n(v, "dx").unwrap_or(0.0).clamp(-MAX_EFFECT, MAX_EFFECT),
                dy: n(v, "dy").unwrap_or(0.0).clamp(-MAX_EFFECT, MAX_EFFECT),
                blur: n(v, "blur").unwrap_or(0.0).clamp(0.0, MAX_EFFECT),
                spread: n(v, "spread").unwrap_or(0.0).clamp(0.0, MAX_EFFECT),
                color: ink(v).unwrap_or(Rgba([0, 0, 0, 128])),
            })
            .into_iter()
            .collect(),
    };
    (!outlines.is_empty() || !shadows.is_empty()).then_some(crate::scene::Effects { outlines, shadows })
}

/// A path node's `view_box`, `[x, y, w, h]`, if it has a good one.
pub fn view_box(p: &Props) -> Option<[f32; 4]> {
    let v = p.get("view_box")?.as_array()?;
    let n: Vec<f32> = v.iter().filter_map(Value::as_f64).map(|v| v as f32).collect();
    match n[..] {
        [x, y, w, h] if n.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0 => Some([x, y, w, h]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Stop;
    use serde_json::json;

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn borders_come_from_the_style_and_an_apps_radius_prop_wins() {
        let mut style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::default()), false)
                .root(None);
        assert_eq!(
            (width(&style, 1.0), edge(&style), radius(&props(json!({})), &style, 6.0)),
            (1.0, 0.0, 6.0)
        );
        style.border = Some(Rgba::BLACK);
        assert_eq!(edge(&style), 1.0, "a border colour alone gives a hairline");
        style.border_width = Some(3.0);
        style.radius = Some(0.0);
        assert_eq!((width(&style, 1.0), edge(&style)), (3.0, 3.0));
        assert_eq!(radius(&props(json!({})), &style, 6.0), 0.0);
        assert_eq!(radius(&props(json!({"radius": 12})), &style, 6.0), 12.0, "the prop wins");
    }

    #[test]
    fn a_top_background_layer_is_a_second_quad_inside_the_border() {
        let sheet = std::sync::Arc::new(
            crate::style::Sheet::parse(
                ".bar { background: linear-gradient(#ffffff80, transparent), linear-gradient(#ff0000, #0000ff) }",
            )
            .strict()
            .unwrap(),
        );
        let scope = crate::style::Scope::system(sheet, false);
        let root = scope.root(None);
        let style = scope
            .compute(&root, &crate::style::NodeInfo::of(NodeKind::Rect, &props(json!({"class": "bar"}))));
        let mut layer = Layer::default();
        let mut out = Out { id: 1, clip: Rect { x: 0.0, y: 0.0, w: 500.0, h: 500.0 }, layer: &mut layer };
        let rect = Rect { x: 10.0, y: 20.0, w: 100.0, h: 30.0 };
        out.background(rect, &style, Rgba::TRANSPARENT, Rgba::BLACK, 2.0, 9.0);
        let [under, top] = &layer.quads[..] else { panic!("two quads: {:?}", layer.quads) };
        assert_eq!(under.rect, rect);
        assert!(under.gradient.as_ref().is_some_and(|g| g.colors().next() == Some(Rgba([255, 0, 0, 255]))));
        assert_eq!(
            (top.rect, top.radius, top.border_width),
            (Rect { x: 12.0, y: 22.0, w: 96.0, h: 26.0 }, 7.0, 0.0)
        );
        assert_eq!(top.color, Rgba::TRANSPARENT);
        assert!(top.gradient.as_ref().is_some_and(|g| g.colors().next() == Some(Rgba([255, 255, 255, 128]))));
    }

    #[test]
    fn images_cover_or_fit_inside_their_box() {
        let square = Rect { x: 10.0, y: 20.0, w: 100.0, h: 100.0 };
        let wide = (400.0, 200.0);
        let tall = (200.0, 400.0);
        assert_eq!(fitted(square, wide, Fit::Fill), (square, Rect::UNIT), "stretched, as before");
        // Cover keeps the box and shows the middle of the picture.
        assert_eq!(fitted(square, wide, Fit::Cover), (square, Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }));
        assert_eq!(fitted(square, tall, Fit::Cover), (square, Rect { x: 0.0, y: 0.25, w: 1.0, h: 0.5 }));
        // Contain shows all of it, centred in the box.
        assert_eq!(
            fitted(square, wide, Fit::Contain),
            (Rect { x: 10.0, y: 45.0, w: 100.0, h: 50.0 }, Rect::UNIT)
        );
        assert_eq!(
            fitted(square, tall, Fit::Contain),
            (Rect { x: 35.0, y: 20.0, w: 50.0, h: 100.0 }, Rect::UNIT)
        );
        // The same shape, or a size not known yet: the box, all of it.
        assert_eq!(
            fitted(square, (50.0, 50.0), Fit::Cover),
            (square, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 })
        );
        assert_eq!(fitted(square, (0.0, 0.0), Fit::Contain), (square, Rect::UNIT));
        assert_eq!(Fit::of(&props(json!({"fit": "cover"}))), Fit::Cover);
        assert_eq!(Fit::of(&props(json!({"fit": "contain"}))), Fit::Contain);
        assert_eq!(Fit::of(&props(json!({"fit": "sideways"}))), Fit::Fill);
        assert_eq!(Fit::of(&props(json!({}))), Fit::Fill);
    }

    #[test]
    fn an_image_needs_the_pixels_it_is_drawn_at() {
        let photo = (4000.0, 3000.0);
        assert_eq!(shown_size(180.0, 180.0, photo, Fit::Fill), (180, 180));
        assert_eq!(shown_size(180.0, 180.0, photo, Fit::Cover), (240, 180), "cropped at the sides");
        assert_eq!(shown_size(1600.0, 900.0, photo, Fit::Contain), (1200, 900));
        assert_eq!(shown_size(0.4, 0.4, (0.0, 0.0), Fit::Cover), (1, 1));
    }

    const WHITE: Rgba = Rgba([255, 255, 255, 255]);

    /// The colours and positions of node props `p`'s gradient, over a white fill.
    fn stops_of(p: Value, style: &Style) -> Option<Vec<(Rgba, f32)>> {
        let g = gradient_of(&props(p), style, "", WHITE)?;
        Some(g.stops(1.0).iter().map(|s| (s.color, s.at)).collect())
    }

    #[test]
    fn a_rects_gradient_prop_names_its_end_colour_in_either_theme() {
        let sheet = std::sync::Arc::new(crate::style::Sheet::system());
        let ends: Vec<Rgba> = [false, true]
            .into_iter()
            .map(|dark| {
                let style = crate::style::Scope::system(sheet.clone(), dark).root(None);
                let g = gradient_of(&props(json!({"gradient": "$desktop-end"})), &style, "", WHITE).unwrap();
                assert_eq!(
                    g.shape,
                    GradientShape::Linear { angle: 180.0 },
                    "downwards unless told otherwise"
                );
                assert_eq!(g.stops(1.0)[0], Stop { color: WHITE, at: 0.0 }, "from the Rect's colour");
                assert_eq!(g.stops(1.0)[1].at, 1.0);
                g.stops(1.0)[1].color
            })
            .collect();
        assert_ne!(ends[0], ends[1], "each theme has its own");

        let style = crate::style::Scope::system(sheet, false).root(None);
        let sideways =
            gradient_of(&props(json!({"gradient": "#102030", "gradient_angle": 90})), &style, "", WHITE);
        assert_eq!(sideways.map(|g| g.shape), Some(GradientShape::Linear { angle: 90.0 }));
        assert_eq!(gradient_of(&props(json!({})), &style, "", WHITE), None);
        assert_eq!(gradient_of(&props(json!({"gradient": "$no-such-colour"})), &style, "", WHITE), None);
    }

    #[test]
    fn a_rects_border_gradient_props_mirror_its_fills() {
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let red = Rgba([255, 0, 0, 255]);
        let blue = Rgba([0, 0, 255, 255]);
        let border = |v: serde_json::Value| border_gradient_of(&props(v), &style, red);
        assert_eq!(
            border(json!({"gradient": ["#00ff00", "#ffffff"]})),
            None,
            "the fill's props aren't the border's"
        );
        // One colour shades from the border colour, as `gradient` does from `color`.
        let one = border(json!({"border_gradient": "#0000ff", "border_gradient_angle": 90})).unwrap();
        assert_eq!(one.mode, BorderMode::Layered);
        assert_eq!(one.gradient.shape, GradientShape::Linear { angle: 90.0 });
        assert_eq!(one.gradient.stops(1.0).iter().map(|s| s.color).collect::<Vec<_>>(), [red, blue]);
        let ring = border(json!({
            "border_gradient": ["#0000ff", "#ff0000", "#0000ff"],
            "border_gradient_stops": [0, 0.25, 1],
            "border_gradient_shape": "circle",
            "border_gradient_size": "closest-side",
        }))
        .unwrap();
        let at: Vec<f32> = ring.gradient.stops(1.0).iter().map(|s| s.at).collect();
        assert_eq!(at, [0.0, 0.25, 1.0]);
        assert!(matches!(
            ring.gradient.shape,
            GradientShape::Radial { circle: true, size: Extent::ClosestSide, .. }
        ));
        // A slice makes it a border image; a bad one is left out.
        let sliced = |slice: serde_json::Value| {
            border(json!({"border_gradient": "#0000ff", "border_gradient_slice": slice})).unwrap().mode
        };
        assert_eq!(sliced(json!(12)), BorderMode::Image { slice: Length::px(12.0) });
        assert_eq!(sliced(json!(-1)), BorderMode::Layered);
        assert_eq!(sliced(json!("wide")), BorderMode::Layered);
    }

    #[test]
    fn borders_on_some_sides_draw_as_rules_over_the_fill() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let sheet = Sheet::parse(
            ".pane { background: #ffffff; border-color: #ff0000; border-bottom: 2px solid; \
             border-left-width: 1px }",
        )
        .strict()
        .unwrap();
        let scope = Scope::system(std::sync::Arc::new(sheet), false);
        let p = props(json!({"class": "pane"}));
        let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
        assert_eq!(style.border_sides, Some([0.0, 0.0, 2.0, 1.0]));
        let node = Node { kind: NodeKind::Rect, props: p, children: Vec::new(), parent: None };
        let mut layer = Layer::default();
        let rect = Rect { x: 10.0, y: 10.0, w: 40.0, h: 20.0 };
        draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
        let red = Rgba([255, 0, 0, 255]);
        let quads: Vec<_> = layer.quads.iter().map(|q| (q.rect, q.color, q.border_width)).collect();
        assert_eq!(
            quads,
            [
                (rect, Rgba([255, 255, 255, 255]), 0.0),
                (Rect { y: 28.0, h: 2.0, ..rect }, red, 0.0),
                (Rect { w: 1.0, ..rect }, red, 0.0),
            ]
        );
    }

    #[test]
    fn an_outline_rings_a_node_as_the_sheet_says_or_the_focus_ring_where_it_says_none() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let ring = |css: &str, focused: bool| {
            let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
            let p = props(json!({"label": "OK", "_focus": focused}));
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Button, &p));
            let node = Node { kind: NodeKind::Button, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            let rect = Rect { x: 10.0, y: 10.0, w: 40.0, h: 20.0 };
            draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
            layer.quads.iter().find(|q| q.rect.x < rect.x).map(|q| (q.rect, q.border_width, q.border_color))
        };
        let focus = Rgba([255, 167, 51, 255]);
        let root = ":root { --focus: #ffa733 }";
        // The focus ring: 2px, a pixel out from the border.
        assert_eq!(ring(root, true), Some((Rect { x: 7.0, y: 7.0, w: 46.0, h: 26.0 }, 2.0, focus)));
        assert_eq!(ring(root, false), None);
        assert_eq!(ring(&format!("{root} button:focus {{ outline: none }}"), true), None, "outline: none");
        // A sheet's own, focused or not, with its offset and colour.
        let own = format!("{root} button {{ outline: 1px solid #ff0000; outline-offset: 0 }}");
        let red = Rgba([255, 0, 0, 255]);
        assert_eq!(ring(&own, false), Some((Rect { x: 9.0, y: 9.0, w: 42.0, h: 22.0 }, 1.0, red)));
        let wide = format!(
            "{root} button:focus {{ outline-width: 3px; outline-offset: 2px; outline-color: #ff0000 }}"
        );
        assert_eq!(ring(&wide, true), Some((Rect { x: 5.0, y: 5.0, w: 50.0, h: 30.0 }, 3.0, red)));
    }

    #[test]
    fn a_buttons_square_corners_reach_its_quads() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = "button { background: #eeeeee; border-color: #555555; border-radius: 0 3px 3px 0; box-shadow: 0 1px 2px #00000040 }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let p = props(json!({"label": "OK"}));
        let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Button, &p));
        let node = Node { kind: NodeKind::Button, props: p, children: Vec::new(), parent: None };
        let mut layer = Layer::default();
        draw(1, &node, Rect { x: 0.0, y: 0.0, w: 60.0, h: 24.0 }, Rect::INFINITE, &style, None, &mut layer);
        let [shadow, own, ..] = &layer.quads[..] else { panic!("{:?}", layer.quads) };
        assert_eq!((shadow.square, own.square, own.radius), (0b1001, 0b1001, 3.0));
        assert_eq!((shadow.corners, own.corners), (None, None), "drawn by the plain shader");
    }

    /// Round corners that differ go to the box, its shadow, its second
    /// background and its outline, each as far out or in as it is.
    #[test]
    fn a_boxs_differing_corners_reach_its_quads() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css =
            "rect { background: linear-gradient(#ffffff80, #ffffff00), linear-gradient(#ff0000, #0000ff);
            border: 1px solid #555555; border-radius: 12px 12px 4px 0;
            box-shadow: 0 1px 2px 3px #00000040, inset 0 1px 2px #00000040; outline: 2px solid #ff0000 }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let run = |p: serde_json::Value| {
            let p = props(p);
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
            let node = Node { kind: NodeKind::Rect, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            draw(
                1,
                &node,
                Rect { x: 0.0, y: 0.0, w: 90.0, h: 40.0 },
                Rect::INFINITE,
                &style,
                None,
                &mut layer,
            );
            layer.quads
        };
        let each = |c: [f32; 4]| Some(Radii::new(c.map(|r| [r; 2])));
        let quads = run(json!({}));
        let [shadow, own, top, inset, outline] = &quads[..] else { panic!("{quads:?}") };
        assert_eq!(shadow.corners, each([15.0, 15.0, 7.0, 0.0]));
        assert_eq!((own.corners, own.radius), (each([12.0, 12.0, 4.0, 0.0]), 12.0));
        assert_eq!(top.corners, each([11.0, 11.0, 3.0, 0.0]));
        assert_eq!((inset.corners, inset.radius, inset.square), (None, 11.0, 0b1000), "one radius");
        assert_eq!(outline.corners, each([15.0, 15.0, 7.0, 0.0]));
        // A title bar keeps only its top ones.
        let bar = run(json!({"_square_bottom": true}));
        assert_eq!(bar[1].corners, each([12.0, 12.0, 0.0, 0.0]));
    }

    #[test]
    fn a_planes_area_is_clear_of_a_windows_round_corners() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, w, h };
        let frame = rect(0.0, 0.0, 400.0, 300.0);
        assert_eq!(Inside::of(frame, 3.0), None, "too little round to matter");
        let inside = Inside::of(frame, 21.0).unwrap();
        // To the bottom right corner: up to where the curve starts.
        assert_eq!(inside.clear(rect(100.0, 28.0, 299.0, 271.0)), rect(100.0, 28.0, 299.0, 251.0));
        // Between the corners, and above them.
        let between = rect(100.0, 28.0, 200.0, 271.0);
        assert_eq!(inside.clear(between), between);
        let above = rect(1.0, 28.0, 398.0, 200.0);
        assert_eq!(inside.clear(above), above);
    }

    #[test]
    fn a_progress_bar_fills_its_value_of_the_track_in_its_fill_part() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ":root { --track: #dddddd; --accent: #ff8800 }
            progress { background: var(--track); border-radius: 3px } .progress-fill { background: #00aa00; border-radius: 1px }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let fill = {
            let p = props(json!({"class": "progress-fill"}));
            scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p))
        };
        let run = |value: serde_json::Value, parts: Option<Parts>| {
            let p = props(json!({ "value": value }));
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Progress, &p));
            let node = Node { kind: NodeKind::Progress, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            draw(
                1,
                &node,
                Rect { x: 0.0, y: 0.0, w: 200.0, h: 6.0 },
                Rect::INFINITE,
                &style,
                parts.as_ref(),
                &mut layer,
            );
            layer.quads
        };
        let grey = Rgba([0xdd, 0xdd, 0xdd, 255]);
        let q = run(json!(0.25), Some(Parts::Fill(Box::new(fill.clone()))));
        assert_eq!((q[0].rect.w, q[0].color, q[0].radius), (200.0, grey, 3.0), "the track");
        assert_eq!(
            (q[1].rect.w, q[1].color, q[1].radius),
            (50.0, Rgba([0, 0xaa, 0, 255]), 1.0),
            "a quarter done"
        );
        let q = run(json!(0.25), None);
        assert_eq!(
            (q[1].color, q[1].radius),
            (Rgba([0xff, 0x88, 0, 255]), 3.0),
            "the accent, the track's corners"
        );
        assert_eq!(run(json!(0), None).len(), 1, "nothing done: the track alone");
        assert_eq!(run(json!(7), None)[1].rect.w, 200.0, "kept to 1");
        let q = run(serde_json::Value::Null, Some(Parts::Fill(Box::new(fill))));
        assert_eq!(q[1].rect.w, 200.0, "no value: a stripe across it all");
        assert!(q[1].gradient.is_some());
    }

    #[test]
    fn a_progress_bars_filled_part_takes_a_gradient() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let run = |css: &str, value: serde_json::Value| {
            let css = format!(":root {{ --track: #dddddd; --accent: #ff8800 }} {css}");
            let scope = Scope::system(std::sync::Arc::new(Sheet::parse(&css).strict().unwrap()), false);
            let p = props(json!({"class": "progress-fill"}));
            let fill = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
            let p = props(json!({ "value": value }));
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Progress, &p));
            let node = Node { kind: NodeKind::Progress, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 6.0 };
            draw(1, &node, rect, Rect::INFINITE, &style, Some(&Parts::Fill(Box::new(fill))), &mut layer);
            layer.quads
        };
        let [red, green, blue] = [[0xff, 0, 0, 255], [0, 0xff, 0, 255], [0, 0, 0xff, 255]].map(Rgba);
        let colours = |q: &QuadItem| q.gradient.as_ref().map(|g| g.colors().collect::<Vec<_>>());
        for name in ["background", "background-image"] {
            let css =
                format!(".progress-fill {{ {name}: linear-gradient(to right, #ff0000, #00ff00, #0000ff) }}");
            let q = run(&css, json!(0.25));
            assert_eq!(q.len(), 2, "{name}");
            assert!(q[0].gradient.is_none(), "{name}: the track is as it was");
            assert_eq!(q[1].rect.w, 50.0, "{name}: across the part done");
            assert_eq!(colours(&q[1]), Some(vec![red, green, blue]), "{name}");
            assert_eq!(run(&css, json!(0)).len(), 1, "{name}: nothing done, the track alone");
            // No value: a stripe of its middle colour, fading into the track.
            let stripe = colours(&run(&css, serde_json::Value::Null)[1]).unwrap();
            assert_eq!(stripe[1], green, "{name}");
        }
        // A gradient on the track goes across all of it, under the part done.
        let q = run("progress { background: linear-gradient(to right, #ff0000, #0000ff) }", json!(0.25));
        assert_eq!((q[0].rect.w, colours(&q[0])), (200.0, Some(vec![red, blue])));
        assert!(q[1].gradient.is_none());
    }

    #[test]
    fn a_box_shadow_draws_under_the_background() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ".card { background: #ffffff; border-radius: 4px; box-shadow: 2px 3px 8px 1px #00000080 }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let p = props(json!({"class": "card", "gradient": ["#ff0000", "#0000ff"]}));
        let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
        let node = Node { kind: NodeKind::Rect, props: p, children: Vec::new(), parent: None };
        let mut layer = Layer::default();
        let rect = Rect { x: 10.0, y: 10.0, w: 40.0, h: 20.0 };
        draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
        let [shadow, own] = &layer.quads[..] else { panic!("{:?}", layer.quads) };
        assert!(shadow.is_shadow());
        assert_eq!(shadow.color, Rgba([0, 0, 0, 128]));
        // Moved 2, 3, out 1 more, and its edge 4 (half the blur) either side.
        assert_eq!(
            (shadow.rect, shadow.blur, shadow.radius),
            (Rect { x: 7.0, y: 8.0, w: 50.0, h: 30.0 }, 4.0, 5.0)
        );
        assert_eq!(own.rect, rect);
        assert!(own.gradient.is_some(), "the Rect's own gradient goes on its own quad, not the shadow");
    }

    #[test]
    fn shadows_go_outer_under_the_background_and_inset_over_it_first_on_top() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ".card { background: #ffffff; border: 2px solid #888888; border-radius: 6px;
                   box-shadow: 0 0 0 2px #ff0000, inset 0 2px 4px #00000044, 0 0 12px 4px #0000ff80, inset 0 0 0 1px #00ff00 }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let p = props(json!({"class": "card"}));
        let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
        let node = Node { kind: NodeKind::Rect, props: p, children: Vec::new(), parent: None };
        let mut layer = Layer::default();
        let rect = Rect { x: 10.0, y: 10.0, w: 60.0, h: 30.0 };
        draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
        let [glow, ring, own, green, dark] = &layer.quads[..] else { panic!("{:?}", layer.quads) };
        // Outer ones under it, the first listed last (on top).
        assert_eq!((glow.color, ring.color), (Rgba([0, 0, 255, 128]), Rgba([255, 0, 0, 255])));
        assert!(glow.is_shadow() && ring.is_shadow() && glow.inset.is_none());
        assert_eq!(own.rect, rect);
        // Inset ones over it, inside the border, keeping the curve.
        let inner = Rect { x: 12.0, y: 12.0, w: 56.0, h: 26.0 };
        for q in [green, dark] {
            assert_eq!((q.rect, q.radius, q.border_width), (inner, 4.0, 0.0));
            assert!(q.is_shadow(), "never opaque");
        }
        assert_eq!(green.inset, Some(crate::scene::Inset { dx: 0.0, dy: 0.0, spread: 1.0 }));
        assert_eq!(green.blur, 0.0, "a hard inset ring");
        assert_eq!((dark.inset.unwrap().dy, dark.blur, dark.color), (2.0, 2.0, Rgba([0, 0, 0, 0x44])));
    }

    #[test]
    fn a_labels_sheet_gives_it_text_shadows_and_outlines_and_its_props_beat_them() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css =
            ".neon { text-shadow: 0 0 12px 1px #ff00ff, 2px 2px #000; text-outline: 1px #fff, 3px #ff00ff }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let effects = |p: Value| {
            let p = props(p);
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Label, &p));
            let node = Node { kind: NodeKind::Label, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            draw(
                1,
                &node,
                Rect { x: 0.0, y: 0.0, w: 120.0, h: 30.0 },
                Rect::INFINITE,
                &style,
                None,
                &mut layer,
            );
            layer.texts[0].effects.as_deref().cloned()
        };
        let fx = effects(json!({"text": "Hi", "class": "neon"})).expect("its effects");
        // Outlines reach out band by band, innermost first.
        let (white, pink) = (Rgba([255, 255, 255, 255]), Rgba([255, 0, 255, 255]));
        assert_eq!(fx.outlines, vec![(white, 1.0), (pink, 4.0)]);
        // Shadows first on top; a CSS blur fades half its size each way.
        let [glow, drop] = &fx.shadows[..] else { panic!("{fx:?}") };
        assert_eq!((glow.blur, glow.spread, glow.color), (6.0, 1.0, pink));
        assert_eq!((drop.dx, drop.dy, drop.blur), (2.0, 2.0, 0.0));
        // Its own props beat the sheet, each on its own.
        let own =
            effects(json!({"text": "Hi", "class": "neon", "shadow": {"dx": 1, "color": "#00ff00"}})).unwrap();
        assert_eq!((own.shadows.len(), own.shadows[0].dx, own.outlines.len()), (1, 1.0, 2));
        let own =
            effects(json!({"text": "Hi", "class": "neon", "outlines": [{"width": 5, "color": "#000"}]}))
                .unwrap();
        assert_eq!((own.outlines, own.shadows.len()), (vec![(Rgba([0, 0, 0, 255]), 5.0)], 2));
        // Without the class, nothing: text with none is drawn as before.
        assert_eq!(effects(json!({"text": "Hi"})), None);
    }

    #[test]
    fn background_clip_text_fills_a_labels_glyphs_and_not_its_box() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ".shine { background: linear-gradient(90deg, #ff0000, #0000ff) #00000080;
                            background-clip: text; color: transparent }
                   .framed { border: 4px solid #000000; background: linear-gradient(#ff0000, #0000ff);
                             background-clip: text }
                   .plain { background: linear-gradient(#ff0000, #0000ff) }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let rect = Rect { x: 10.0, y: 10.0, w: 200.0, h: 40.0 };
        let drawn = |p: Value| {
            let p = props(p);
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Label, &p));
            let node = Node { kind: NodeKind::Label, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
            layer
        };
        let shine = drawn(json!({"class": "shine", "text": "Shine"}));
        assert!(shine.quads.is_empty(), "no box: {:?}", shine.quads);
        let [t] = &shine.texts[..] else { panic!("{:?}", shine.texts) };
        assert_eq!(t.color, Rgba::TRANSPARENT);
        let fill = t.fill.as_deref().expect("a gradient fill");
        assert_eq!(fill.rect, rect, "laid out across its box");
        // Over its background colour, as the box's background would be.
        let colors: Vec<Rgba> = fill.gradient.colors().collect();
        assert_eq!(colors, [Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255])]);
        assert_eq!(
            fill.gradient,
            crate::scene::Gradient::new(&colors, None, 90.0).unwrap().over(Rgba([0, 0, 0, 128]))
        );
        // Inside its border, which is drawn as before (a flat border draws no
        // box for a label, as without the clip).
        let framed = drawn(json!({"class": "framed", "text": "Framed"}));
        let fill = framed.texts[0].fill.as_deref().unwrap();
        assert_eq!(fill.rect, Rect { x: 14.0, y: 14.0, w: 192.0, h: 32.0 });
        // Without the clip, the box as before; rich text keeps its box too.
        let plain = drawn(json!({"class": "plain", "text": "Plain"}));
        assert!(plain.texts[0].fill.is_none() && plain.quads.len() == 1);
        let rich = drawn(json!({"class": "shine", "runs": [{"text": "Rich"}]}));
        assert!(rich.texts[0].fill.is_none() && rich.quads.len() == 1, "rich text isn't filled");
    }

    #[test]
    fn background_grain_makes_a_flat_fill_a_one_colour_gradient_with_grain() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ".grainy { background: #336699; background-grain: 0.4; box-shadow: 0 2px 4px #0004 }
                   .striped { background: linear-gradient(#ff0000, #0000ff); background-grain: 0.5 }
                   .two { border: 2px solid transparent; background-grain: 0.3;
                          background: linear-gradient(#fff, #fff) padding-box, linear-gradient(red, blue) border-box }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let quads = |p: Value| {
            let p = props(p);
            let style = scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p));
            let node = Node { kind: NodeKind::Rect, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            let rect = Rect { x: 10.0, y: 10.0, w: 60.0, h: 30.0 };
            draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
            layer.quads
        };
        let flat = quads(json!({"class": "grainy"}));
        let [shadow, own] = &flat[..] else { panic!("{flat:?}") };
        assert!(shadow.gradient.is_none(), "no grain on the shadow");
        let g = own.gradient.clone().expect("a gradient, so the gradient pipeline draws it");
        assert_eq!(g.grain, 0.4);
        let blue = crate::css_color::parse("#336699").unwrap();
        assert!(g.colors().all(|c| c == blue), "of one colour: {g:?}");
        // On a gradient it goes on the gradient, keeping its colours.
        let striped = quads(json!({"class": "striped"}));
        let g = striped[0].gradient.clone().unwrap();
        assert_eq!((g.grain, g.colors().next()), (0.5, Some(Rgba([255, 0, 0, 255]))));
        // Two layers: on the top one only, which covers the first.
        let two = quads(json!({"class": "two"}));
        assert_eq!(two.len(), 1, "the gradient-border idiom is one quad: {two:?}");
        assert_eq!(two[0].gradient.as_ref().unwrap().grain, 0.3);
        // A Rect's own prop beats the sheet's, a flat colour's too; 0 takes it off.
        let own = quads(json!({"class": "grainy", "gradient_grain": 0.9}));
        assert_eq!(own[1].gradient.as_ref().unwrap().grain, 0.9);
        let off = quads(json!({"class": "striped", "gradient_grain": 0}));
        assert_eq!(off[0].gradient.as_ref().unwrap().grain, 0.0);
        let plain = quads(json!({"color": "#ff0000", "gradient_grain": 0.2}));
        assert_eq!(plain[0].gradient.as_ref().unwrap().grain, 0.2);
        assert!(quads(json!({"color": "#ff0000"}))[0].gradient.is_none(), "no grain, no gradient");
    }

    #[test]
    fn a_sliders_and_toggles_thumb_and_track_come_from_their_parts() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let css = ":root { --surface: #ffffff; --control-border: #555555 }
            .slider-thumb { background: #ff0000; border-color: #00ff00; border-width: 2px; height: 10px; border-radius: 2px }
            .slider-track { height: 6px }
            .toggle-thumb { height: 12px; background: #0000ff }";
        let scope = Scope::system(std::sync::Arc::new(Sheet::parse(css).strict().unwrap()), false);
        let part = |class: &str| {
            let p = props(json!({"class": class}));
            scope.compute(&scope.root(None), &NodeInfo::of(NodeKind::Rect, &p))
        };
        let run = |kind: NodeKind, extra: serde_json::Value, parts: Option<Parts>| {
            let p = props(extra);
            let style = scope.compute(&scope.root(None), &NodeInfo::of(kind, &p));
            let node = Node { kind, props: p, children: Vec::new(), parent: None };
            let mut layer = Layer::default();
            let rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 20.0 };
            draw(1, &node, rect, Rect::INFINITE, &style, parts.as_ref(), &mut layer);
            layer.quads
        };
        // Track, filled part, thumb.
        let q = run(NodeKind::Slider, json!({"value": 50}), None);
        assert_eq!(
            (q[0].rect.h, q[2].rect.w, q[2].border_width, q[2].radius),
            (4.0, 16.0, 1.5, 8.0),
            "the defaults"
        );
        let parts = Parts::Thumb {
            thumb: Box::new(part("slider-thumb")),
            track: Some(Box::new(part("slider-track"))),
        };
        let q = run(NodeKind::Slider, json!({"value": 50}), Some(parts));
        assert_eq!((q[0].rect, q[0].radius), (Rect { x: 5.0, y: 7.0, w: 90.0, h: 6.0 }, 3.0));
        assert_eq!(q[2].rect, Rect { x: 45.0, y: 5.0, w: 10.0, h: 10.0 });
        assert_eq!(
            (q[2].color, q[2].border_color, q[2].border_width, q[2].radius),
            (Rgba([255, 0, 0, 255]), Rgba([0, 255, 0, 255]), 2.0, 2.0)
        );
        // A toggle's track grows with its thumb.
        let parts = Parts::Thumb { thumb: Box::new(part("toggle-thumb")), track: None };
        let q = run(NodeKind::Toggle, json!({"checked": true}), Some(parts));
        assert_eq!((q[0].rect.w, q[0].rect.h), (26.0, 16.0));
        assert_eq!((q[1].rect.x, q[1].rect.w, q[1].color), (12.0, 12.0, Rgba([0, 0, 255, 255])));
    }

    #[test]
    fn a_rect_with_a_border_gradient_draws_it_on_its_quad() {
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let node = Node {
            kind: NodeKind::Rect,
            props: props(json!({"border_width": 4, "border_gradient": ["#ff0000", "#0000ff"]})),
            children: Vec::new(),
            parent: None,
        };
        let mut layer = Layer::default();
        let rect = Rect { x: 0.0, y: 0.0, w: 40.0, h: 20.0 };
        draw(1, &node, rect, Rect::INFINITE, &style, None, &mut layer);
        let quad = &layer.quads[0];
        assert_eq!(quad.border_width, 4.0);
        assert!(quad.gradient.is_none());
        assert_eq!(quad.border_gradient.as_ref().map(|b| b.mode), Some(BorderMode::Layered));
    }

    #[test]
    fn a_rects_gradient_props_make_it_radial() {
        let shape = |v: serde_json::Value| gradient_shape(&props(v), "");
        let radial = |circle, center: [f32; 2], size| GradientShape::Radial {
            circle,
            center: center.map(Length::fraction),
            size,
        };
        let mid = [0.5, 0.5];
        // Linear unless told otherwise; the radial props alone change nothing.
        assert_eq!(shape(json!({"gradient_size": 30})), GradientShape::Linear { angle: 180.0 });
        assert_eq!(shape(json!({"gradient_shape": "conic"})), GradientShape::Linear { angle: 180.0 });
        // CSS's defaults: centred, out to the farthest corner.
        assert_eq!(shape(json!({"gradient_shape": "ellipse"})), radial(false, mid, Extent::FarthestCorner));
        assert_eq!(shape(json!({"gradient_shape": "circle"})), radial(true, mid, Extent::FarthestCorner));
        let off = json!({"gradient_shape": "circle", "gradient_center": [0.25, 1.5], "gradient_size": "closest-side"});
        assert_eq!(shape(off), radial(true, [0.25, 1.5], Extent::ClosestSide));
        for (name, extent) in [
            ("farthest-side", Extent::FarthestSide),
            ("closest-corner", Extent::ClosestCorner),
            ("farthest-corner", Extent::FarthestCorner),
        ] {
            assert_eq!(
                shape(json!({"gradient_shape": "ellipse", "gradient_size": name})),
                radial(false, mid, extent)
            );
        }
        // A radius in px, or an ellipse's two.
        assert_eq!(
            shape(json!({"gradient_shape": "circle", "gradient_size": 40})),
            radial(true, mid, Extent::Px(40.0, 40.0))
        );
        let two = json!({"gradient_shape": "ellipse", "gradient_size": [40, 20]});
        assert_eq!(shape(two), radial(false, mid, Extent::Px(40.0, 20.0)));
        // What it can't read is the default, as CSS drops a bad declaration: a
        // circle with two radii, a negative one, an unknown keyword, a centre that
        // isn't two numbers.
        for bad in [
            json!({"gradient_shape": "circle", "gradient_size": [40, 20]}),
            json!({"gradient_shape": "circle", "gradient_size": -5}),
            json!({"gradient_shape": "circle", "gradient_size": "huge"}),
            json!({"gradient_shape": "circle", "gradient_center": [0.1]}),
            json!({"gradient_shape": "circle", "gradient_center": ["a", 0.1]}),
        ] {
            assert_eq!(shape(bad.clone()), radial(true, mid, Extent::FarthestCorner), "{bad}");
        }
        // And the colours are the same whatever the shape.
        let sheet = std::sync::Arc::new(crate::style::Sheet::system());
        let style = crate::style::Scope::system(sheet, false).root(None);
        let ring = json!({"gradient": ["#ff0000", "#0000ff"], "gradient_shape": "circle"});
        assert_eq!(stops_of(ring, &style), stops_of(json!({"gradient": ["#ff0000", "#0000ff"]}), &style));
    }

    #[test]
    fn a_list_of_colours_shades_through_them_where_its_stops_say() {
        let sheet = std::sync::Arc::new(crate::style::Sheet::system());
        let style = crate::style::Scope::system(sheet, false).root(None);
        let (r, g, b) = (Rgba([255, 0, 0, 255]), Rgba([0, 255, 0, 255]), Rgba([0, 0, 255, 255]));
        // Evenly, the Rect's own colour not among them.
        let even = stops_of(json!({"gradient": ["#ff0000", "#00ff00", "#0000ff"]}), &style);
        assert_eq!(even, Some(vec![(r, 0.0), (g, 0.5), (b, 1.0)]));
        // Where `gradient_stops` puts them, one per colour.
        let placed =
            json!({"gradient": ["#ff0000", "#00ff00", "#0000ff"], "gradient_stops": [0.1, 0.25, 0.9]});
        assert_eq!(stops_of(placed, &style), Some(vec![(r, 0.1), (g, 0.25), (b, 0.9)]));
        // Not one each, or not all numbers: evenly again.
        let short = json!({"gradient": ["#ff0000", "#00ff00", "#0000ff"], "gradient_stops": [0.1, 0.9]});
        assert_eq!(stops_of(short, &style), even);
        let words = json!({"gradient": ["#ff0000", "#00ff00", "#0000ff"], "gradient_stops": ["a", 0.5, 1]});
        assert_eq!(stops_of(words, &style), even);
        // Sixteen at most: a seventeenth is left out.
        let many = json!({"gradient": vec!["#ff0000"; MAX_STOPS + 1]});
        assert_eq!(stops_of(many, &style).map(|s| s.len()), Some(MAX_STOPS));
        // Theme variables resolve; one that doesn't means no gradient, as does one colour.
        assert!(stops_of(json!({"gradient": ["$desktop", "$accent", "$desktop-end"]}), &style).is_some());
        assert_eq!(stops_of(json!({"gradient": ["#ff0000", "$no-such-colour"]}), &style), None);
        assert_eq!(stops_of(json!({"gradient": ["#ff0000"]}), &style), None);
    }

    #[test]
    fn graph_bars_stand_right_aligned_in_their_slots() {
        let rect = Rect { x: 10.0, y: 20.0, w: 100.0, h: 50.0 };
        let bars = graph_bars(rect, &props(json!({"values": [0.5, 0.0, 1.0], "count": 10})));
        // Two bars: the zero draws nothing. Slots are 10 wide, the last three used.
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0], Rect { x: 80.0, y: 45.0, w: 9.0, h: 25.0 });
        assert_eq!(bars[1], Rect { x: 100.0, y: 20.0, w: 9.0, h: 50.0 });
    }

    #[test]
    fn graph_values_are_clamped_and_capped() {
        let rect = Rect { x: 0.0, y: 0.0, w: 60.0, h: 10.0 };
        let bars = graph_bars(rect, &props(json!({"values": [2.0, -1.0, "x", null]}))); // no count: 4 slots
        assert_eq!(bars, vec![Rect { x: 0.0, y: 0.0, w: 14.0, h: 10.0 }]);
        // Past the cap only the newest values show, each in a thin slot with no gap.
        let many: Vec<f64> = (0..MAX_GRAPH_VALUES + 5).map(|i| if i < 5 { 0.0 } else { 1.0 }).collect();
        let bars = graph_bars(Rect { w: 300.0, ..rect }, &props(json!({"values": many})));
        assert_eq!(bars.len(), MAX_GRAPH_VALUES);
        assert_eq!(bars[0].w, 0.5);
        assert!(graph_bars(rect, &props(json!({}))).is_empty());
        assert!(graph_bars(Rect { w: 0.0, ..rect }, &props(json!({"values": [1]}))).is_empty());
    }
}
