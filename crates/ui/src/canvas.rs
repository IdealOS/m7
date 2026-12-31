//! Canvases: pannable, zoomable areas with document coordinates of their own,
//! for drawings and slides.
//!
//! A canvas's children aren't laid out. Each sits at its own `x` and `y` in the
//! document (logical px at zoom 1), and is drawn through one view transform
//! that maps the document onto the canvas. Panning and zooming change only that
//! transform, so the children's geometry stays as it was: a frame where only the
//! view moved draws the same items through a different matrix.
//!
//! The view is where the document's point at the canvas's top left is, and the
//! zoom. The app sets it with `view: {x, y, zoom}`. The compositor moves it as the
//! pointer pans and zooms, in `_view`, and tells the app with a `view` event of
//! the same shape. With `page: [w, h]` the canvas shows that page instead,
//! scaled to fit and centred, and doesn't pan or zoom: a slide. With
//! `bounds: [w, h]` it pans as far as the edges of an area that size, and no further.
//! Canvases of a window with the same `link_x` or `link_y` pan that way as one: a
//! spreadsheet's column letters over its cells.

use serde_json::{Value, json};

use protocol::Props;

use crate::scene::Rect;
use crate::transform::Affine;

/// How far out zoom goes, unless the canvas says (`zoom_min`, `zoom_max`).
pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 32.0;

/// Room kept round each child when culling, in document units, for what draws
/// past its rectangle (shadows, a stroke's outer half).
pub const CULL_MARGIN: f32 = 64.0;

/// Where a canvas looks: the document point at its top left, and the zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl View {
    pub const HOME: View = View { x: 0.0, y: 0.0, zoom: 1.0 };

    pub fn from_value(v: &Value) -> Option<View> {
        let n = |k: &str| v.get(k).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite());
        v.is_object().then(|| View {
            x: n("x").unwrap_or(0.0),
            y: n("y").unwrap_or(0.0),
            zoom: n("zoom").unwrap_or(1.0),
        })
    }

    pub fn to_value(self) -> Value {
        // Rounded, so events read cleanly and echoes compare equal.
        let r = |n: f32| ((n as f64) * 1000.0).round() / 1000.0;
        json!({"x": r(self.x), "y": r(self.y), "zoom": r(self.zoom)})
    }

    /// The same view zoomed by `factor` about the point (`px`, `py`) on the
    /// canvas (logical px from its top left), which stays put. Zoom keeps to
    /// the canvas's limits.
    pub fn zoomed(self, factor: f32, px: f32, py: f32, p: &Props) -> View {
        let (lo, hi) = limits(p);
        let zoom = (self.zoom * factor).clamp(lo, hi);
        // The document point under (px, py) before, and after.
        let (dx, dy) = (self.x + px / self.zoom, self.y + py / self.zoom);
        View { x: dx - px / zoom, y: dy - py / zoom, zoom }
    }

    /// Moved by (`dx`, `dy`) logical px on screen.
    pub fn panned(self, dx: f32, dy: f32) -> View {
        View { x: self.x + dx / self.zoom, y: self.y + dy / self.zoom, ..self }
    }
}

/// The canvas's zoom limits.
pub fn limits(p: &Props) -> (f32, f32) {
    let n = |k: &str, d: f32| p.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32);
    let lo = n("zoom_min", ZOOM_MIN).max(1e-3);
    (lo, n("zoom_max", ZOOM_MAX).max(lo))
}

/// The page a canvas shows, in page mode.
pub fn page(p: &Props) -> Option<(f32, f32)> {
    let a = p.get("page")?.as_array()?;
    let w = a.first()?.as_f64()? as f32;
    let h = a.get(1)?.as_f64()? as f32;
    (w > 0.0 && h > 0.0).then_some((w, h))
}

/// The area a canvas's view stays in, from the document's origin, if it has one.
fn bounds(p: &Props) -> Option<(f32, f32)> {
    let a = p.get("bounds")?.as_array()?;
    let n = |i: usize| a.get(i).and_then(Value::as_f64).map(|n| n as f32).filter(|n| *n >= 0.0);
    Some((n(0)?, n(1)?))
}

/// `v` moved as little as shows nothing past the canvas's `bounds`. An area smaller
/// than the canvas, `w` by `h`, sits at its top left.
pub fn within_bounds(v: View, p: &Props, w: f32, h: f32) -> View {
    let Some((bw, bh)) = bounds(p) else { return v };
    let keep = |at: f32, size: f32, shown: f32| at.min(size - shown / v.zoom).max(0.0);
    View { x: keep(v.x, bw, w), y: keep(v.y, bh, h), ..v }
}

/// Where a canvas of props `p`, `w` by `h`, looks now.
pub fn view(p: &Props, w: f32, h: f32) -> View {
    if let Some((pw, ph)) = page(p) {
        // Fitted and centred: letterboxed one way or the other.
        let zoom = (w / pw).min(h / ph).max(1e-3);
        return View { x: -(w / zoom - pw) / 2.0, y: -(h / zoom - ph) / 2.0, zoom };
    }
    let v = p.get("_view").or_else(|| p.get("view")).and_then(View::from_value).unwrap_or(View::HOME);
    let (lo, hi) = limits(p);
    within_bounds(View { zoom: v.zoom.clamp(lo, hi), ..v }, p, w, h)
}

/// The map from a canvas's children, placed from `rect`'s corner as a group's
/// are, to where they're drawn: the view applied about that corner.
pub fn transform(v: View, rect: Rect) -> Affine {
    Affine::translate(-(rect.x + v.x), -(rect.y + v.y))
        .then(&Affine::scale(v.zoom, v.zoom))
        .then(&Affine::translate(rect.x, rect.y))
}

/// What a canvas's children may draw in, in their own coordinates: `clip` (the
/// canvas's and everything's above it) mapped back through the view, and the
/// page, if it has one.
pub fn child_clip(p: &Props, rect: Rect, clip: Rect, xf: &Affine) -> Rect {
    let shown = xf.inverse().map_or(Rect { w: 0.0, h: 0.0, ..rect }, |i| i.bounds(clip.intersect(&rect)));
    match page(p) {
        Some((w, h)) => shown.intersect(&Rect { x: rect.x, y: rect.y, w, h }),
        None => shown,
    }
}

/// Canvases with at least this many nodes under them may go on a display plane
/// of their own (see [`crate::canvas_plane`]); with fewer, drawing them is as quick.
pub const PLANE_MIN: usize = INDEX_MIN;

/// Canvases with at least this many children find those in view through an
/// [`Index`]; with fewer, visiting them all is as quick.
pub const INDEX_MIN: usize = 64;

#[cfg(any(test, feature = "checks"))]
thread_local! {
    /// Visit every child, as without an index: to check it finds the same.
    pub static INDEX_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A canvas's children by where they are in its document, so a frame visits
/// only those in view rather than all of them: drawing, hit-testing and
/// working out where things are on screen then cost what's shown, not what's
/// on the canvas.
///
/// Panning and zooming move only the view, so the index stays good while they
/// do. The scene builds it again after anything that could move a child: a
/// change to one of the canvas's children, a node added, moved or removed, or a
/// layout pass (see `Scene::canvas_children`).
#[derive(Debug)]
pub struct Index {
    /// The scene's generation it was built at, and the canvas's size then.
    pub generation: u64,
    pub size: (f32, f32),
    /// Each child's reach, from the canvas's corner: where it can draw, as
    /// culling counts it.
    reach: Vec<Rect>,
    /// Which child each node is, by its place in the canvas's children.
    pub position: std::collections::HashMap<u64, u32>,
    /// A grid over the children's reach, each cell listing the children in it.
    origin: (f32, f32),
    cell: (f32, f32),
    cols: usize,
    rows: usize,
    cells: Vec<Vec<u32>>,
    /// Children too big for the grid (more than [`Index::SPREAD`] cells), or
    /// with no sensible reach: always visited.
    always: Vec<u32>,
}

impl Index {
    /// Most cells a child goes in before it's always visited instead.
    const SPREAD: usize = 64;

    /// An index over children reaching as far as `reach` (by position), with
    /// node ids `ids`.
    pub fn new(generation: u64, size: (f32, f32), ids: &[u64], reach: Vec<Rect>) -> Index {
        let finite = |r: &Rect| r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite();
        let mut extent: Option<Rect> = None;
        for r in reach.iter().filter(|r| finite(r)) {
            extent = Some(extent.map_or(*r, |e| e.union(r)));
        }
        let extent = extent.unwrap_or(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
        // About one cell a child, square-ish over the extent.
        let side = (reach.len() as f32).sqrt().ceil().clamp(1.0, 256.0) as usize;
        let (cols, rows) = (side, side);
        let cell = ((extent.w / cols as f32).max(1e-3), (extent.h / rows as f32).max(1e-3));
        let mut index = Index {
            generation,
            size,
            position: ids.iter().enumerate().map(|(i, &id)| (id, i as u32)).collect(),
            origin: (extent.x, extent.y),
            cell,
            cols,
            rows,
            cells: vec![Vec::new(); cols * rows],
            always: Vec::new(),
            reach: Vec::new(),
        };
        for (i, r) in reach.iter().enumerate() {
            let i = i as u32;
            if !finite(r) {
                index.always.push(i);
                continue;
            }
            let (c0, r0, c1, r1) = index.span(r);
            if (c1 - c0 + 1) * (r1 - r0 + 1) > Self::SPREAD {
                index.always.push(i);
                continue;
            }
            for row in r0..=r1 {
                for col in c0..=c1 {
                    index.cells[row * cols + col].push(i);
                }
            }
        }
        index.reach = reach;
        index
    }

    /// The cells `r` covers, clamped to the grid: first and last column and row.
    fn span(&self, r: &Rect) -> (usize, usize, usize, usize) {
        let at =
            |v: f32, o: f32, size: f32, n: usize| (((v - o) / size).floor().max(0.0) as usize).min(n - 1);
        (
            at(r.x, self.origin.0, self.cell.0, self.cols),
            at(r.y, self.origin.1, self.cell.1, self.rows),
            at(r.x + r.w, self.origin.0, self.cell.0, self.cols),
            at(r.y + r.h, self.origin.1, self.cell.1, self.rows),
        )
    }

    /// The children whose reach meets `view` (from the canvas's corner), by
    /// position, in order, into `out`.
    pub fn query(&self, view: Rect, out: &mut Vec<u32>) {
        out.clear();
        let meets = |i: u32| !self.reach[i as usize].intersect(&view).is_empty();
        if !view.is_empty() {
            let (c0, r0, c1, r1) = self.span(&view);
            for row in r0..=r1 {
                for col in c0..=c1 {
                    out.extend(self.cells[row * self.cols + col].iter().copied().filter(|&i| meets(i)));
                }
            }
        }
        out.extend(self.always.iter().copied());
        out.sort_unstable();
        out.dedup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_view_maps_document_points_onto_the_canvas() {
        let rect = Rect { x: 100.0, y: 50.0, w: 400.0, h: 300.0 };
        let v = View { x: 10.0, y: 20.0, zoom: 2.0 };
        let xf = transform(v, rect);
        // A child at document (10, 20) is placed at (110, 70) and lands on the corner.
        assert_eq!(xf.apply(110.0, 70.0), (100.0, 50.0));
        // Ten document units right is twenty px.
        assert_eq!(xf.apply(120.0, 70.0), (120.0, 50.0));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_still() {
        let p = Props::new();
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 };
        let v = View { x: 5.0, y: 7.0, zoom: 1.5 };
        let z = v.zoomed(2.0, 120.0, 80.0, &p);
        assert_eq!(z.zoom, 3.0);
        let before = transform(v, rect).inverse().unwrap().apply(120.0, 80.0);
        let after = transform(z, rect).inverse().unwrap().apply(120.0, 80.0);
        assert!((before.0 - after.0).abs() < 1e-4 && (before.1 - after.1).abs() < 1e-4);
        // And keeps to the limits.
        assert_eq!(v.zoomed(1000.0, 0.0, 0.0, &p).zoom, ZOOM_MAX);
        assert_eq!(v.zoomed(0.5, 0.0, 0.0, &props(json!({"zoom_min": 1}))).zoom, 1.0);
    }

    #[test]
    fn a_page_fits_and_centres_at_any_size() {
        let p = props(json!({"page": [1600, 900]}));
        // Wider than 16:9: bars at the sides.
        let v = view(&p, 1000.0, 450.0);
        assert_eq!(v.zoom, 0.5);
        assert_eq!((v.x, v.y), (-200.0, 0.0));
        // Taller: bars above and below.
        let v = view(&p, 800.0, 600.0);
        assert_eq!(v.zoom, 0.5);
        assert_eq!((v.x, v.y), (0.0, -150.0));
        // Clipped to the page.
        let rect = Rect { x: 0.0, y: 0.0, w: 800.0, h: 600.0 };
        let clip = child_clip(&p, rect, Rect::INFINITE, &transform(v, rect));
        assert_eq!(clip, Rect { x: 0.0, y: 0.0, w: 1600.0, h: 900.0 });
    }

    #[test]
    fn the_compositors_view_wins_over_the_apps_until_the_app_sets_one() {
        let p = props(json!({"view": {"x": 1, "y": 2, "zoom": 3}}));
        assert_eq!(view(&p, 10.0, 10.0), View { x: 1.0, y: 2.0, zoom: 3.0 });
        let p = props(json!({"view": {"x": 1, "y": 2, "zoom": 3}, "_view": {"x": 4, "y": 5, "zoom": 100}}));
        assert_eq!(view(&p, 10.0, 10.0), View { x: 4.0, y: 5.0, zoom: ZOOM_MAX });
    }
}
