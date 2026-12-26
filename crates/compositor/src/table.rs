//! Tables: virtual lists with columns.
//!
//! A `vlist` with a `columns` prop is a table. Each column is
//! `{key, title, width, min_width?, grow?, align?, sortable?}`. The compositor draws
//! a header row above the rows (the titles, the dividers between columns, and an
//! arrow on the column named by the `sort` prop, `{key, dir: "asc" | "desc"}`), and
//! lays out each row's children into the columns: the first child in the first
//! column, and so on, each inset by [`CELL_PAD`] either side.
//!
//! Columns keep their `width`; space left over goes to the columns with `grow`,
//! in proportion. Dragging the divider at a column's right edge resizes it (or,
//! for a growing column, the one after it, the other way), held in the list's `_widths`
//! until the app sets `columns` again; the app hears the new widths once, in a
//! `columns` event, when the drag ends. Clicking a sortable column's title sends
//! a `sort` event naming its key: sorting is the app's, since it has the data.
//!
//! Columns wider in all than the table scroll sideways: the header and the rows
//! move together by the list's `_scroll_x` (trackpad, Shift-wheel, the Left and
//! Right keys, or the thumb along the bottom). So does any list given a
//! `content_width` wider than it (a document's pages, zoomed in).
//!
//! Everything here is geometry, worked out from props alone, so layout, drawing
//! and hit-testing agree.

use protocol::Props;
use serde_json::{Map, Value, json};

use crate::scene::{Align, Rect};

/// The header row's height, where the sheet doesn't give `.table-header` one.
pub const HEADER: f32 = 28.0;
/// Space either side of a cell, inside its column, where the sheet doesn't give
/// `.table-header` side padding.
pub const CELL_PAD: f32 = 8.0;

/// A table's header height and the room either side of each cell: the sheet's
/// `.table-header` `height` and `padding-left`, a part of the table styled as if
/// it were a rect of that class inside it (see `Scene::part_style`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub header: f32,
    pub pad: f32,
    /// A scrollbar thumb's thickness, and while hovered or dragged.
    pub bar: f32,
    pub bar_wide: f32,
    /// Its corners: half its thickness (round) unless a sheet says.
    pub bar_radius: Option<f32>,
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics { header: HEADER, pad: CELL_PAD, bar: 4.0, bar_wide: 8.0, bar_radius: None }
    }
}

impl Metrics {
    /// From the style of a table's `.table-header` part.
    pub fn of(style: &crate::style::Style) -> Metrics {
        Metrics { header: style.height.unwrap_or(HEADER), pad: style.pad(3, CELL_PAD), ..Metrics::default() }
    }

    /// With the scrollbar a scope's sheets give (see
    /// [`crate::style::Scope::scrollbar`]): `.scrollbar`'s `height` its
    /// thickness and `border-radius` its corners, and `.scrollbar-wide`'s
    /// `height` its thickness while hovered or dragged (a class, as a `:hover`
    /// rule can't change sizes).
    pub fn with_scrollbar(self, bar: crate::style::Scrollbar) -> Metrics {
        let d = Metrics::default();
        let thick = bar.thick.unwrap_or(d.bar).clamp(1.0, MAX_BAR);
        Metrics {
            bar: thick,
            bar_wide: bar.wide.unwrap_or(d.bar_wide.max(thick)).clamp(1.0, MAX_BAR),
            bar_radius: bar.radius,
            ..self
        }
    }

    /// How far in from a view's edge the pointer is on its scrollbar.
    pub fn zone(&self) -> f32 {
        (self.bar_wide + 4.0).max(12.0)
    }

    /// The corner radius of a thumb `thickness` thick.
    pub fn bar_corner(&self, thickness: f32) -> f32 {
        self.bar_radius.unwrap_or(thickness / 2.0).min(thickness / 2.0)
    }
}

/// The thickest a scrollbar thumb can be.
pub const MAX_BAR: f32 = 24.0;
/// How near a divider the pointer must be to resize a column.
pub const GRAB: f32 = 4.0;
/// The narrowest a column can be made.
pub const MIN_WIDTH: f32 = 24.0;

/// One column, from the `columns` prop.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub key: String,
    pub title: String,
    /// Its width before any space left over is shared out.
    pub width: f32,
    pub min: f32,
    pub grow: f32,
    pub align: Align,
    pub sortable: bool,
}

/// A list's columns: none unless it's a table. Widths from a drag in progress
/// (`_widths`, by key) override the app's.
pub fn columns(p: &Props) -> Vec<Column> {
    let held = p.get("_widths").and_then(Value::as_object);
    let Some(list) = p.get("columns").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(Value::as_object)
        .map(|c| {
            let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
            let n = |k: &str, d: f32| c.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32);
            let key = s("key");
            let min = n("min_width", MIN_WIDTH).max(MIN_WIDTH);
            let width = held
                .and_then(|h| h.get(&key))
                .and_then(Value::as_f64)
                .map_or(n("width", 120.0), |v| v as f32)
                .max(min);
            Column {
                title: s("title"),
                width,
                min,
                grow: n("grow", 0.0).max(0.0),
                align: match c.get("align").and_then(Value::as_str) {
                    Some("right") => Align::Right,
                    Some("center") => Align::Center,
                    _ => Align::Left,
                },
                sortable: c.get("sortable").and_then(Value::as_bool) == Some(true),
                key,
            }
        })
        .collect()
}

/// Whether props `p` make a list a table.
pub fn is_table(p: &Props) -> bool {
    p.get("columns").and_then(Value::as_array).is_some_and(|c| !c.is_empty())
}

/// The part of a list at `rect` that shows rows: below the header, for a table.
pub fn body(rect: Rect, p: &Props, m: Metrics) -> Rect {
    if is_table(p) {
        let h = m.header.min(rect.h);
        Rect { y: rect.y + h, h: rect.h - h, ..rect }
    } else {
        rect
    }
}

/// How wide a list's rows are, shown `view` wide: the view's width, or more
/// when a table's columns don't fit or its `content_width` is wider (then it
/// scrolls sideways).
pub fn content_width(p: &Props, view: f32) -> f32 {
    let fixed: f32 = columns(p).iter().map(|c| c.width).sum();
    let wanted = p.get("content_width").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    view.max(fixed).max(wanted)
}

/// How far a list shown `view` wide can scroll sideways.
pub fn scroll_x_extent(p: &Props, view: f32) -> f32 {
    (content_width(p, view) - view).max(0.0)
}

/// How far a table at `rect` is scrolled sideways, kept within what it can.
pub fn scroll_x(p: &Props, rect: Rect) -> f32 {
    let at = p.get("_scroll_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    at.clamp(0.0, scroll_x_extent(p, rect.w))
}

/// Where a list at `rect` draws the thumb of its sideways scrollbar, along the
/// bottom, if its rows are wider than it: 4 pixels tall, 8 while dragged.
pub fn x_thumb(rect: Rect, p: &Props, m: Metrics) -> Option<Rect> {
    let content = content_width(p, rect.w);
    if content <= rect.w + 0.5 {
        return None;
    }
    let view = body(rect, p, m);
    let w = (view.w * view.w / content).max(24.0).min(view.w);
    let x = view.x + (view.w - w) * (scroll_x(p, rect) / (content - view.w)).clamp(0.0, 1.0);
    let h = if p.get("_thumb_x").is_some_and(|v| !v.is_null()) { m.bar_wide } else { m.bar };
    Some(Rect { x, y: view.y + view.h - h - 2.0, w, h })
}

/// Each column's left edge and width across `width`: its own width, plus its
/// share (by `grow`) of what's left over.
pub fn spans(columns: &[Column], width: f32) -> Vec<(f32, f32)> {
    let fixed: f32 = columns.iter().map(|c| c.width).sum();
    let growth: f32 = columns.iter().map(|c| c.grow).sum();
    let spare = (width - fixed).max(0.0);
    let mut x = 0.0;
    columns
        .iter()
        .map(|c| {
            let w = c.width + if growth > 0.0 { spare * c.grow / growth } else { 0.0 };
            let span = (x, w);
            x += w;
            span
        })
        .collect()
}

/// What a press in a table's header is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The divider at column `n`'s right edge.
    Divider(usize),
    /// Column `n`'s title.
    Title(usize),
}

/// What's at (`x`, `y`) in the header of the table at `rect`, if it's there.
pub fn header_hit(p: &Props, rect: Rect, m: Metrics, x: f32, y: f32) -> Option<Hit> {
    if !is_table(p) || y < rect.y || y >= rect.y + m.header.min(rect.h) || x < rect.x || x >= rect.x + rect.w
    {
        return None;
    }
    let cols = columns(p);
    let spans = spans(&cols, content_width(p, rect.w));
    let at = x - rect.x + scroll_x(p, rect);
    // A divider first: they sit across two titles' edges. Every column's right
    // edge but the last's, which is the table's edge.
    for (i, &(left, w)) in spans.iter().enumerate().take(spans.len().saturating_sub(1)) {
        if (at - (left + w)).abs() <= GRAB {
            return Some(Hit::Divider(i));
        }
    }
    spans.iter().position(|&(left, w)| at >= left && at < left + w).map(Hit::Title)
}

/// The widths (by key) after dragging the divider at column `n`'s right edge
/// `dx` pixels from where it was when the columns were `start`, laid out across
/// `width`: that column grows or shrinks, or, if it's one that takes spare space
/// (whose width follows the table's), the fixed column after it does, the other
/// way. Between two that take spare space, one gives the other what it gains.
pub fn resized(start: &[Column], width: f32, n: usize, dx: f32) -> Map<String, Value> {
    if let (Some(a), Some(b)) = (start.get(n), start.get(n + 1))
        && a.grow > 0.0
        && b.grow > 0.0
    {
        return traded(start, width, n, dx);
    }
    let mut widths: Vec<f32> = start.iter().map(|c| c.width).collect();
    if let Some(c) = start.get(n) {
        if c.grow == 0.0 {
            widths[n] = (c.width + dx).max(c.min);
        } else if let Some(next) = start.get(n + 1).filter(|next| next.grow == 0.0) {
            widths[n + 1] = (next.width - dx).max(next.min);
        }
    }
    start.iter().zip(widths).map(|(c, w)| (c.key.clone(), json!(w.round()))).collect()
}

/// [`resized`] where columns `n` and `n + 1` both take spare space: the edge
/// between them moves, and every other column stays as it's shown. The spare
/// space stays spare, so they go on following the table's width, except what
/// must become a column's own for one of the two to get down to its least.
fn traded(start: &[Column], width: f32, n: usize, dx: f32) -> Map<String, Value> {
    let mut shown: Vec<f32> = spans(start, width).into_iter().map(|(_, w)| w).collect();
    let dx = dx.min(shown[n + 1] - start[n + 1].min).max(start[n].min - shown[n]);
    shown[n] += dx;
    shown[n + 1] -= dx;
    let growth: f32 = start.iter().map(|c| c.grow).sum();
    let spare = (width - start.iter().map(|c| c.width).sum::<f32>()).max(0.0);
    let spare = (n..=n + 1)
        .map(|i| (shown[i] - start[i].min) * growth / start[i].grow)
        .fold(spare, f32::min)
        .max(0.0);
    // Rounded down, so they never add up to more than the table and scroll it
    // (but not for the hair a sum of floats can fall short by).
    let own = |c: &Column, shown: f32| (shown - spare * c.grow / growth + 0.01).floor();
    start.iter().zip(shown).map(|(c, w)| (c.key.clone(), json!(own(c, w)))).collect()
}

/// The column the `sort` prop names, and whether it sorts descending.
pub fn sorted(p: &Props) -> Option<(String, bool)> {
    let s = p.get("sort")?.as_object()?;
    let key = s.get("key")?.as_str()?.to_owned();
    Some((key, s.get("dir").and_then(Value::as_str) == Some("desc")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    fn table() -> Props {
        props(json!({"columns": [
            {"key": "n", "title": "#", "width": 40, "align": "right"},
            {"key": "title", "title": "Title", "width": 120, "grow": 1, "sortable": true},
            {"key": "time", "title": "Time", "width": 60, "min_width": 50, "align": "right", "sortable": true},
        ]}))
    }

    #[test]
    fn a_sheets_scrollbar_parts_size_the_thumb_and_where_it_takes_the_pointer() {
        use crate::style::{Scope, Sheet};
        let scope = Scope::system(
            std::sync::Arc::new(
                Sheet::parse(
                    ".scrollbar { height: 10px; border-radius: 1px } .scrollbar-wide { height: 14px }",
                )
                .strict()
                .unwrap(),
            ),
            false,
        );
        let d = Metrics::default();
        assert_eq!((d.bar, d.bar_wide, d.zone(), d.bar_corner(4.0)), (4.0, 8.0, 12.0, 2.0), "the defaults");
        let m = Metrics::default().with_scrollbar(scope.scrollbar());
        assert_eq!((m.bar, m.bar_wide, m.zone(), m.bar_corner(10.0)), (10.0, 14.0, 18.0, 1.0));
        let rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 };
        let thumb = |p: Value| crate::draw::scroll_thumb(rect, &props(p), m).unwrap();
        assert_eq!(thumb(json!({"_content": 400})).w, 10.0);
        assert_eq!(thumb(json!({"_content": 400, "_thumb": "hover"})).w, 14.0);
    }

    #[test]
    fn columns_keep_their_widths_and_growing_ones_take_whats_left() {
        let cols = columns(&table());
        assert_eq!(cols.len(), 3);
        assert_eq!((cols[0].align, cols[1].grow, cols[2].min), (Align::Right, 1.0, 50.0));
        assert_eq!(spans(&cols, 400.0), [(0.0, 40.0), (40.0, 300.0), (340.0, 60.0)]);
        // Narrower than the columns: nothing grows, and the last runs off the edge.
        assert_eq!(spans(&cols, 100.0), [(0.0, 40.0), (40.0, 120.0), (160.0, 60.0)]);
        assert!(columns(&props(json!({}))).is_empty());
        assert!(!is_table(&props(json!({"columns": []}))));
    }

    #[test]
    fn the_header_sits_above_the_rows() {
        let rect = Rect { x: 10.0, y: 20.0, w: 400.0, h: 300.0 };
        assert_eq!(
            body(rect, &table(), Metrics::default()),
            Rect { y: 20.0 + HEADER, h: 300.0 - HEADER, ..rect }
        );
        assert_eq!(
            body(rect, &props(json!({"row_height": 28})), Metrics::default()),
            rect,
            "a plain list has no header"
        );
    }

    #[test]
    fn presses_in_the_header_find_dividers_and_titles() {
        let rect = Rect { x: 10.0, y: 20.0, w: 400.0, h: 300.0 };
        let p = table();
        assert_eq!(header_hit(&p, rect, Metrics::default(), 30.0, 30.0), Some(Hit::Title(0)));
        assert_eq!(header_hit(&p, rect, Metrics::default(), 10.0 + 40.0 + 3.0, 30.0), Some(Hit::Divider(0)));
        assert_eq!(header_hit(&p, rect, Metrics::default(), 200.0, 30.0), Some(Hit::Title(1)));
        assert_eq!(header_hit(&p, rect, Metrics::default(), 10.0 + 340.0 - 2.0, 30.0), Some(Hit::Divider(1)));
        assert_eq!(
            header_hit(&p, rect, Metrics::default(), 10.0 + 399.0, 30.0),
            Some(Hit::Title(2)),
            "the last edge is the table's"
        );
        assert_eq!(
            header_hit(&p, rect, Metrics::default(), 200.0, 20.0 + HEADER + 1.0),
            None,
            "below the header"
        );
    }

    #[test]
    fn dragging_a_divider_resizes_its_column_or_the_one_after_a_growing_one() {
        let cols = columns(&table());
        let w = |m: &Map<String, Value>, k: &str| m[k].as_f64().unwrap();
        let m = resized(&cols, 400.0, 0, 25.0);
        assert_eq!((w(&m, "n"), w(&m, "title"), w(&m, "time")), (65.0, 120.0, 60.0));
        assert_eq!(w(&resized(&cols, 400.0, 0, -100.0), "n"), MIN_WIDTH as f64, "no narrower than the least");
        // Title grows to fill, so moving its right edge resizes Time instead.
        let m = resized(&cols, 400.0, 1, -30.0);
        assert_eq!((w(&m, "title"), w(&m, "time")), (120.0, 90.0));
        assert_eq!(w(&resized(&cols, 400.0, 1, 30.0), "time"), 50.0, "its own least");
        // Held widths come back as the columns' widths.
        let mut p = table();
        p.insert("_widths".into(), Value::Object(m));
        assert_eq!(columns(&p)[2].width, 90.0);
    }

    #[test]
    fn dragging_the_divider_between_two_growing_columns_moves_it() {
        // The Reader's documents: Name and Title share what's left over.
        let mut p = props(json!({"columns": [
            {"key": "name", "width": 160, "grow": 1},
            {"key": "title", "width": 180, "grow": 1},
            {"key": "tags", "width": 150, "grow": 2},
            {"key": "pages", "width": 70},
        ]}));
        let start = columns(&p);
        // 560 of 960: 400 spare, so they're shown 260, 280, 350 and 70 wide.
        let mut shown = |width: f32, dx: f32| {
            p.insert("_widths".into(), Value::Object(resized(&start, width, 0, dx)));
            assert_eq!(content_width(&p, width), width.max(560.0), "it never makes the table scroll");
            spans(&columns(&p), width).into_iter().map(|(_, w)| w).collect::<Vec<_>>()
        };
        assert_eq!(shown(960.0, 0.0), [260.0, 280.0, 350.0, 70.0]);
        assert_eq!(shown(960.0, 50.0), [310.0, 230.0, 350.0, 70.0]);
        assert_eq!(shown(960.0, -50.0), [210.0, 330.0, 350.0, 70.0]);
        // Down to the least either can be, past its share of the spare space.
        assert_eq!(shown(960.0, -500.0), [24.0, 516.0, 350.0, 70.0]);
        assert_eq!(shown(960.0, 500.0), [516.0, 24.0, 350.0, 70.0]);
        // With nothing to spare, too.
        assert_eq!(shown(400.0, 30.0), [190.0, 150.0, 150.0, 70.0]);
        // What's spare still is, for when the table's width changes.
        let m = resized(&start, 960.0, 0, 50.0);
        assert_eq!(Value::Object(m), json!({"name": 210.0, "title": 130.0, "tags": 150.0, "pages": 70.0}));
    }

    #[test]
    fn columns_wider_than_the_table_scroll_sideways_header_and_all() {
        let rect = Rect { x: 10.0, y: 20.0, w: 150.0, h: 300.0 };
        let mut p = table();
        // 40 + 120 + 60 = 220 in a table 150 wide.
        assert_eq!((content_width(&p, rect.w), scroll_x_extent(&p, rect.w)), (220.0, 70.0));
        assert_eq!(content_width(&p, 400.0), 400.0, "wide enough: no scrolling");
        let t = x_thumb(rect, &p, Metrics::default()).expect("a thumb along the bottom");
        assert_eq!((t.x, t.y + t.h), (10.0, 20.0 + 300.0 - 2.0));
        assert!((t.w - 150.0 * 150.0 / 220.0).abs() < 0.01);
        assert_eq!(header_hit(&p, rect, Metrics::default(), 10.0 + 145.0, 30.0), Some(Hit::Title(1)));
        p.insert("_scroll_x".into(), json!(500));
        assert_eq!(scroll_x(&p, rect), 70.0, "no further than the columns go");
        // Scrolled to the end, the right of the view is the last column's.
        assert_eq!(header_hit(&p, rect, Metrics::default(), 10.0 + 145.0, 30.0), Some(Hit::Title(2)));
        assert_eq!(
            header_hit(&p, rect, Metrics::default(), 10.0 + 160.0 - 70.0 + 2.0, 30.0),
            Some(Hit::Divider(1))
        );
        assert_eq!(
            x_thumb(rect, &p, Metrics::default()).unwrap().x
                + x_thumb(rect, &p, Metrics::default()).unwrap().w,
            160.0
        );
        assert_eq!(x_thumb(Rect { w: 400.0, ..rect }, &p, Metrics::default()), None);
    }

    #[test]
    fn the_sort_prop_names_a_column_and_a_direction() {
        assert_eq!(
            sorted(&props(json!({"sort": {"key": "time", "dir": "desc"}}))),
            Some(("time".into(), true))
        );
        assert_eq!(sorted(&props(json!({"sort": {"key": "title"}}))), Some(("title".into(), false)));
        assert_eq!(sorted(&props(json!({}))), None);
    }

    #[test]
    fn a_sheets_table_header_gives_its_height_and_cell_padding() {
        use crate::style::{NodeInfo, Scope, Sheet};
        let sheet = Sheet::parse(".table-header { height: 30px; padding: 0 4px }").strict().unwrap();
        let scope = Scope::system(std::sync::Arc::new(sheet), false);
        let info =
            NodeInfo { kind: protocol::NodeKind::Rect, classes: vec!["table-header"], states: Vec::new() };
        let style = scope.compute(&scope.root(None), &info);
        assert_eq!(Metrics::of(&style), Metrics { header: 30.0, pad: 4.0, ..Metrics::default() });
        let plain = scope.compute(&scope.root(None), &NodeInfo { classes: Vec::new(), ..info });
        assert_eq!(Metrics::of(&plain), Metrics::default(), "28px and 8px where the sheet says nothing");
    }
}
