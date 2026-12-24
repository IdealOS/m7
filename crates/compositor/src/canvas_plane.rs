//! A big canvas on a display plane of its own (#97; docs/canvas-on-a-plane.md).
//!
//! On the Pi 4 the GPU is limited by fill, so panning a canvas with thousands of
//! children cost a screenful of drawing a frame. Instead, the canvas's items are
//! drawn into a buffer bigger than its view (a *picture*), which a display plane
//! scans out over the frame: panning moves the plane's source rectangle, and the
//! GPU draws only the strips that come into view.
//!
//! [`take`] lifts a canvas out of a frame's draw list when one qualifies: it has
//! many children (it's marked, [`crate::scene::CanvasPart`]), draws through an
//! upright view, sits on a plain opaque fill (its window's body) and nothing is
//! drawn over it, and its window isn't animating. The plane shows the part of it
//! inside that fill ([`Lift::inner`]); round it (the window's border and rounded
//! corners) the canvas's items stay in the frame, clipped to those strips, so what
//! the screen shows is what drawing it all on the GPU shows.
//!
//! [`plan`] says what to draw into a picture before showing it, and [`show`] how
//! the plane shows it. The plane is never shown scaled down (that made the Pi's
//! display fall behind, black flashes): a pinch zooming in scales it up until the
//! zoom settles, then it's drawn again sharp; zooming out draws the canvas on the
//! GPU ([`Plan::Fallback`]) until it settles.
//!
//! Nothing here is KMS's: the backend keeps the buffers and draws into them
//! (`backend::kms::canvas_plane`), and tests draw into textures.

use std::collections::HashMap;
use std::ops::Range;

use protocol::NodeId;

use crate::alias::{self, PxRect};
use crate::damage::{order_diff, subtract};
use crate::render::scissor;
use crate::scene::{DrawList, Layer, Rect, Rgba};
use crate::transform::Affine;

/// How far ahead of what's shown a picture is drawn, in the canvas's items'
/// coordinates: half the margin the scene keeps a canvas's children within (see
/// [`crate::canvas::CULL_MARGIN`]), so all that reaches there is in the draw
/// list, and was in the last frame's (a child coming into the list is never
/// taken for one that changed).
pub const AHEAD: f32 = crate::canvas::CULL_MARGIN / 2.0;
/// The smallest side, in physical px, of a canvas worth a plane.
const MIN_SIDE: f32 = 64.0;
/// At most this many rectangles are drawn again for changes: each costs a pass.
const MAX_CHANGED: usize = 8;

/// A canvas taken out of a frame's draw list, for a plane to show.
#[derive(Debug, Clone)]
pub struct Lift {
    pub node: NodeId,
    /// Its items in its own coordinates, with no transform, and their clips the
    /// canvas's own clipping nothing (see [`normalized`]).
    pub layers: Vec<Layer>,
    /// Its view: from its items' coordinates to the screen (logical px).
    pub view: Affine,
    /// A pinch or zoom is under way.
    pub zooming: bool,
    /// Where the plane shows it: logical px, on whole physical pixels.
    pub inner: Rect,
    /// The opaque colour under it, which the picture is cleared to.
    pub fill: Rgba,
    /// Where its layers were in the list, what they were, and how many ring
    /// layers stand in for them.
    at: usize,
    taken: Vec<Layer>,
    ring: usize,
    /// It's a scroll view ([`crate::scroll_plane`]): never scaled, always shown
    /// from whole pixels, its items drawn moved, not through a transform (which
    /// draws text from its curves, not as the frame does).
    pub whole: bool,
    /// How tall all it scrolls through is, for a scroll view.
    pub height: f32,
}

impl Lift {
    /// A scroll view, its items `layers` from its content's corner, which `view`
    /// places. Nothing was taken from the list for it.
    pub(crate) fn whole(
        node: NodeId,
        layers: Vec<Layer>,
        view: Affine,
        inner: Rect,
        fill: Rgba,
        height: f32,
    ) -> Lift {
        let (at, taken, ring) = (0, Vec::new(), 0);
        Lift { node, layers, view, zooming: false, inner, fill, at, taken, ring, whole: true, height }
    }

    /// Put the canvas back in `list`, as it was before [`take`].
    pub fn restore(self, list: &mut DrawList) {
        list.layers.splice(self.at..self.at + self.ring, self.taken);
    }

    /// What the plane shows, in the canvas's items' coordinates.
    pub fn shown(&self) -> Rect {
        self.view.inverse().map_or(EMPTY, |back| back.bounds(self.inner))
    }

    /// Its view's zoom: logical px per unit of its items' coordinates.
    pub fn zoom(&self) -> f32 {
        self.view.a
    }
}

const EMPTY: Rect = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

/// Take the canvas a plane can show out of `list` (drawn at `scale`), leaving
/// what's drawn round where the plane shows it. `None` (and `list` untouched) if
/// none qualifies.
pub fn take(list: &mut DrawList, scale: f32) -> Option<Lift> {
    take_or_why(list, scale).ok()
}

/// [`take`], or why no canvas qualifies (`None` when there's no big canvas at
/// all), for the log.
pub fn take_or_why(list: &mut DrawList, scale: f32) -> Result<Lift, Option<&'static str>> {
    // Snow falls over windows.
    if list.particles.is_some() {
        return Err(Some("snow falls over windows"));
    }
    let items = |r: &std::ops::Range<usize>| list.layers[r.clone()].iter().map(Layer::items).sum::<usize>();
    let Some((node, range)) = runs(list).into_iter().max_by_key(|(_, r)| items(r)) else {
        let marked = list.layers.iter().any(|l| l.canvas.is_some());
        return Err(marked.then_some("its view isn't upright, or it has effects, images or split parts"));
    };
    let group = &list.layers[range.clone()];
    let (Some(view), Some(part)) = (group[0].transform, group[0].canvas.as_deref().copied()) else {
        return Err(None);
    };
    // Its window isn't fading, scaling or moving on its own.
    let window = group[0].key.0;
    if list.layers.iter().any(|l| l.key.0 == window && l.effect.is_some()) {
        return Err(Some("its window is animating"));
    }
    let (fill, inner) = under(list.layers[..range.start].iter(), part.shown, scale, false)
        .ok_or(Some("no plain opaque fill under it"))?;
    if inner.w * scale < MIN_SIDE || inner.h * scale < MIN_SIDE {
        return Err(Some("too small"));
    }
    if list.layers[range.end..].iter().any(|l| crate::overlay::drawn_over(l, inner)) {
        return Err(Some("something is drawn over it"));
    }
    let ring: Vec<Layer> =
        subtract(part.shown, inner).into_iter().flat_map(|s| clipped(group, s, &view)).collect();
    let rings = ring.len();
    let taken: Vec<Layer> = list.layers.splice(range.clone(), ring).collect();
    let layers = taken.iter().map(|l| normalized(l, part.clip)).collect();
    Ok(Lift {
        node,
        layers,
        view,
        zooming: part.zooming,
        inner,
        fill,
        at: range.start,
        taken,
        ring: rings,
        whole: false,
        height: 0.0,
    })
}

/// A canvas's items drawn into a buffer: item point `p` at buffer px
/// `(p - origin) * zoom`.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// The buffer's size, px.
    pub size: (u32, u32),
    pub origin: (f32, f32),
    /// Buffer px per unit of the items' coordinates.
    pub zoom: f32,
    /// What it's cleared to.
    pub fill: Rgba,
    /// What of it is drawn, in the items' coordinates.
    pub valid: Rect,
    /// The items as drawn there.
    pub layers: Vec<Layer>,
    /// A scroll view's ([`Lift::whole`]).
    pub whole: bool,
}

impl Picture {
    /// One of `lift` with nothing drawn yet.
    pub fn blank(lift: &Lift, size: (u32, u32), origin: (f32, f32), zoom: f32) -> Picture {
        let (fill, whole) = (lift.fill, lift.whole);
        Picture { size, origin, zoom, fill, valid: EMPTY, layers: Vec::new(), whole }
    }

    /// What it can hold, in the items' coordinates.
    pub fn extent(&self) -> Rect {
        Rect {
            x: self.origin.0,
            y: self.origin.1,
            w: self.size.0 as f32 / self.zoom,
            h: self.size.1 as f32 / self.zoom,
        }
    }

    /// Item-coordinate `r` in buffer px, rounded out and kept within the buffer.
    pub fn px(&self, r: Rect) -> Option<Rect> {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let x0 = ((r.x - self.origin.0) * self.zoom).floor().max(0.0);
        let y0 = ((r.y - self.origin.1) * self.zoom).floor().max(0.0);
        let x1 = ((r.x + r.w - self.origin.0) * self.zoom).ceil().min(w);
        let y1 = ((r.y + r.h - self.origin.1) * self.zoom).ceil().min(h);
        (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }

    /// `r` with its edges on the nearest of the picture's pixels. The same place
    /// comes out a rounding error apart as the window moves; without this, that
    /// error was a strip to draw.
    pub(crate) fn on_pixels(&self, r: Rect) -> Rect {
        let edge = |v: f32, origin: f32| ((v - origin) * self.zoom).round();
        let (x0, y0) = (edge(r.x, self.origin.0), edge(r.y, self.origin.1));
        let (x1, y1) = (edge(r.x + r.w, self.origin.0), edge(r.y + r.h, self.origin.1));
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let (x0, y0) = (x0.clamp(0.0, w), y0.clamp(0.0, h));
        self.items(Rect { x: x0, y: y0, w: x1.min(w) - x0, h: y1.min(h) - y0 })
    }

    /// Buffer px `r` in the items' coordinates.
    fn items(&self, r: Rect) -> Rect {
        Rect {
            x: self.origin.0 + r.x / self.zoom,
            y: self.origin.1 + r.y / self.zoom,
            w: r.w / self.zoom,
            h: r.h / self.zoom,
        }
    }

    /// How to draw `rects` (the items' coordinates) of `layers` into it: the
    /// list, at scale 1, and the parts of the buffer it's drawn into (`None`, all
    /// of it), each cleared first. With `aliased`, those are what aliases of the
    /// buffer cover, which is more than `rects`: each starts at a multiple of 16
    /// pixels, and those that overlap are made one ([`alias::plan`]). So the list
    /// has the items in the parts cleared, not only in `rects`: an item left out
    /// of one would be wiped off the picture.
    pub fn drawing(
        &self,
        layers: &[Layer],
        rects: &[Rect],
        aliased: bool,
    ) -> (DrawList, Option<Vec<PxRect>>) {
        let Some(parts) = self.parts(rects, aliased) else { return (self.list(layers), None) };
        // A pixel more, for what's drawn just outside its own bounds.
        let cleared: Vec<Rect> =
            parts.iter().map(|&p| self.items(alias::logical(p, 1.0)).expand(1.0 / self.zoom)).collect();
        let mut culled: Vec<Layer> =
            layers.iter().map(|l| crate::damage::within_any(l, &cleared)).filter(|l| l.items() > 0).collect();
        // Nothing there but the fill: still a layer, as a list with none is drawn
        // as a new frame, all of it cleared.
        if culled.is_empty() {
            culled.push(Layer::default());
        }
        (self.list(&culled), Some(parts))
    }

    /// The parts of the buffer drawn for `rects`: see [`Picture::drawing`].
    fn parts(&self, rects: &[Rect], aliased: bool) -> Option<Vec<PxRect>> {
        let px: Vec<PxRect> = rects.iter().filter_map(|r| scissor(self.px(*r)?, 1.0, self.size)).collect();
        if aliased { alias::plan(&px, self.size) } else { Some(px) }
    }

    /// How much of what the display shows of it, the parts `seen`, is drawn or
    /// cleared for `rects` (through aliases): 0 if none, 1 if all. The strip scrolling
    /// brings in is past what's shown, so a scroll view's one buffer goes on being
    /// drawn into, rather than each strip into all three in turn.
    pub fn in_sight(&self, rects: &[Rect], seen: &[PxRect]) -> f32 {
        let Some(parts) = self.parts(rects, true) else { return 1.0 };
        let area = |r: &PxRect| r[2] as f32 * r[3] as f32;
        let both = |a: &PxRect, b: &PxRect| {
            let len = |i: usize| (a[i] + a[i + 2]).min(b[i] + b[i + 2]).saturating_sub(a[i].max(b[i])) as f32;
            len(0) * len(1)
        };
        let share = |s: &PxRect| parts.iter().map(|p| both(p, s)).sum::<f32>() / area(s).max(1.0);
        seen.iter().map(share).fold(0.0, f32::max)
    }

    /// The list that draws `layers` into it, at scale 1.
    pub fn list(&self, layers: &[Layer]) -> DrawList {
        if self.whole {
            let layers = layers.iter().map(|l| l.shifted(-self.origin.0, -self.origin.1)).collect();
            return DrawList { layers, ..DrawList::default() };
        }
        let to = Affine::translate(-self.origin.0, -self.origin.1).then(&Affine::scale(self.zoom, self.zoom));
        let layers = layers.iter().map(|l| Layer { transform: Some(to), ..l.clone() }).collect();
        DrawList { layers, ..DrawList::default() }
    }
}

/// What to do before showing a canvas on its plane.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Draw it on the GPU this frame ([`Lift::restore`]): it's zooming out.
    Fallback,
    /// Draw `rects` (items' coordinates) of it into a picture at `origin` and
    /// `zoom`: one `fresh` (cleared, nothing kept), or the one it had, brought up
    /// to date. All of `valid` is then drawn. Then show it ([`show`]).
    Draw { origin: (f32, f32), zoom: f32, fresh: bool, rects: Vec<Rect>, valid: Rect },
}

/// What to draw into a picture of `size` px for `lift` (drawn at `scale`), the
/// buffer holding `old` (if it holds `lift`'s canvas).
pub fn plan(old: Option<&Picture>, lift: &Lift, scale: f32, size: (u32, u32)) -> Plan {
    let zoom = lift.zoom() * scale;
    let shown = lift.shown();
    let want = shown.expand(AHEAD);
    let old = old.filter(|p| p.size == size && p.fill == lift.fill);
    if let Some(p) = old {
        let unscaled = same(p.zoom, zoom);
        // Zooming out would show it scaled down: on the GPU until it settles.
        if lift.zooming && !unscaled && zoom < p.zoom {
            return Plan::Fallback;
        }
        // Panned, or zooming in (shown scaled up), and still within it.
        if (unscaled || lift.zooming) && contains(&p.extent(), &shown) {
            let want = p.on_pixels(want);
            let mut rects = minus(want, p.valid);
            let kept = p.valid.intersect(&want);
            if !kept.is_empty() {
                let mut changed = Vec::new();
                order_diff(&p.layers, &lift.layers, kept, &mut changed);
                rects.extend(changed.into_iter().map(|r| r.intersect(&kept)).filter(|r| !r.is_empty()));
            }
            let rects = merged(rects);
            return Plan::Draw { origin: p.origin, zoom: p.zoom, fresh: false, rects, valid: want };
        }
    }
    // A new picture at this zoom, what's shown in its middle, on whole pixels so
    // that unscaled its pixels are the screen's.
    let (w, h) = (size.0 as f32, size.1 as f32);
    let corner = |at: f32, len: f32, room: f32| at - ((room - len * zoom) / 2.0).max(0.0).floor() / zoom;
    let mut origin = (corner(shown.x, shown.w, w), corner(shown.y, shown.h, h));
    // Scrolled between pixels, its items are still drawn on them.
    if lift.whole {
        origin = (origin.0.round(), origin.1.round());
    }
    let extent = Rect { x: origin.0, y: origin.1, w: w / zoom, h: h / zoom };
    let valid = Picture::blank(lift, size, origin, zoom).on_pixels(want);
    Plan::Draw { origin, zoom, fresh: true, rects: vec![want.intersect(&extent)], valid }
}

/// Where the plane shows `p` for `lift` (drawn at `scale`): the source
/// rectangle in buffer px (x, y, width, height), and the destination on screen
/// in physical px.
pub fn show(p: &Picture, lift: &Lift, scale: f32) -> ([f32; 4], [i32; 4]) {
    let s = lift.shown();
    let src = [(s.x - p.origin.0) * p.zoom, (s.y - p.origin.1) * p.zoom, s.w * p.zoom, s.h * p.zoom];
    let r = lift.inner;
    let px = |v: f32| (v * scale).round() as i32;
    let dest = [px(r.x), px(r.y), px(r.x + r.w) - px(r.x), px(r.y + r.h) - px(r.y)];
    // At the picture's own zoom it's shown unscaled, from whole pixels: exactly,
    // as a source even 0.0002 px narrower than where it goes has the Pi's display
    // scale it, and one starting at 477.9998 start at 477.
    if same(p.zoom, lift.zoom() * scale) {
        return ([src[0].round(), src[1].round(), dest[2] as f32, dest[3] as f32], dest);
    }
    (src, dest)
}

/// After drawing `plan` (a [`Plan::Draw`]) for `lift`: the picture the buffer
/// then holds, `old` being what it held.
pub fn drawn(old: Option<Picture>, plan: &Plan, lift: &Lift, size: (u32, u32)) -> Option<Picture> {
    let Plan::Draw { origin, zoom, fresh, valid, .. } = plan else { return old };
    let mut p = match old {
        Some(p) if !fresh => p,
        _ => Picture::blank(lift, size, *origin, *zoom),
    };
    p.valid = *valid;
    p.layers = lift.layers.clone();
    Some(p)
}

fn runs(list: &DrawList) -> Vec<(NodeId, Range<usize>)> {
    let mut runs: Vec<(NodeId, Range<usize>)> = Vec::new();
    let mut i = 0;
    while i < list.layers.len() {
        let Some(part) = &list.layers[i].canvas else {
            i += 1;
            continue;
        };
        let start = i;
        while i < list.layers.len() && list.layers[i].canvas.as_ref().map(|c| c.node) == Some(part.node) {
            i += 1;
        }
        runs.push((part.node, start..i));
    }
    let mut seen: HashMap<NodeId, usize> = HashMap::new();
    runs.iter().for_each(|(n, _)| *seen.entry(*n).or_default() += 1);
    runs.retain(|(n, range)| seen[n] == 1 && keepable(&list.layers[range.clone()]));
    runs
}

/// A canvas's parts can be shown from a picture.
fn keepable(group: &[Layer]) -> bool {
    let Some(first) = group.first() else { return false };
    let (Some(view), Some(part)) = (first.transform, &first.canvas) else { return false };
    let upright = view.b == 0.0 && view.c == 0.0 && view.a > 0.0 && same(view.a, view.d);
    upright
        && group.iter().all(|l: &Layer| {
            l.transform == Some(view)
                && l.canvas.as_ref() == Some(part)
                && l.effect.is_none()
                && l.images.iter().all(|i| i.shader.is_none() && i.shared.is_none() && i.group.is_none())
        })
}

/// `layer`'s items as a picture keeps them: without its transform, and with
/// clips that were the canvas's own (`shown`, which changes as the view moves)
/// clipping nothing, so an item that only came further into view compares the
/// same. The picture's own edges clip them instead.
fn normalized(layer: &Layer, shown: Rect) -> Layer {
    let mut out = Layer { transform: None, canvas: None, effect: None, zooming: 0, ..layer.clone() };
    let open = |clip: &mut Rect| {
        if *clip == shown {
            *clip = Rect::INFINITE;
        }
    };
    out.quads.iter_mut().for_each(|q| open(&mut q.clip));
    out.texts.iter_mut().for_each(|t| open(&mut t.clip));
    out.images.iter_mut().for_each(|i| open(&mut i.clip));
    out.paths.iter_mut().for_each(|p| open(&mut p.clip));
    out
}

/// `rects` with those that overlap made one, and then the pair whose union adds
/// least made one until [`MAX_CHANGED`] are left.
fn merged(mut rects: Vec<Rect>) -> Vec<Rect> {
    loop {
        let overlap = (0..rects.len())
            .flat_map(|i| (i + 1..rects.len()).map(move |j| (i, j)))
            .find(|&(i, j)| !rects[i].intersect(&rects[j]).is_empty());
        let pick = overlap.or_else(|| {
            (rects.len() > MAX_CHANGED).then(|| {
                let cost = |(i, j): (usize, usize)| {
                    rects[i].union(&rects[j]).area() - rects[i].area() - rects[j].area()
                };
                (0..rects.len())
                    .flat_map(|i| (i + 1..rects.len()).map(move |j| (i, j)))
                    .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
                    .expect("more than one")
            })
        });
        let Some((i, j)) = pick else { return rects };
        let gone = rects.swap_remove(j);
        rects[i] = rects[i].union(&gone);
    }
}

/// What's drawn under a canvas showing `shown` (logical px on screen) by
/// `layers`, those drawn before it: the colour of the frontmost item there, if
/// it's a plain opaque quad, and the part of `shown` it fills (inside its
/// border and rounded corners). `None` when anything else is frontmost (an item
/// of another kind, a turned layer, an effect) or it fills none of it. With `most`,
/// the biggest part of `shown` clear of its corners, not only what's as far in from
/// every side; and what's inside a quad that's only a border (a focused list's), if
/// one is over it.
pub(crate) fn under<'a>(
    layers: impl DoubleEndedIterator<Item = &'a Layer>,
    shown: Rect,
    scale: f32,
    most: bool,
) -> Option<(Rgba, Rect)> {
    let mut shown = shown;
    let biggest = |parts: [Rect; 2], shown: Rect| {
        let parts = parts.map(|r| r.intersect(&shown));
        parts.into_iter().max_by(|a, b| a.area().total_cmp(&b.area())).expect("two")
    };
    for l in layers.rev() {
        let reaches = |r: Rect| !r.intersect(&shown).is_empty();
        let bounds = |r: Rect| l.transform.map_or(r, |t| t.bounds(r));
        let any = l.texts.iter().any(|t| reaches(bounds(crate::damage::text_bounds(t))))
            || l.paths.iter().any(|p| reaches(bounds(crate::damage::path_bounds(p))))
            || l.images.iter().any(|i| reaches(bounds(crate::damage::image_bounds(i))));
        // Quads where they paint: on whole pixels (as windows' are), a quad
        // just outside `shown` doesn't touch it.
        let paints = |q: &crate::scene::QuadItem| {
            let o = bounds(q.rect.intersect(&q.clip)).intersect(&shown);
            !o.is_empty() && o.w * o.h > 0.0
        };
        let mut quads = l.quads.iter().rev().filter(|q| paints(q)).peekable();
        let mut inside = shown;
        if most && !any && l.effect.is_none() && l.transform.is_none() {
            while let Some(q) = quads.next_if(|q| q.color.0[3] == 0) {
                let opaque = crate::scene::QuadItem { color: Rgba::BLACK, ..q.clone() };
                inside = biggest(filled_parts(&opaque, scale)?, inside);
            }
        }
        let Some(q) = quads.next() else {
            shown = inside;
            if any || (l.effect.is_some() && layers_reach(l, shown)) {
                return None;
            }
            continue;
        };
        if any || l.effect.is_some() || l.transform.is_some() {
            return None;
        }
        let inner =
            if most { biggest(filled_parts(q, scale)?, inside) } else { filled(q, scale)?.intersect(&shown) };
        let some = !inner.is_empty() && inner.w * scale >= 1.0 && inner.h * scale >= 1.0;
        return some.then_some((q.color, inner));
    }
    None
}

/// Some item of `l` reaches into `area`.
fn layers_reach(l: &Layer, area: Rect) -> bool {
    crate::damage::within(l, area).items() > 0
}

/// Where quad `q` paints its fill colour, opaque, on whole pixels, the two ways
/// round its corners: all of its height but in from its sides, and the other way.
/// `None` if its fill isn't one opaque colour.
fn filled_parts(q: &crate::scene::QuadItem, scale: f32) -> Option<[Rect; 2]> {
    let all = filled(q, scale)?;
    let square = crate::scene::QuadItem { radius: 0.0, corners: None, ..q.clone() };
    let straight = filled(&square, scale)?;
    Some([
        Rect { x: all.x, w: all.w, y: straight.y, h: straight.h },
        Rect { y: all.y, h: all.h, x: straight.x, w: straight.w },
    ])
}

/// Where quad `q` paints its fill colour, opaque, on whole pixels: inside its
/// border and clear of its rounded corners. `None` if its fill isn't one
/// opaque colour.
fn filled(q: &crate::scene::QuadItem, scale: f32) -> Option<Rect> {
    let plain = q.gradient.is_none() && q.blur == 0.0 && q.inset.is_none() && q.color.0[3] == 255;
    if !plain {
        return None;
    }
    let corners = q.corners.map_or(0.0, |c| c.get().iter().flatten().fold(0.0f32, |m, v| m.max(*v)));
    let r = q.rect.intersect(&q.clip);
    // Square, borderless and on whole pixels, its edges are crisp: all of it.
    // So a canvas filling such a quad (a stage) leaves no ring in the frame, and
    // a pan changes nothing there.
    let whole = |v: f32| ((v * scale) - (v * scale).round()).abs() < 1e-3;
    if q.radius <= 0.0
        && corners <= 0.0
        && q.border_width <= 0.0
        && [r.x, r.y, r.x + r.w, r.y + r.h].into_iter().all(whole)
    {
        return (r.w > 0.0 && r.h > 0.0).then_some(r);
    }
    // A pixel more on each side for anti-aliasing, then whole pixels.
    let px = 1.0 / scale;
    let edge = q.radius.max(corners).max(q.border_width).max(0.0) + px;
    let (x0, y0) = (((r.x + edge) * scale).ceil() / scale, ((r.y + edge) * scale).ceil() / scale);
    let (x1, y1) =
        (((r.x + r.w - edge) * scale).floor() / scale, ((r.y + r.h - edge) * scale).floor() / scale);
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// `group`, a canvas's parts, drawn only within `strip` (logical px on screen):
/// its items there, clipped to it.
fn clipped(group: &[Layer], strip: Rect, view: &Affine) -> Vec<Layer> {
    let Some(back) = view.inverse() else { return Vec::new() };
    let area = back.bounds(strip);
    group
        .iter()
        .map(|l| {
            let mut l = crate::damage::within(l, area.expand(1.0));
            l.quads.iter_mut().for_each(|q| q.clip = q.clip.intersect(&area));
            l.texts.iter_mut().for_each(|t| t.clip = t.clip.intersect(&area));
            l.images.iter_mut().for_each(|i| i.clip = i.clip.intersect(&area));
            l.paths.iter_mut().for_each(|p| p.clip = p.clip.intersect(&area));
            l.canvas = None;
            l
        })
        .filter(|l| l.items() > 0)
        .collect()
}

fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.w <= outer.x + outer.w
        && inner.y + inner.h <= outer.y + outer.h
}

/// What of `r` isn't in `v`: up to four rectangles.
pub(crate) fn minus(r: Rect, v: Rect) -> Vec<Rect> {
    let both = r.intersect(&v);
    if both.is_empty() || r.is_empty() {
        return if r.is_empty() { Vec::new() } else { vec![r] };
    }
    subtract(r, both)
}

/// Two zooms the same, give or take rounding.
fn same(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(rect: Rect, colour: Rgba) -> crate::scene::QuadItem {
        crate::scene::QuadItem {
            rect,
            color: colour,
            border_color: Rgba([85, 85, 85, 255]),
            border_width: 1.0,
            radius: 3.0,
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }

    /// What's under a canvas is the frontmost thing there: its fill, inside its
    /// border and corners, if it's a plain opaque quad, else nothing.
    #[test]
    fn under_a_canvas_is_the_fill_of_the_quad_in_front_there() {
        let white = Rgba([255, 255, 255, 255]);
        let body = Rect { x: 60.0, y: 60.0, w: 400.0, h: 328.0 };
        let shown = Rect { x: 60.0, y: 88.0, w: 400.0, h: 300.0 };
        let layers = [Layer { quads: vec![quad(body, white)], ..Layer::default() }];
        let (colour, inner) = under(layers.iter(), shown, 1.0, false).expect("the body");
        assert_eq!(colour, white);
        // Clear of the 1 px border and 3 px corners, and a pixel more.
        assert_eq!(inner, Rect { x: 64.0, y: 88.0, w: 392.0, h: 296.0 });
        // Translucent, or with a turned layer in front, nothing.
        let glass = [Layer { quads: vec![quad(body, Rgba([255, 255, 255, 200]))], ..Layer::default() }];
        assert_eq!(under(glass.iter(), shown, 1.0, false), None);
        let turned = Layer {
            quads: vec![quad(Rect { x: 100.0, y: 100.0, w: 50.0, h: 50.0 }, white)],
            transform: Some(Affine::rotate(0.3)),
            ..Layer::default()
        };
        assert_eq!(under([layers[0].clone(), turned].iter(), shown, 1.0, false), None);
    }

    #[test]
    fn subtracting_a_hole_leaves_the_strips_round_it() {
        let r = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let hole = Rect { x: 10.0, y: 0.0, w: 90.0, h: 40.0 };
        let strips = subtract(r, hole);
        let area: f32 = strips.iter().map(Rect::area).sum();
        assert_eq!(area, r.area() - hole.area());
        assert!(strips.iter().all(|s| s.intersect(&hole).is_empty()));
        assert!(subtract(r, r).is_empty());
    }

    /// Each part of the buffer drawn is cleared first, so the list for it has all
    /// that's in the part, also what aliasing added to it.
    #[test]
    fn a_partial_draw_has_everything_in_the_parts_it_clears() {
        let item = |x: f32, y: f32| quad(Rect { x, y, w: 10.0, h: 10.0 }, Rgba([0, 0, 0, 255]));
        let layers = [Layer { quads: vec![item(40.0, 40.0), item(500.0, 400.0)], ..Layer::default() }];
        let p = Picture {
            size: (640, 512),
            origin: (0.0, 0.0),
            zoom: 1.0,
            fill: Rgba([255, 255, 255, 255]),
            valid: EMPTY,
            layers: Vec::new(),
            whole: false,
        };
        let quads = |list: &DrawList| list.layers.iter().map(|l| l.quads.len()).sum::<usize>();
        // A strip on the right and one along the bottom, neither over an item. As
        // scissors, only they're drawn.
        let strips =
            [Rect { x: 100.0, y: 0.0, w: 1.0, h: 101.0 }, Rect { x: 0.0, y: 100.0, w: 101.0, h: 1.0 }];
        let (list, parts) = p.drawing(&layers, &strips, false);
        assert_eq!((quads(&list), parts.map(|p| p.len())), (0, Some(2)));
        // As aliases they meet in the corner and are made one, over the first item.
        let (list, parts) = p.drawing(&layers, &strips, true);
        assert_eq!(parts, Some(vec![[0, 0, 101, 101]]));
        assert_eq!(quads(&list), 1);
        // With nothing in it, still a layer: a list with none clears everything.
        let (list, _) = p.drawing(&layers, &[Rect { x: 300.0, y: 100.0, w: 20.0, h: 20.0 }], true);
        assert_eq!((list.layers.len(), quads(&list)), (1, 0));
        // Over most of the buffer, all of it.
        let (list, parts) = p.drawing(&layers, &[Rect { x: 0.0, y: 0.0, w: 640.0, h: 400.0 }], true);
        assert_eq!((quads(&list), parts), (2, None));
    }

    /// A lift of a canvas with no items, shown at `inner` through `view`.
    fn lift(view: Affine, zooming: bool) -> Lift {
        Lift {
            node: 2,
            layers: Vec::new(),
            view,
            zooming,
            inner: Rect { x: 10.0, y: 20.0, w: 200.0, h: 100.0 },
            fill: Rgba([255, 255, 255, 255]),
            at: 0,
            taken: Vec::new(),
            ring: 0,
            whole: false,
            height: 0.0,
        }
    }

    /// A strip past what's on screen touches none of it; one that reaches in does.
    #[test]
    fn what_a_draw_touches_of_whats_on_screen_is_counted() {
        let l = lift(Affine::translate(10.0, 20.0), false);
        let p = Picture::blank(&l, (640, 512), (0.0, 0.0), 1.0);
        let strip = |y: f32| [Rect { x: 0.0, y, w: 640.0, h: 48.0 }];
        let seen = [[0, 100, 640, 200], [0, 52, 640, 200]];
        assert_eq!(p.in_sight(&strip(300.0), &seen), 0.0);
        assert_eq!(p.in_sight(&strip(4.0), &seen), 0.0, "just above");
        assert!(p.in_sight(&strip(299.0), &seen) > 0.0);
        assert!(p.in_sight(&strip(5.0), &seen) > 0.0, "still on screen until the flip");
        assert_eq!(p.in_sight(&strip(120.0), &seen), 0.24);
        assert_eq!(p.in_sight(&[Rect { x: 0.0, y: 0.0, w: 640.0, h: 500.0 }], &[]), 1.0, "all of it");
    }

    fn at(x: f32, y: f32, zoom: f32) -> Affine {
        Affine::scale(zoom, zoom).then(&Affine::translate(x, y))
    }

    /// A picture is drawn with what's shown in its middle on whole pixels, and
    /// shown unscaled; a pan draws only the strip coming into view; a pinch in
    /// shows it scaled up, a pinch out falls back, and a settled zoom or a pan
    /// past its edge draws a new one.
    #[test]
    fn plans_draw_strips_scale_up_never_down_and_start_again_when_they_must() {
        let size = (400, 300);
        let first = lift(at(10.0, 20.0, 1.0), false);
        let plan1 = plan(None, &first, 1.0, size);
        let Plan::Draw { origin, zoom, fresh: true, rects, .. } = &plan1 else { panic!("{plan1:?}") };
        assert_eq!((*origin, *zoom), ((-100.0, -100.0), 1.0));
        assert_eq!(rects, &vec![Rect { x: -32.0, y: -32.0, w: 264.0, h: 164.0 }]);
        let p = drawn(None, &plan1, &first, size).unwrap();
        assert_eq!(show(&p, &first, 1.0), ([100.0, 100.0, 200.0, 100.0], [10, 20, 200, 100]));

        // Panned 10 px: the 10 px strip coming into view, the rest kept.
        let panned = lift(at(0.0, 20.0, 1.0), false);
        let plan2 = plan(Some(&p), &panned, 1.0, size);
        assert_eq!(
            plan2,
            Plan::Draw {
                origin: (-100.0, -100.0),
                zoom: 1.0,
                fresh: false,
                rects: vec![Rect { x: 232.0, y: -32.0, w: 10.0, h: 164.0 }],
                valid: Rect { x: -22.0, y: -32.0, w: 264.0, h: 164.0 },
            }
        );
        let p2 = drawn(Some(p.clone()), &plan2, &panned, size).unwrap();
        assert_eq!(show(&p2, &panned, 1.0).0, [110.0, 100.0, 200.0, 100.0]);
        // Not moved: nothing to draw.
        assert_eq!(
            plan(Some(&p2), &panned, 1.0, size),
            Plan::Draw {
                origin: (-100.0, -100.0),
                zoom: 1.0,
                fresh: false,
                rects: Vec::new(),
                valid: p2.valid,
            }
        );

        // Pinching in: the same picture, shown scaled up (half as much of it).
        let pinched = lift(at(10.0, 20.0, 2.0), true);
        let Plan::Draw { fresh: false, zoom: 1.0, .. } = plan(Some(&p), &pinched, 1.0, size) else {
            panic!()
        };
        assert_eq!(show(&p, &pinched, 1.0).0, [100.0, 100.0, 100.0, 50.0]);
        // Pinching out would scale it down: on the GPU instead.
        assert_eq!(plan(Some(&p), &lift(at(10.0, 20.0, 0.5), true), 1.0, size), Plan::Fallback);
        // Settled at a new zoom: a new picture at that zoom, unscaled.
        let settled = lift(at(10.0, 20.0, 0.5), false);
        let Plan::Draw { zoom: 0.5, fresh: true, .. } = plan(Some(&p), &settled, 1.0, size) else { panic!() };
        // Panned past what it holds: a new one.
        let far = lift(at(-500.0, 20.0, 1.0), false);
        let Plan::Draw { fresh: true, origin, .. } = plan(Some(&p), &far, 1.0, size) else { panic!() };
        assert_eq!(origin, (410.0, -100.0));
    }
}
