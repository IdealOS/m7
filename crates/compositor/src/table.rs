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
//! for a growing column, the fixed one after it), held in the list's `_widths`
//! until the app sets `columns` again; the app hears the new widths once, in a
//! `columns` event, when the drag ends. Clicking a sortable column's title sends
//! a `sort` event naming its key: sorting is the app's, since it has the data.
//!
//! Everything here is geometry, worked out from props alone, so layout, drawing
//! and hit-testing agree.

use protocol::Props;
use serde_json::{Map, Value, json};

use crate::scene::{Align, Rect};

/// The header row's height.
pub const HEADER: f32 = 28.0;
/// Space either side of a cell, inside its column.
pub const CELL_PAD: f32 = 8.0;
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
pub fn body(rect: Rect, p: &Props) -> Rect {
    if is_table(p) {
        let h = HEADER.min(rect.h);
        Rect { y: rect.y + h, h: rect.h - h, ..rect }
    } else {
        rect
    }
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
pub fn header_hit(p: &Props, rect: Rect, x: f32, y: f32) -> Option<Hit> {
    if !is_table(p) || y < rect.y || y >= rect.y + HEADER.min(rect.h) || x < rect.x || x >= rect.x + rect.w {
        return None;
    }
    let cols = columns(p);
    let spans = spans(&cols, rect.w);
    let at = x - rect.x;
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
/// `dx` pixels from where it was when the columns were `start`: that column
/// grows or shrinks, or, if it's one that takes spare space (whose width
/// follows the table's), the fixed column after it does, the other way.
pub fn resized(start: &[Column], n: usize, dx: f32) -> Map<String, Value> {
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
        assert_eq!(body(rect, &table()), Rect { y: 20.0 + HEADER, h: 300.0 - HEADER, ..rect });
        assert_eq!(body(rect, &props(json!({"row_height": 28}))), rect, "a plain list has no header");
    }

    #[test]
    fn presses_in_the_header_find_dividers_and_titles() {
        let rect = Rect { x: 10.0, y: 20.0, w: 400.0, h: 300.0 };
        let p = table();
        assert_eq!(header_hit(&p, rect, 30.0, 30.0), Some(Hit::Title(0)));
        assert_eq!(header_hit(&p, rect, 10.0 + 40.0 + 3.0, 30.0), Some(Hit::Divider(0)));
        assert_eq!(header_hit(&p, rect, 200.0, 30.0), Some(Hit::Title(1)));
        assert_eq!(header_hit(&p, rect, 10.0 + 340.0 - 2.0, 30.0), Some(Hit::Divider(1)));
        assert_eq!(
            header_hit(&p, rect, 10.0 + 399.0, 30.0),
            Some(Hit::Title(2)),
            "the last edge is the table's"
        );
        assert_eq!(header_hit(&p, rect, 200.0, 20.0 + HEADER + 1.0), None, "below the header");
    }

    #[test]
    fn dragging_a_divider_resizes_its_column_or_the_one_after_a_growing_one() {
        let cols = columns(&table());
        let w = |m: &Map<String, Value>, k: &str| m[k].as_f64().unwrap();
        let m = resized(&cols, 0, 25.0);
        assert_eq!((w(&m, "n"), w(&m, "title"), w(&m, "time")), (65.0, 120.0, 60.0));
        assert_eq!(w(&resized(&cols, 0, -100.0), "n"), MIN_WIDTH as f64, "no narrower than the least");
        // Title grows to fill, so moving its right edge resizes Time instead.
        let m = resized(&cols, 1, -30.0);
        assert_eq!((w(&m, "title"), w(&m, "time")), (120.0, 90.0));
        assert_eq!(w(&resized(&cols, 1, 30.0), "time"), 50.0, "its own least");
        // Held widths come back as the columns' widths.
        let mut p = table();
        p.insert("_widths".into(), Value::Object(m));
        assert_eq!(columns(&p)[2].width, 90.0);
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
}
