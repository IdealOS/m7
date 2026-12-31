//! Objects on a canvas the user edits: which one is under the pointer, by its
//! true shape; the handles round what's selected; and moving, scaling, turning
//! and reshaping them, snapped to a grid, guides and each other.
//!
//! An app marks a canvas `edit: true` (or `{grid, guides, snap, live}`) and names
//! what can be edited on it with `object`. The compositor does the rest itself, so a
//! drag never waits on the app: it draws the handles, moves the nodes under the
//! pointer by overriding their props, and tells the app once, as an `edit` event,
//! when the drag ends (see `desktop/objects.rs`). The keyboard goes through the
//! same functions here, so it gives the same results.
//!
//! This module is the geometry, apart from the desktop so it can be tested on its
//! own. An object's [`Pose`] is its box and turn. A `group` scales and turns by
//! its transform props, and what's in it with it; any other node only changes its
//! `w` and `h`, and doesn't turn.
//!
//! Three spaces matter: the *screen*; the canvas's *document*, from its top left,
//! where the grid, the guides and snapping are; and the space an object's own `x`
//! and `y` are in, its parent's, which is the document's moved unless the parent is
//! a transformed group.

use kurbo::{BezPath, PathEl};
use serde_json::{Value, json};

use protocol::{NodeKind, Props};

use crate::scene::{Dash, QuadItem, Rect, Rgba};
use crate::transform::Affine;

/// How far the pointer moves, holding an object, before it's a drag rather than a click.
pub const START: f32 = 4.0;
/// How near a handle or a path's point the pointer takes it, in screen px.
pub const REACH: f32 = 8.0;
/// How near a line the pointer is on it, in screen px: a thin stroke can still be clicked.
pub const SLOP: f32 = 4.0;
/// How near, in screen px, an edge or centre snaps to a line.
pub const SNAP: f32 = 6.0;
/// How far the turning handle stands off the box, in screen px.
pub const STALK: f32 = 24.0;
/// A handle's side, in screen px.
const HANDLE: f32 = 9.0;
/// Shorter sides than this, in screen px, have handles only at their corners.
const SHORT: f32 = 32.0;
/// The smallest an object scales to, in its parent's units.
const LEAST: f32 = 1.0;
/// Turning with Shift goes by this many degrees.
pub const TURN_STEP: f32 = 15.0;
/// Most points a path's shape is edited by: past it, a handle each would be a smear.
pub const MAX_POINTS: usize = 2000;

/// The props editing changes, which it overrides while it goes on.
pub const PROPS: [&str; 8] = ["x", "y", "w", "h", "scale_x", "scale_y", "rotate", "d"];

type Point = (f32, f32);

fn num(p: &Props, k: &str, or: f32) -> f32 {
    p.get(k).and_then(Value::as_f64).map_or(or, |v| v as f32)
}

/// Rounded to a thousandth, so what the app hears reads cleanly and comes back equal.
pub fn round(v: f32) -> f64 {
    let r = (f64::from(v) * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// How a canvas is edited: its `edit` prop.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// Lines this far apart to snap to, from the document's (0, 0); 0 for none.
    pub grid: f32,
    pub guides: (Vec<f32>, Vec<f32>),
    /// Snap to other objects' edges and centres.
    pub snap: bool,
    /// Tell the app where things are during a drag too.
    pub live: bool,
}

impl Options {
    /// A canvas's options, if it's one to edit.
    pub fn of(p: &Props) -> Option<Options> {
        let v = p.get("edit")?;
        if v.as_bool() == Some(true) {
            return Some(Options { snap: true, ..Options::default() });
        }
        let o = v.as_object()?;
        let flag = |k: &str, or| o.get(k).and_then(Value::as_bool).unwrap_or(or);
        let lines = |k: &str| {
            let list = o.get("guides").and_then(|g| g.get(k)).and_then(Value::as_array);
            list.into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).take(256).collect()
        };
        Some(Options {
            grid: num(o, "grid", 0.0).max(0.0),
            guides: (lines("x"), lines("y")),
            snap: flag("snap", true),
            live: flag("live", false),
        })
    }
}

/// An object's box and how it's transformed, in its parent's space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// A group, which scales and turns; anything else is resized.
    pub group: bool,
    /// Its box before its own transform.
    pub rect: Rect,
    /// Its transform props: `scale_x` and `scale_y`, `scale` on top of them, the
    /// skews and turn in degrees, and the origin.
    pub sx: f32,
    pub sy: f32,
    pub scale: f32,
    pub skew: (f32, f32),
    pub turn: f32,
    pub origin: (f32, f32),
}

impl Pose {
    /// The pose of a `kind` node with props `p`, placed at `rect`.
    pub fn of(kind: NodeKind, p: &Props, rect: Rect) -> Pose {
        let group = kind == NodeKind::Group;
        let n = |k: &str, or| if group { num(p, k, or) } else { or };
        Pose {
            group,
            rect,
            sx: n("scale_x", 1.0),
            sy: n("scale_y", 1.0),
            scale: n("scale", 1.0),
            skew: (n("skew_x", 0.0), n("skew_y", 0.0)),
            turn: n("rotate", 0.0),
            origin: (n("origin_x", 0.5), n("origin_y", 0.5)),
        }
    }

    /// Its slant and turn, without its place or scale: from a space where its box
    /// is upright and the size it shows, about its centre.
    fn lean(&self) -> Affine {
        Affine::skew(self.skew.0, self.skew.1).then(&Affine::rotate(self.turn))
    }

    /// Its own transform, from its box to its parent's space.
    pub fn own(&self) -> Affine {
        let (ox, oy) = (self.rect.x + self.rect.w * self.origin.0, self.rect.y + self.rect.h * self.origin.1);
        Affine::translate(-ox, -oy)
            .then(&Affine::scale(self.scale * self.sx, self.scale * self.sy))
            .then(&self.lean())
            .then(&Affine::translate(ox, oy))
    }

    pub fn centre(&self) -> Point {
        let r = self.rect;
        self.own().apply(r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    /// How big it shows, across and down its own axes.
    pub fn size(&self) -> (f32, f32) {
        (self.rect.w * (self.scale * self.sx).abs(), self.rect.h * (self.scale * self.sy).abs())
    }

    /// Its corners, clockwise from its top left, in its parent's space.
    pub fn corners(&self) -> [Point; 4] {
        let (m, r) = (self.own(), self.rect);
        [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)].map(|(x, y)| m.apply(x, y))
    }

    /// The same object showing `w` by `h`, turned to `turn` degrees, its centre at
    /// `c`.
    pub fn at(&self, c: Point, (w, h): (f32, f32), turn: f32) -> Pose {
        let mut p = *self;
        if self.group {
            let (w0, h0) = self.size();
            if w0 > 0.0 && w != w0 {
                p.sx *= w / w0;
            }
            if h0 > 0.0 && h != h0 {
                p.sy *= h / h0;
            }
            p.turn = turn;
        } else {
            (p.rect.w, p.rect.h) = (w, h);
        }
        let now = p.centre();
        p.rect.x += c.0 - now.0;
        p.rect.y += c.1 - now.1;
        p
    }

    /// What changed from `was`, as the props to set; `corner` is where its parent's
    /// `x` 0, `y` 0 is.
    pub fn changes(&self, was: &Pose, corner: Point) -> Props {
        let mut out = Props::new();
        let mut put = |k: &str, now: f32, then: f32| {
            if round(now) != round(then) {
                out.insert(k.to_owned(), json!(round(now)));
            }
        };
        put("x", self.rect.x - corner.0, was.rect.x - corner.0);
        put("y", self.rect.y - corner.1, was.rect.y - corner.1);
        put("w", self.rect.w, was.rect.w);
        put("h", self.rect.h, was.rect.h);
        put("scale_x", self.sx, was.sx);
        put("scale_y", self.sy, was.sy);
        put("rotate", self.turn, was.turn);
        out
    }
}

/// From the document of the canvas with props `p`, at `at`, to the screen.
pub fn document(p: &Props, at: &crate::scene::Placed) -> Affine {
    let r = at.rect;
    Affine::translate(r.x, r.y)
        .then(&crate::canvas::transform(crate::canvas::view(p, r.w, r.h), r))
        .then(&at.through())
}

/// Moved by (`dx`, `dy`).
pub fn moved(p: &Pose, dx: f32, dy: f32) -> Pose {
    Pose { rect: Rect { x: p.rect.x + dx, y: p.rect.y + dy, ..p.rect }, ..*p }
}

/// A handle on a box: which way out from its middle it is, -1, 0 or 1 across and
/// down; or the one that turns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Scale(i8, i8),
    Turn,
}

/// Scaled by its handle (`hx`, `hy`) going to `to`, in its parent's space: the
/// opposite side or corner stays put. `keep`: a corner keeps its shape.
pub fn scaled(p: &Pose, (hx, hy): (i8, i8), to: Point, keep: bool) -> Pose {
    let (c, (w, h), lean) = (p.centre(), p.size(), p.lean());
    let Some(back) = lean.inverse() else { return *p };
    // Where that is from its middle, along its own axes.
    let (ux, uy) = back.apply(to.0 - c.0, to.1 - c.1);
    let (hx, hy) = (f32::from(hx), f32::from(hy));
    let mut nw = if hx == 0.0 { w } else { (ux * hx + w / 2.0).max(LEAST) };
    let mut nh = if hy == 0.0 { h } else { (uy * hy + h / 2.0).max(LEAST) };
    if keep && hx != 0.0 && hy != 0.0 && w > 0.0 && h > 0.0 {
        let k = (nw / w).max(nh / h);
        (nw, nh) = (w * k, h * k);
    }
    let (dx, dy) = lean.apply(hx * (nw - w) / 2.0, hy * (nh - h) / 2.0);
    p.at((c.0 + dx, c.1 + dy), (nw, nh), p.turn)
}

/// Scaled by `k` about `about`, with the rest of a selection.
pub fn scaled_about(p: &Pose, about: Point, k: f32) -> Pose {
    let (c, (w, h)) = (p.centre(), p.size());
    p.at((about.0 + (c.0 - about.0) * k, about.1 + (c.1 - about.1) * k), (w * k, h * k), p.turn)
}

/// Turned by `degrees` about `about`; its turn kept within -180 to 180.
pub fn turned(p: &Pose, about: Point, degrees: f32) -> Pose {
    let c = p.centre();
    let (dx, dy) = Affine::rotate(degrees).apply(c.0 - about.0, c.1 - about.1);
    let turn = (p.turn + degrees + 180.0).rem_euclid(360.0) - 180.0;
    p.at((about.0 + dx, about.1 + dy), p.size(), turn)
}

/// The box round `corners`.
pub fn bounds(corners: impl IntoIterator<Item = Point>) -> Rect {
    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
    }
    if l > r { Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 } } else { Rect { x: l, y: t, w: r - l, h: b - t } }
}

/// Lines to snap to, in the document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Targets {
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub grid: f32,
}

impl Targets {
    /// The lines of `o`, and the edges and centres of `boxes`.
    pub fn new(o: &Options, boxes: impl IntoIterator<Item = Rect>) -> Targets {
        let mut t = Targets { x: o.guides.0.clone(), y: o.guides.1.clone(), grid: o.grid };
        for b in boxes.into_iter().filter(|_| o.snap) {
            t.x.extend([b.x, b.x + b.w / 2.0, b.x + b.w]);
            t.y.extend([b.y, b.y + b.h / 2.0, b.y + b.h]);
        }
        t
    }
}

/// Of the places `at`, the one nearest a line within `reach`: how far to go to be
/// on it, and the line. A line beats the grid, as it's something you can see.
pub fn snap(at: &[f32], lines: &[f32], grid: f32, reach: f32) -> Option<(f32, f32)> {
    let near = |a: &(f32, f32), b: &(f32, f32)| a.0.abs().total_cmp(&b.0.abs());
    let to = |lines: &mut dyn Iterator<Item = (f32, f32)>| {
        lines.map(|(a, l)| (l - a, l)).filter(|(d, _)| d.abs() <= reach).min_by(near)
    };
    to(&mut at.iter().flat_map(|&a| lines.iter().map(move |&l| (a, l)))).or_else(|| {
        // The grid takes the first place: an edge, not the centre too.
        let a = *at.first().filter(|_| grid > 0.0)?;
        to(&mut std::iter::once((a, (a / grid).round() * grid)))
    })
}

// --- A path's points -----------------------------------------------------------

/// A point a path's shape is edited by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    /// Which of the path's elements it's in, and which of its points: 0 and 1 the
    /// control points, 2 where it ends.
    pub el: usize,
    pub part: u8,
    pub at: kurbo::Point,
}

impl Node {
    pub fn on_curve(&self) -> bool {
        self.part == 2
    }
}

fn end(el: &PathEl) -> Option<kurbo::Point> {
    match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => Some(p),
        PathEl::ClosePath => None,
    }
}

/// For each element of `els`, the one that starts its subpath, and, if the
/// subpath closes where it began, its last: those two ends are one point.
fn joined(els: &[PathEl], el: usize) -> (usize, Option<usize>) {
    let start = (0..=el).rev().find(|&i| matches!(els[i], PathEl::MoveTo(_))).unwrap_or(0);
    let stop = (start + 1..els.len())
        .find(|&i| matches!(els[i], PathEl::MoveTo(_) | PathEl::ClosePath))
        .unwrap_or(els.len());
    let last = stop - 1;
    let closes = matches!(els.get(stop), Some(PathEl::ClosePath))
        && last > start
        && end(&els[last]).zip(end(&els[start])).is_some_and(|(a, b)| a.distance(b) < 1e-3);
    (start, closes.then_some(last))
}

/// The points of `path`, in order along it.
pub fn nodes(path: &BezPath) -> Vec<Node> {
    let els = path.elements();
    let mut out = Vec::new();
    // Where each subpath that closes on itself ends, found as it starts.
    let mut last = None;
    for (el, e) in els.iter().enumerate() {
        let mut put = |part, at| out.push(Node { el, part, at });
        match *e {
            PathEl::MoveTo(_) => last = joined(els, el).1,
            PathEl::QuadTo(c, _) => put(0, c),
            PathEl::CurveTo(a, b, _) => {
                put(0, a);
                put(1, b);
            }
            _ => {}
        }
        if let Some(p) = end(e).filter(|_| last != Some(el)) {
            put(2, p);
        }
    }
    out
}

/// The control points on either side of the on-curve end of element `el`: the one
/// leading in, and the one leading out, as (element, which).
fn arms(els: &[PathEl], el: usize) -> [Option<(usize, u8)>; 2] {
    let (start, last) = joined(els, el);
    let into = |el: usize| matches!(els[el], PathEl::CurveTo(..)).then_some((el, 1));
    let from = |el: usize| matches!(els.get(el), Some(PathEl::CurveTo(..))).then_some((el, 0));
    // Where a closed subpath begins it also ends.
    let ends = if el == start { last } else { Some(el) };
    let begins = if last == Some(el) { start } else { el };
    [ends.and_then(into), from(begins + 1)]
}

/// The control points to show with point `n` picked: those either side of it, or
/// if it's one itself, of the point it's on. Each with that on-curve point.
pub fn shown_arms(path: &BezPath, n: &Node) -> Vec<(Node, kurbo::Point)> {
    let els = path.elements();
    let hub = match (n.part, els[n.el]) {
        (2, _) => n.el,
        (0, PathEl::CurveTo(..) | PathEl::QuadTo(..)) => n.el - 1,
        _ => n.el,
    };
    let Some(at) = els.get(hub).and_then(end) else { return Vec::new() };
    let mut out: Vec<_> = arms(els, hub)
        .into_iter()
        .flatten()
        .filter_map(|(el, part)| Some((Node { el, part, at: get(els, el, part)? }, at)))
        .collect();
    // A quadratic's one control point is on both its ends.
    for el in [hub, hub + 1] {
        if let Some(PathEl::QuadTo(c, _)) = els.get(el) {
            out.push((Node { el, part: 0, at: *c }, at));
        }
    }
    out
}

fn get(els: &[PathEl], el: usize, part: u8) -> Option<kurbo::Point> {
    match (els.get(el)?, part) {
        (PathEl::QuadTo(c, _), 0) | (PathEl::CurveTo(c, ..), 0) | (PathEl::CurveTo(_, c, _), 1) => Some(*c),
        (e, 2) => end(e),
        _ => None,
    }
}

fn set(els: &mut [PathEl], el: usize, part: u8, to: kurbo::Point) {
    match (&mut els[el], part) {
        (PathEl::QuadTo(c, _), 0) | (PathEl::CurveTo(c, ..), 0) | (PathEl::CurveTo(_, c, _), 1) => *c = to,
        (PathEl::MoveTo(p) | PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p), 2) => {
            *p = to
        }
        _ => {}
    }
}

/// `path` with its point `n` at `to`. A point on the curve takes its control
/// points with it. A control point turns the one across from it if the curve ran
/// smoothly through the point between them, so it still does.
pub fn reshaped(path: &BezPath, n: &Node, to: kurbo::Point) -> BezPath {
    let mut els = path.elements().to_vec();
    if n.on_curve() {
        let by = to - n.at;
        for (el, part) in arms(&els, n.el).into_iter().flatten() {
            if let Some(p) = get(&els, el, part) {
                set(&mut els, el, part, p + by);
            }
        }
        let (start, last) = joined(&els, n.el);
        let ends = [Some(n.el), last.filter(|_| n.el == start), (last == Some(n.el)).then_some(start)];
        for el in ends.into_iter().flatten() {
            set(&mut els, el, 2, to);
        }
    } else {
        if matches!(els[n.el], PathEl::CurveTo(..)) {
            let hub = if n.part == 0 { n.el - 1 } else { n.el };
            let across = arms(&els, hub)[usize::from(n.part == 1)];
            if let Some((el, part)) = across
                && let (Some(p), Some(c)) = (get(&els, el, part), end(&els[hub]))
            {
                let (a, b) = (n.at - c, p - c);
                let smooth = a.hypot() > 1e-6
                    && b.hypot() > 1e-6
                    && a.dot(b) < 0.0
                    && a.cross(b).abs() < 0.02 * a.hypot() * b.hypot();
                let new = to - c;
                if smooth && new.hypot() > 1e-6 {
                    set(&mut els, el, part, c - new / new.hypot() * b.hypot());
                }
            }
        }
        set(&mut els, n.el, n.part, to);
    }
    BezPath::from_vec(els)
}

/// `path` as SVG path data, to a thousandth of a unit.
pub fn to_svg(path: &BezPath) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let n = |v: f64| {
        let r = (v * 1000.0).round() / 1000.0;
        if r == 0.0 { 0.0 } else { r }
    };
    for el in path.elements() {
        if !out.is_empty() {
            out.push(' ');
        }
        let _ = match el {
            PathEl::MoveTo(p) => write!(out, "M{} {}", n(p.x), n(p.y)),
            PathEl::LineTo(p) => write!(out, "L{} {}", n(p.x), n(p.y)),
            PathEl::QuadTo(c, p) => write!(out, "Q{} {} {} {}", n(c.x), n(c.y), n(p.x), n(p.y)),
            PathEl::CurveTo(a, b, p) => {
                write!(out, "C{} {} {} {} {} {}", n(a.x), n(a.y), n(b.x), n(b.y), n(p.x), n(p.y))
            }
            PathEl::ClosePath => write!(out, "Z"),
        };
    }
    out
}

// --- Handles on screen -----------------------------------------------------------

/// A box on screen, by its corners clockwise from its top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame(pub [Point; 4]);

fn length((x, y): Point) -> f32 {
    x.hypot(y)
}

fn mid(a: Point, b: Point) -> Point {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

impl Frame {
    pub fn upright(r: Rect) -> Frame {
        Frame([(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)])
    }

    pub fn centre(&self) -> Point {
        mid(self.0[0], self.0[2])
    }

    /// Where a handle is.
    pub fn handle(&self, h: Handle) -> Point {
        let [a, b, c, d] = self.0;
        let (hx, hy) = match h {
            Handle::Scale(x, y) => (f32::from(x), f32::from(y)),
            Handle::Turn => (0.0, -1.0),
        };
        let m = self.centre();
        let (across, down) = (mid(b, c), mid(c, d));
        let (ax, ay) = (across.0 - m.0, across.1 - m.1);
        let (dx, dy) = (down.0 - m.0, down.1 - m.1);
        let at = (m.0 + ax * hx + dx * hy, m.1 + ay * hx + dy * hy);
        if h != Handle::Turn {
            return at;
        }
        // Straight out from the top's middle, square to it.
        let top = (b.0 - a.0, b.1 - a.1);
        let l = length(top);
        let mut out = if l > 0.0 { (top.1 / l, -top.0 / l) } else { (0.0, -1.0) };
        // Out, whichever way round a mirrored box's corners go.
        if out.0 * dx + out.1 * dy > 0.0 {
            out = (-out.0, -out.1);
        }
        (at.0 + out.0 * STALK, at.1 + out.1 * STALK)
    }

    /// Its handles: corners, sides long enough for one, and the turning one if it `turns`.
    /// `corners`: only corners scale it (several objects keep their shapes).
    pub fn handles(&self, turns: bool, corners: bool) -> Vec<Handle> {
        let [a, b, _, d] = self.0;
        let (w, h) = (length((b.0 - a.0, b.1 - a.1)), length((d.0 - a.0, d.1 - a.1)));
        let mut out: Vec<Handle> = turns.then_some(Handle::Turn).into_iter().collect();
        out.extend([(-1, -1), (1, -1), (1, 1), (-1, 1)].map(|(x, y)| Handle::Scale(x, y)));
        if !corners && w >= SHORT {
            out.extend([Handle::Scale(0, -1), Handle::Scale(0, 1)]);
        }
        if !corners && h >= SHORT {
            out.extend([Handle::Scale(-1, 0), Handle::Scale(1, 0)]);
        }
        out
    }

    /// The handle of `handles` at (`x`, `y`), the nearest within reach.
    pub fn hit(&self, handles: &[Handle], x: f32, y: f32) -> Option<Handle> {
        let far = |h: &Handle| {
            let at = self.handle(*h);
            length((at.0 - x, at.1 - y))
        };
        handles.iter().copied().filter(|h| far(h) <= REACH).min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    /// Which way out from the middle a handle is, in degrees clockwise from right.
    pub fn bearing(&self, h: Handle) -> f32 {
        let (m, at) = (self.centre(), self.handle(h));
        (at.1 - m.1).atan2(at.0 - m.0).to_degrees()
    }
}

/// Lines and handles drawn over a canvas, kept a set size on screen whatever the
/// zoom and turn: rects, in layers by the angle they're at.
pub struct Ink {
    /// What to stay inside.
    pub shown: Rect,
    layers: Vec<(f32, Vec<QuadItem>)>,
}

/// A handle's look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Knob {
    pub fill: Rgba,
    pub edge: Rgba,
    pub round: bool,
    pub size: f32,
}

impl Knob {
    pub fn square(fill: Rgba, edge: Rgba) -> Knob {
        Knob { fill, edge, round: false, size: HANDLE }
    }

    pub fn circle(fill: Rgba, edge: Rgba, size: f32) -> Knob {
        Knob { fill, edge, round: true, size }
    }
}

impl Ink {
    pub fn new(shown: Rect) -> Ink {
        Ink { shown, layers: Vec::new() }
    }

    /// What's drawn, as each layer's transform and rects, in order.
    pub fn layers(self) -> impl Iterator<Item = (Affine, Vec<QuadItem>)> {
        self.layers.into_iter().map(|(a, q)| (if a == 0.0 { Affine::IDENTITY } else { Affine::rotate(a) }, q))
    }

    /// The rects drawn at `angle`, among the layers from `from` on.
    fn at(&mut self, angle: f32, from: usize) -> &mut Vec<QuadItem> {
        let same = |a: f32| (a - angle).abs() < 1e-3;
        let i = match self.layers.iter().skip(from).position(|(a, _)| same(*a)) {
            Some(i) => from + i,
            None => {
                self.layers.push((angle, Vec::new()));
                self.layers.len() - 1
            }
        };
        &mut self.layers[i].1
    }

    /// Draw what comes next over what's drawn so far.
    pub fn above(&self) -> usize {
        self.layers.len()
    }

    /// A line from `a` to `b`, `width` wide, where it's shown.
    pub fn line(&mut self, a: Point, b: Point, width: f32, color: Rgba) {
        let Some((a, b)) = cut(a, b, self.shown) else { return };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = length((dx, dy));
        // By quarter turns, a box's four sides are at one angle.
        let angle = quarter(dy.atan2(dx).to_degrees());
        let back = Affine::rotate(-angle);
        let (p, q) = (back.apply(a.0, a.1), back.apply(b.0, b.1));
        if l < 0.01 {
            return;
        }
        let r = Rect {
            x: p.0.min(q.0) - width / 2.0,
            y: p.1.min(q.1) - width / 2.0,
            w: (p.0 - q.0).abs() + width,
            h: (p.1 - q.1).abs() + width,
        };
        self.at(angle, 0).push(quad(r, color, Rgba::TRANSPARENT, 0.0, 0.0));
    }

    /// The sides of `f`.
    pub fn sides(&mut self, f: &Frame, width: f32, color: Rgba) {
        for i in 0..4 {
            self.line(f.0[i], f.0[(i + 1) % 4], width, color);
        }
    }

    /// A handle at `at`, turned by `angle`, over the layers before `from`.
    pub fn knob(&mut self, at: Point, angle: f32, k: Knob, from: usize) {
        if !self.shown.contains(at.0, at.1) {
            return;
        }
        let angle = if k.round { 0.0 } else { quarter(angle) };
        let (x, y) = Affine::rotate(-angle).apply(at.0, at.1);
        let r = Rect { x: x - k.size / 2.0, y: y - k.size / 2.0, w: k.size, h: k.size };
        let radius = if k.round { k.size / 2.0 } else { 1.5 };
        self.at(angle, from).push(quad(r, k.fill, k.edge, 1.5, radius));
    }
}

/// `angle` less its quarter turns: 0 to 90, and 0 for anything as good as upright.
fn quarter(angle: f32) -> f32 {
    let a = angle.rem_euclid(90.0);
    if !(0.01..=89.99).contains(&a) { 0.0 } else { a }
}

fn quad(rect: Rect, color: Rgba, border_color: Rgba, border_width: f32, radius: f32) -> QuadItem {
    QuadItem {
        rect,
        color,
        border_color,
        border_width,
        radius,
        clip: Rect::INFINITE,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: Dash::Solid,
    }
}

/// The part of the line from `a` to `b` in `r`.
fn cut(a: Point, b: Point, r: Rect) -> Option<(Point, Point)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut from, mut to) = (0.0f32, 1.0f32);
    for (d, room) in [(-dx, a.0 - r.x), (dx, r.x + r.w - a.0), (-dy, a.1 - r.y), (dy, r.y + r.h - a.1)] {
        if d == 0.0 {
            if room < 0.0 {
                return None;
            }
        } else if d < 0.0 {
            from = from.max(room / d);
        } else {
            to = to.min(room / d);
        }
    }
    (from <= to).then_some(((a.0 + dx * from, a.1 + dy * from), (a.0 + dx * to, a.1 + dy * to)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    fn near(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Poses a group can be in: upright, turned, scaled, slanted, about a corner.
    fn poses() -> Vec<Pose> {
        [
            json!({}),
            json!({"rotate": 30}),
            json!({"rotate": -110, "scale_x": 2, "scale_y": 0.5}),
            json!({"rotate": 20, "scale": 1.5, "origin_x": 0, "origin_y": 1}),
            json!({"skew_x": 15, "rotate": 40, "scale_x": 0.7}),
        ]
        .into_iter()
        .map(|p| Pose::of(NodeKind::Group, &props(p), rect(100.0, 50.0, 80.0, 40.0)))
        .collect()
    }

    #[test]
    fn a_pose_maps_its_box_as_the_scene_does() {
        for p in poses() {
            let given = props(json!({
                "rotate": p.turn, "scale": p.scale, "scale_x": p.sx, "scale_y": p.sy,
                "skew_x": p.skew.0, "skew_y": p.skew.1, "origin_x": p.origin.0, "origin_y": p.origin.1,
            }));
            let drawn = Affine::of(&given, p.rect).unwrap_or(Affine::IDENTITY);
            assert!(near(p.own().apply(110.0, 60.0), drawn.apply(110.0, 60.0)), "{p:?}");
        }
    }

    #[test]
    fn a_handle_takes_its_corner_to_the_pointer_and_leaves_the_opposite_one() {
        for p in poses() {
            let was = Frame(p.corners());
            for (hx, hy) in [(1, 1), (-1, -1), (1, -1), (-1, 1)] {
                let at = was.handle(Handle::Scale(hx, hy));
                // Straight out along the box's own diagonal, so it's reached exactly.
                let c = was.centre();
                let to = (c.0 + (at.0 - c.0) * 1.5, c.1 + (at.1 - c.1) * 1.5);
                let now = Frame(scaled(&p, (hx, hy), to, false).corners());
                assert!(near(now.handle(Handle::Scale(hx, hy)), to), "{p:?} ({hx}, {hy})");
                let opposite = Handle::Scale(-hx, -hy);
                assert!(near(now.handle(opposite), was.handle(opposite)), "{p:?} ({hx}, {hy})");
            }
            // A side's handle changes only that way across.
            let wide = scaled(&p, (1, 0), was.handle(Handle::Scale(1, -1)), false);
            assert!((wide.size().1 - p.size().1).abs() < 0.01);
        }
    }

    #[test]
    fn scaling_stops_at_a_least_size_and_can_keep_the_shape() {
        let p = poses()[0];
        let small = scaled(&p, (1, 1), (0.0, 0.0), false);
        assert_eq!(small.size(), (1.0, 1.0));
        assert!(near(small.corners()[0], p.corners()[0]));
        let kept = scaled(&p, (1, 1), (100.0 + 160.0, 60.0), true);
        assert_eq!(kept.size(), (160.0, 80.0));
        // What isn't a group is resized instead.
        let label = Pose::of(NodeKind::Label, &props(json!({"rotate": 30})), p.rect);
        let wider = scaled(&label, (1, 0), (200.0, 0.0), false);
        assert_eq!((wider.rect.w, wider.sx, wider.turn), (100.0, 1.0, 0.0));
        assert_eq!(wider.changes(&label, (0.0, 0.0)), props(json!({"w": 100.0})));
    }

    #[test]
    fn turning_goes_about_the_point_asked_for() {
        for p in poses() {
            let about = p.centre();
            let t = turned(&p, about, 90.0);
            assert!(near(t.centre(), about), "about its own middle, it stays put");
            assert_eq!(t.size(), p.size());
            let far = turned(&p, (0.0, 0.0), 90.0);
            let c = p.centre();
            assert!(near(far.centre(), (-c.1, c.0)));
        }
        // Past half a turn it comes round the other way, so the number stays small.
        assert_eq!(turned(&poses()[1], (0.0, 0.0), 160.0).turn, -170.0);
    }

    #[test]
    fn the_nearest_line_within_reach_wins_and_a_line_beats_the_grid() {
        // Its left edge 3 from one line, its right 2 from another.
        assert_eq!(snap(&[103.0, 150.0, 198.0], &[100.0, 200.0], 0.0, 6.0), Some((2.0, 200.0)));
        assert_eq!(snap(&[110.0], &[100.0], 0.0, 6.0), None);
        // The grid, by the first place only.
        assert_eq!(snap(&[103.0, 119.0], &[], 20.0, 6.0), Some((-3.0, 100.0)));
        assert_eq!(snap(&[110.0], &[], 20.0, 6.0), None, "halfway between lines, out of reach");
        assert_eq!(snap(&[101.0], &[105.0], 20.0, 6.0), Some((4.0, 105.0)));
    }

    #[test]
    fn options_are_read_from_the_edit_prop() {
        assert_eq!(Options::of(&props(json!({}))), None);
        assert_eq!(Options::of(&props(json!({"edit": false}))), None);
        assert!(Options::of(&props(json!({"edit": true}))).unwrap().snap);
        let o =
            Options::of(&props(json!({"edit": {"grid": 8, "guides": {"x": [4]}, "snap": false}}))).unwrap();
        assert_eq!((o.grid, o.guides.0.as_slice(), o.snap, o.live), (8.0, &[4.0][..], false, false));
        let t = Targets::new(&o, [rect(0.0, 0.0, 10.0, 10.0)]);
        assert_eq!((t.x, t.y), (vec![4.0], vec![]), "its other objects don't count");
    }

    const HEART: &str = "M50 90 C10 60 10 20 50 40 C90 20 90 60 50 90 Z";

    #[test]
    fn a_closed_paths_first_point_is_also_its_last() {
        let path = BezPath::from_svg(HEART).unwrap();
        let n = nodes(&path);
        // Two on the curve, not three, and four control points.
        assert_eq!(n.iter().filter(|n| n.on_curve()).count(), 2);
        assert_eq!(n.len(), 6);
        // Moving it moves both its ends, and the control points either side.
        let moved = reshaped(&path, &n[0], (55.0, 95.0).into());
        assert_eq!(to_svg(&moved), "M55 95 C15 65 10 20 50 40 C90 20 95 65 55 95 Z");
        assert_eq!(shown_arms(&path, &n[0]).len(), 2);
    }

    #[test]
    fn a_control_point_turns_the_one_across_from_it_where_the_curve_is_smooth() {
        let smooth = BezPath::from_svg("M0 0 C0 10 10 20 20 20 C40 20 50 10 50 0").unwrap();
        let c2 = nodes(&smooth).into_iter().find(|n| (n.el, n.part) == (1, 1)).unwrap();
        // Lifted up, the one across swings down, as far out as it was.
        let now = reshaped(&smooth, &c2, (20.0, 10.0).into());
        assert_eq!(to_svg(&now), "M0 0 C0 10 20 10 20 20 C20 40 50 10 50 0");
        // At a corner each goes alone.
        let corner = BezPath::from_svg("M0 0 C0 10 10 20 20 20 C20 40 50 10 50 0").unwrap();
        let now = reshaped(&corner, &c2, (20.0, 10.0).into());
        assert_eq!(to_svg(&now), "M0 0 C0 10 20 10 20 20 C20 40 50 10 50 0");
        let line = BezPath::from_svg("M0 0 H10 V10").unwrap();
        assert_eq!(to_svg(&reshaped(&line, &nodes(&line)[1], (12.5, 1.0).into())), "M0 0 L12.5 1 L10 10");
    }

    #[test]
    fn handles_stand_where_the_box_is_and_the_turning_one_outside_it() {
        let f = Frame::upright(rect(100.0, 100.0, 80.0, 60.0));
        assert_eq!(f.handle(Handle::Scale(1, 1)), (180.0, 160.0));
        assert_eq!(f.handle(Handle::Turn), (140.0, 100.0 - STALK));
        let all = f.handles(true, false);
        assert_eq!(all.len(), 9);
        assert_eq!(f.hit(&all, 183.0, 158.0), Some(Handle::Scale(1, 1)));
        assert_eq!(f.hit(&all, 140.0, 130.0), None);
        // Too small for the sides' ones.
        assert_eq!(Frame::upright(rect(0.0, 0.0, 20.0, 20.0)).handles(false, false).len(), 4);
        // Mirrored, the turning one is still outside.
        let m = Frame([(180.0, 100.0), (100.0, 100.0), (100.0, 160.0), (180.0, 160.0)]);
        assert_eq!(m.handle(Handle::Turn).1, 100.0 - STALK);
    }

    #[test]
    fn a_turned_boxs_sides_and_handles_share_a_layer_and_stop_at_the_canvas() {
        let ink = |deg: f32| {
            let mut ink = Ink::new(rect(0.0, 0.0, 200.0, 200.0));
            let r = rect(60.0, 60.0, 80.0, 40.0);
            let m = Affine::translate(-100.0, -80.0)
                .then(&Affine::rotate(deg))
                .then(&Affine::translate(100.0, 80.0));
            let f = Frame(Frame::upright(r).0.map(|(x, y)| m.apply(x, y)));
            ink.sides(&f, 1.5, Rgba::BLACK);
            let above = ink.above();
            ink.knob(f.0[0], deg, Knob::square(Rgba::BLACK, Rgba::BLACK), above);
            ink.layers().map(|(_, q)| q.len()).collect::<Vec<_>>()
        };
        assert_eq!(ink(0.0), [4, 1]);
        assert_eq!(ink(30.0), [4, 1]);
        let r = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!(cut((-5.0, 5.0), (5.0, 5.0), r), Some(((0.0, 5.0), (5.0, 5.0))));
        assert_eq!(cut((-5.0, 20.0), (5.0, 20.0), r), None);
    }
}
