//! Region damage: which parts of the screen changed between two frames, and what to
//! redraw in a buffer that last held an older frame.
//!
//! Damage comes from comparing each frame's [`DrawList`] with the last one. The draw
//! list is exactly what gets drawn, so anything that would draw differently (an app's
//! commit, a hover, a caret, the clock, a window moving) is damage by construction,
//! and nothing that changes the picture can be missed. Layers are matched by their key
//! (the window they were drawn from): a layer that appears, disappears or changes place
//! in the stacking order damages its whole area, old and new. Within a layer that kept
//! its place, items are compared one by one, and the boxes around the changed items,
//! before and after, are the damage: dragging a window gives where it was and where it
//! is. A layer with an effect (a window animating, see [`crate::scene::Effect`])
//! damages where it's drawn, before and after, whenever it or its effect changed:
//! the whole window, as it's shown as one image.
//!
//! The KMS backend draws into three scanout buffers in turn, so the buffer being drawn
//! holds the frame from three frames ago. [`DamageTracker`] keeps the last few frames'
//! damage and gives each buffer everything that changed since it was last drawn.

use std::collections::{HashMap, VecDeque};

use protocol::NodeId;

use crate::scene::{DrawList, ImageItem, Layer, QuadItem, Rect, TextItem};

/// Room around an item for what's drawn just outside its rect: the quad shader's
/// one-pixel anti-aliasing pad (at scales up to 2), plus rounding to whole pixels.
const MARGIN: f32 = 2.0;
/// At most this many rectangles per redraw; more are merged.
const MAX_RECTS: usize = 4;
/// Damage covering more of the screen than this is redrawn whole: a full redraw clears
/// for free, where a partial one keeps the old contents and fills the damage.
const FULL_FRACTION: f32 = 0.6;
/// Frames of damage kept, for buffers that last held an older frame.
const HISTORY: usize = 8;

/// Damage between frames, per scanout buffer.
pub struct DamageTracker {
    prev: Option<(DrawList, (f32, f32))>,
    /// The number of the last frame recorded.
    frame: u64,
    /// Each recent frame's damage, oldest first; `None` was a full redraw.
    history: VecDeque<(u64, Option<Vec<Rect>>)>,
    /// For each buffer, the frame it holds, once drawn.
    drawn: Vec<Option<u64>>,
    /// What an opaque plane covered in the last frame ([`DamageTracker::next_frame_under`]).
    cover: Option<Rect>,
}

impl DamageTracker {
    pub fn new(buffers: usize) -> DamageTracker {
        DamageTracker {
            prev: None,
            frame: 0,
            history: VecDeque::new(),
            drawn: vec![None; buffers],
            cover: None,
        }
    }

    /// Compare `list`, for a screen of `screen` (logical size), with the last frame's.
    /// Returns the rectangles that changed, `None` for everything (the first frame, a new
    /// screen size, or too much changed), or an empty list when nothing visible changed,
    /// in which case nothing is recorded and the frame can be skipped.
    pub fn next_frame(&mut self, list: &DrawList, screen: (f32, f32)) -> Option<Vec<Rect>> {
        self.next_frame_under(list, screen, None)
    }

    /// [`DamageTracker::next_frame`] with an opaque plane over `cover` (logical px,
    /// on whole pixels): what changes there isn't seen, so it isn't damage, and the
    /// buffers may hold anything there. Once the plane goes, or moves, what it
    /// uncovers is damage, whatever changed.
    pub fn next_frame_under(
        &mut self,
        list: &DrawList,
        screen: (f32, f32),
        cover: Option<Rect>,
    ) -> Option<Vec<Rect>> {
        let was = std::mem::replace(&mut self.cover, cover);
        let damage = match &self.prev {
            Some((prev, size)) if *size == screen => {
                layers_diff(prev, list, cover.is_some()).and_then(|rects| {
                    // Cut from one rectangle, what's left on one side of it never
                    // overlaps what's left on another, so they aren't merged over it.
                    let seen = |r: Rect| cover.map_or(vec![r], |c| subtract(r, r.intersect(&c)));
                    let uncovered = was.filter(|_| was != cover);
                    simplify(rects.into_iter().chain(uncovered).flat_map(seen).collect(), screen)
                })
            }
            _ => None,
        };
        self.prev = Some((list.clone(), screen));
        if damage.as_ref().is_some_and(Vec::is_empty) {
            return damage;
        }
        self.frame += 1;
        self.history.push_back((self.frame, damage.clone()));
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
        damage
    }

    /// What to redraw in `buffer` for the frame [`DamageTracker::next_frame`] just
    /// recorded: everything that changed since the buffer was last drawn. `None` means all
    /// of it (the buffer was never drawn, or held a frame older than the history).
    pub fn region_for(&self, buffer: usize, screen: (f32, f32)) -> Option<Vec<Rect>> {
        let since = self.drawn.get(buffer).copied().flatten()?;
        if self.frame - since > self.history.len() as u64 {
            return None;
        }
        let mut rects = Vec::new();
        for (frame, damage) in &self.history {
            if *frame > since {
                rects.extend(damage.as_ref()?.iter().copied());
            }
        }
        simplify(rects, screen)
    }

    /// Forget what every buffer holds, so the next frame is drawn whole, and each
    /// buffer the first time it's drawn after: after a change that redraws the whole
    /// picture without changing the draw list (drawing buffered or not).
    pub fn invalidate(&mut self) {
        self.prev = None;
        self.drawn.iter_mut().for_each(|d| *d = None);
    }

    /// `buffer` now holds the frame just recorded.
    pub fn drew(&mut self, buffer: usize) {
        if let Some(d) = self.drawn.get_mut(buffer) {
            *d = Some(self.frame);
        }
    }
}

/// What of `r` is outside `hole` (which it holds): up to four rectangles, those
/// above and below it as wide as `r`.
pub(crate) fn subtract(r: Rect, hole: Rect) -> Vec<Rect> {
    if hole.is_empty() {
        return if r.is_empty() { Vec::new() } else { vec![r] };
    }
    let mut out = Vec::new();
    let (r1, b1) = (r.x + r.w, r.y + r.h);
    let (h1, hb) = (hole.x + hole.w, hole.y + hole.h);
    if hole.y > r.y {
        out.push(Rect { x: r.x, y: r.y, w: r.w, h: hole.y - r.y });
    }
    if hb < b1 {
        out.push(Rect { x: r.x, y: hb, w: r.w, h: b1 - hb });
    }
    if hole.x > r.x {
        out.push(Rect { x: r.x, y: hole.y, w: hole.x - r.x, h: hole.h });
    }
    if h1 < r1 {
        out.push(Rect { x: h1, y: hole.y, w: r1 - h1, h: hole.h });
    }
    out.retain(|r| !r.is_empty());
    out
}

/// The rectangles that differ between two draw lists, or `None` if layers can't be
/// matched (two with the same key).
pub(crate) fn diff(old: &DrawList, new: &DrawList) -> Option<Vec<Rect>> {
    layers_diff(old, new, false)
}

/// [`diff`]. With `close`, what changed in a layer is told apart by kind
/// ([`kinds_diff`]) rather than boxed together: under a plane that's scrolling a list,
/// the box round its rows and its scrollbar would take in more than the plane covers.
fn layers_diff(old: &DrawList, new: &DrawList, close: bool) -> Option<Vec<Rect>> {
    let index = |list: &DrawList| -> Option<HashMap<(NodeId, u32), usize>> {
        let mut map = HashMap::new();
        for (i, layer) in list.layers.iter().enumerate() {
            if map.insert(layer.key, i).is_some() {
                return None;
            }
        }
        Some(map)
    };
    let (was, now) = (index(old)?, index(new)?);
    let mut out = Vec::new();
    // An animated background: its changes show only where the desktop does.
    let backdrop = new.backdrop_damage.as_ref().zip(new.layers.first()).map(|(r, l)| (r, l.key));
    if let Some((shows, _)) = backdrop
        && old.particles != new.particles
    {
        out.extend(shows.iter().copied());
    }
    // The background's layers: the desktop's own and, just over it, its picture
    // (the globe's shader node, which changes as the Earth turns).
    let background = |key: &(NodeId, u32), n: usize| {
        backdrop
            .is_some_and(|(_, k)| (n == 0 && k == *key) || (n == 1 && key.0 == crate::scene::DESKTOP_PHOTO))
    };
    for (key, &n) in &now {
        match was.get(key) {
            Some(&o) if o == n && background(key, n) => {
                let mut changed = Vec::new();
                layer_diff(&old.layers[o], &new.layers[n], &mut changed);
                if !changed.is_empty() {
                    out.extend(backdrop.map_or(&[][..], |(r, _)| r.as_slice()).iter().copied());
                }
            }
            None => out.extend(layer_bounds(&new.layers[n])),
            // Another place in the stacking order: what it covers, and is covered by,
            // changed everywhere it is and was.
            Some(&o) if o != n => {
                out.extend(layer_bounds(&old.layers[o]));
                out.extend(layer_bounds(&new.layers[n]));
            }
            Some(&o) => {
                let (a, b) = (&old.layers[o], &new.layers[n]);
                let plain = |l: &Layer| l.effect.is_none() && l.transform.is_none();
                if close && plain(a) && plain(b) {
                    kinds_diff(a, b, &mut out);
                } else {
                    layer_diff(a, b, &mut out);
                }
            }
        }
    }
    for (key, &o) in &was {
        if !now.contains_key(key) {
            out.extend(layer_bounds(&old.layers[o]));
        }
    }
    Some(out)
}

/// What of `a` and `b`, a kind of item in a layer before and after, may draw
/// differently: without the items they start and end with in common, and without
/// those that draw nothing (clipped out of sight). An app makes and drops a list's
/// rows past its ends as it scrolls, which moves all the others along in the layer
/// but changes nothing seen (#1306).
fn differing<'a, T>(
    a: &'a [T],
    b: &'a [T],
    same: fn(&T, &T) -> bool,
    bounds: fn(&T) -> Rect,
) -> (Vec<&'a T>, Vec<&'a T>) {
    // Mostly nothing changed: told without a look at what's in sight.
    let start = a.iter().zip(b).take_while(|(x, y)| same(x, y)).count();
    let (a, b) = (&a[start..], &b[start..]);
    if a.is_empty() && b.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let seen = |items: &'a [T]| -> Vec<&'a T> { items.iter().filter(|x| !bounds(x).is_empty()).collect() };
    let (mut a, mut b) = (seen(a), seen(b));
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| same(x, y)).count();
    a.truncate(a.len() - end);
    b.truncate(b.len() - end);
    let start = a.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    a.drain(..start);
    b.drain(..start);
    (a, b)
}

/// Damage within a layer that kept its place, however many items it had and has:
/// of each kind (a layer draws all of one, then the next), those between the
/// first and the last that differ.
fn kinds_diff(a: &Layer, b: &Layer, out: &mut Vec<Rect>) {
    fn kind<T>(a: &[T], b: &[T], same: fn(&T, &T) -> bool, bounds: fn(&T) -> Rect, out: &mut Vec<Rect>) {
        let (a, b) = differing(a, b, same, bounds);
        let mut grown = None;
        a.into_iter().chain(b).for_each(|x| grow(&mut grown, bounds(x)));
        out.extend(grown);
    }
    kind(&a.quads, &b.quads, |x, y| x == y, quad_bounds, out);
    kind(&a.images, &b.images, same_image, image_bounds, out);
    kind(&a.paths, &b.paths, |x, y| x == y, path_bounds, out);
    kind(&a.texts, &b.texts, |x, y| x == y, text_bounds, out);
}

/// Damage within a layer that kept its place: the box around its changed items
/// before, and the box around them after. When it shows more or fewer items of a
/// kind than it did, those are all between the first and the last that differ. With
/// an effect, everywhere it's drawn, before and after, if anything changed.
pub(crate) fn layer_diff(a: &Layer, b: &Layer, out: &mut Vec<Rect>) {
    if a.effect.is_some() || b.effect.is_some() {
        if a != b {
            out.extend(layer_bounds(a));
            out.extend(layer_bounds(b));
        }
        return;
    }
    if a.transform != b.transform || a.zooming != b.zooming {
        out.extend(layer_bounds(a));
        out.extend(layer_bounds(b));
        return;
    }
    /// The boxes around what changed, before and after.
    type Boxes = (Option<Rect>, Option<Rect>);
    fn kind<T>(a: &[T], b: &[T], same: fn(&T, &T) -> bool, bounds: fn(&T) -> Rect, out: &mut Boxes) {
        let (a, b) = differing(a, b, same, bounds);
        let paired = a.len() == b.len();
        let changed = |i: usize| !paired || !same(a[i], b[i]);
        (0..a.len()).filter(|&i| changed(i)).for_each(|i| grow(&mut out.0, bounds(a[i])));
        (0..b.len()).filter(|&i| changed(i)).for_each(|i| grow(&mut out.1, bounds(b[i])));
    }
    let mut boxes = (None, None);
    kind(&a.quads, &b.quads, |x, y| x == y, quad_bounds, &mut boxes);
    kind(&a.texts, &b.texts, |x, y| x == y, text_bounds, &mut boxes);
    kind(&a.images, &b.images, same_image, image_bounds, &mut boxes);
    kind(&a.paths, &b.paths, |x, y| x == y, path_bounds, &mut boxes);
    // Inside a transform, the boxes round where the changes are drawn.
    let drawn = |r: Rect| a.transform.map_or(r, |t| t.bounds(r).expand(MARGIN));
    out.extend(boxes.0.map(drawn));
    out.extend(boxes.1.map(drawn));
}

/// Where `a` and `b`, two runs of layers without transforms or effects, draw
/// differently within `area`, added to `out` (rectangles that may reach past
/// it). Items compare in the order they're drawn (by layer; in each, quads,
/// images, paths, then text), whichever layers hold them: a run split into
/// layers differently draws the same.
///
/// A pixel draws differently only if the items over it, in order, differ;
/// then some place in the order where the two runs' items differ holds one
/// that covers it. So with the common start and end left out, what's between
/// is compared item by item when it's as long in both runs, and is all drawn
/// again when it isn't.
pub(crate) fn order_diff(a: &[Layer], b: &[Layer], area: Rect, out: &mut Vec<Rect>) {
    let (a, b) = (drawn_in(a, area), drawn_in(b, area));
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    if a.len() == b.len() {
        for (x, y) in a.iter().zip(b) {
            if x != y {
                out.extend([x.bounds(), y.bounds()]);
            }
        }
    } else {
        let mut grown = None;
        a.iter().chain(b).for_each(|x| grow(&mut grown, x.bounds()));
        out.extend(grown);
    }
}

/// An item of a layer, for [`order_diff`].
enum Drawn<'a> {
    Quad(&'a QuadItem),
    Image(&'a ImageItem),
    Path(&'a crate::scene::PathItem),
    Text(&'a TextItem),
}

impl PartialEq for Drawn<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Drawn::Quad(x), Drawn::Quad(y)) => x == y,
            (Drawn::Image(x), Drawn::Image(y)) => same_image(x, y),
            (Drawn::Path(x), Drawn::Path(y)) => x == y,
            (Drawn::Text(x), Drawn::Text(y)) => x == y,
            _ => false,
        }
    }
}

impl Drawn<'_> {
    fn bounds(&self) -> Rect {
        match self {
            Drawn::Quad(q) => quad_bounds(q),
            Drawn::Image(i) => image_bounds(i),
            Drawn::Path(p) => path_bounds(p),
            Drawn::Text(t) => text_bounds(t),
        }
    }
}

/// `layers`' items that reach into `area`, in the order they're drawn.
fn drawn_in(layers: &[Layer], area: Rect) -> Vec<Drawn<'_>> {
    let reaches = |r: Rect| !r.intersect(&area).is_empty();
    let mut out = Vec::new();
    for l in layers {
        out.extend(l.quads.iter().filter(|q| reaches(quad_bounds(q))).map(Drawn::Quad));
        out.extend(l.images.iter().filter(|i| reaches(image_bounds(i))).map(Drawn::Image));
        out.extend(l.paths.iter().filter(|p| reaches(path_bounds(p))).map(Drawn::Path));
        out.extend(l.texts.iter().filter(|t| reaches(text_bounds(t))).map(Drawn::Text));
    }
    out
}

/// `l`'s items that reach into `area`, in their order: what draws there. (`l`'s
/// own coordinates; for a layer without a transform.)
pub(crate) fn within(l: &Layer, area: Rect) -> Layer {
    let reaches = |r: Rect| !r.intersect(&area).is_empty();
    Layer {
        quads: l.quads.iter().filter(|q| reaches(quad_bounds(q))).cloned().collect(),
        texts: l.texts.iter().filter(|t| reaches(text_bounds(t))).cloned().collect(),
        images: l.images.iter().filter(|i| reaches(image_bounds(i))).cloned().collect(),
        paths: l.paths.iter().filter(|p| reaches(path_bounds(p))).cloned().collect(),
        ..Layer {
            key: l.key,
            transform: l.transform,
            canvas: l.canvas.clone(),
            effect: l.effect,
            zooming: l.zooming,
            ..Layer::default()
        }
    }
}

/// `l`'s items that reach into any of `areas`, in their order. (`l`'s own
/// coordinates; for a layer without a transform.)
pub(crate) fn within_any(l: &Layer, areas: &[Rect]) -> Layer {
    let reaches = |r: Rect| areas.iter().any(|a| !r.intersect(a).is_empty());
    Layer {
        quads: l.quads.iter().filter(|q| reaches(quad_bounds(q))).cloned().collect(),
        texts: l.texts.iter().filter(|t| reaches(text_bounds(t))).cloned().collect(),
        images: l.images.iter().filter(|i| reaches(image_bounds(i))).cloned().collect(),
        paths: l.paths.iter().filter(|p| reaches(path_bounds(p))).cloned().collect(),
        ..Layer {
            key: l.key,
            transform: l.transform,
            canvas: l.canvas.clone(),
            effect: l.effect,
            zooming: l.zooming,
            ..Layer::default()
        }
    }
}

/// Images compare by what they show, without comparing their pixels: the blob names
/// them, and the pixels arrive once (loading counts as a change), or again bigger
/// (a different size).
pub(crate) fn same_image(a: &ImageItem, b: &ImageItem) -> bool {
    a.blob == b.blob
        && a.rect == b.rect
        && a.clip == b.clip
        && a.radius == b.radius
        && a.uv == b.uv
        && a.turn == b.turn
        && pixel_size(a) == pixel_size(b)
        && a.shared == b.shared
        && a.shader == b.shader
        && a.group == b.group
}

/// The size of an image's pixels, if it has them.
pub(crate) fn pixel_size(i: &ImageItem) -> Option<(u32, u32)> {
    i.pixels.as_ref().map(|p| (p.width, p.height))
}

fn grow(acc: &mut Option<Rect>, r: Rect) {
    if !r.is_empty() {
        *acc = Some(acc.map_or(r, |a| a.union(&r)));
    }
}

/// Everything `l` draws over, where it's drawn: moved by its effect, if any.
pub(crate) fn layer_bounds(l: &Layer) -> Option<Rect> {
    let bounds = items_bounds(l)?;
    let bounds = l.transform.map_or(bounds, |t| t.bounds(bounds).expand(MARGIN));
    Some(match l.effect {
        Some(e) => e.map(bounds).expand(MARGIN),
        None => bounds,
    })
}

fn items_bounds(l: &Layer) -> Option<Rect> {
    let mut acc = None;
    l.quads.iter().for_each(|q| grow(&mut acc, quad_bounds(q)));
    l.texts.iter().for_each(|t| grow(&mut acc, text_bounds(t)));
    l.images.iter().for_each(|i| grow(&mut acc, image_bounds(i)));
    l.paths.iter().for_each(|p| grow(&mut acc, path_bounds(p)));
    acc
}

pub(crate) fn path_bounds(p: &crate::scene::PathItem) -> Rect {
    p.rect.expand(MARGIN).intersect(&p.clip)
}

pub(crate) fn quad_bounds(q: &QuadItem) -> Rect {
    q.rect.expand(MARGIN).intersect(&q.clip)
}

/// Where a text run can draw: the renderer clips glyphs to this (see render.rs).
/// Empty if that's nowhere.
pub(crate) fn text_bounds(t: &TextItem) -> Rect {
    let area = if t.rect.w > 0.0 { t.rect } else { Rect { x: t.clip.x, w: t.clip.w, ..t.rect } };
    let reach = t.reach();
    let shown = area.expand(reach).intersect(&t.clip);
    // Clipped out of sight it draws nothing, so it has no room around it either.
    if shown.is_empty() { shown } else { shown.expand(MARGIN) }
}

pub(crate) fn image_bounds(i: &ImageItem) -> Rect {
    i.rect.expand(MARGIN).intersect(&i.clip)
}

/// Clip to the screen, merge overlapping rectangles, and keep at most `MAX_RECTS`
/// (merging the pair that adds least). `None` when it covers most of the screen.
pub(crate) fn simplify(rects: Vec<Rect>, screen: (f32, f32)) -> Option<Vec<Rect>> {
    let whole = Rect { x: 0.0, y: 0.0, w: screen.0, h: screen.1 };
    let mut rects: Vec<Rect> = rects.iter().map(|r| r.intersect(&whole)).filter(|r| !r.is_empty()).collect();
    // Merge any two that overlap, until none do.
    'again: loop {
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                if !rects[i].intersect(&rects[j]).is_empty() {
                    let u = rects[i].union(&rects[j]);
                    rects.swap_remove(j);
                    rects[i] = u;
                    continue 'again;
                }
            }
        }
        break;
    }
    while rects.len() > MAX_RECTS {
        let mut best = (0, 1, f32::INFINITY);
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let added = rects[i].union(&rects[j]).area() - rects[i].area() - rects[j].area();
                if added < best.2 {
                    best = (i, j, added);
                }
            }
        }
        let u = rects[best.0].union(&rects[best.1]);
        rects.swap_remove(best.1);
        rects[best.0] = u;
    }
    let area: f32 = rects.iter().map(Rect::area).sum();
    (area <= FULL_FRACTION * whole.area()).then_some(rects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Rgba;

    const SCREEN: (f32, f32) = (1000.0, 800.0);
    const GREY: Rgba = Rgba([200, 200, 200, 255]);

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn quad(r: Rect) -> QuadItem {
        QuadItem {
            rect: r,
            color: GREY,
            border_color: GREY,
            border_width: 0.0,
            radius: 6.0,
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
    /// A window: a layer with a body and a title bar at (x, y).
    fn window(id: NodeId, x: f32, y: f32) -> Layer {
        Layer {
            key: (id, 0),
            quads: vec![quad(rect(x, y, 100.0, 80.0)), quad(rect(x, y, 100.0, 20.0))],
            ..Layer::default()
        }
    }
    fn desktop() -> Layer {
        Layer { key: (1, 0), quads: vec![quad(rect(0.0, 0.0, 1000.0, 800.0))], ..Layer::default() }
    }
    fn list(layers: Vec<Layer>) -> DrawList {
        DrawList { layers, ..DrawList::default() }
    }
    fn tracker_after(first: &DrawList) -> DamageTracker {
        let mut t = DamageTracker::new(3);
        assert_eq!(t.next_frame(first, SCREEN), None, "the first frame is drawn whole");
        t.drew(0);
        t
    }

    #[test]
    fn moving_a_turned_group_damages_its_old_and_new_boxes() {
        use crate::transform::Affine;
        // A 100 by 20 bar turned a quarter about (150, 110): it stands 20 across
        // and 100 down. Then the same moved 200 right.
        let turned = |dx: f32| Layer {
            key: (10, 1),
            quads: vec![quad(rect(100.0, 100.0, 100.0, 20.0))],
            transform: Some(
                Affine::translate(-150.0, -110.0)
                    .then(&Affine::rotate(90.0))
                    .then(&Affine::translate(150.0 + dx, 110.0)),
            ),
            ..Layer::default()
        };
        let rects = diff(&list(vec![desktop(), turned(0.0)]), &list(vec![desktop(), turned(200.0)])).unwrap();
        let union = rects.iter().skip(1).fold(rects[0], |a, r| a.union(r));
        let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
        assert!(union.x > 130.0 && union.x < 140.0 && union.y > 50.0 && union.y < 60.0, "{rects:?}");
        assert!(area < 2.0 * 30.0 * 110.0, "only the two upright boxes: {rects:?}");
    }

    #[test]
    fn nothing_changed_means_nothing_to_draw() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let mut t = tracker_after(&a);
        assert_eq!(t.next_frame(&a.clone(), SCREEN), Some(Vec::new()));
    }

    #[test]
    fn a_moved_window_damages_where_it_was_and_where_it_is() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let b = list(vec![desktop(), window(10, 400.0, 300.0)]);
        let mut t = tracker_after(&a);
        let d = t.next_frame(&b, SCREEN).expect("partial");
        assert_eq!(d, vec![rect(48.0, 48.0, 104.0, 84.0), rect(398.0, 298.0, 104.0, 84.0)]);
    }

    #[test]
    fn a_small_move_merges_into_one_rectangle() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let b = list(vec![desktop(), window(10, 60.0, 55.0)]);
        let mut t = tracker_after(&a);
        assert_eq!(t.next_frame(&b, SCREEN), Some(vec![rect(48.0, 48.0, 114.0, 89.0)]));
    }

    #[test]
    fn only_the_changed_item_is_damaged() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let mut b = a.clone();
        b.layers[1].quads[1].color = Rgba([0, 0, 255, 255]); // the title bar turns blue
        let mut t = tracker_after(&a);
        assert_eq!(t.next_frame(&b, SCREEN), Some(vec![rect(48.0, 48.0, 104.0, 24.0)]));
    }

    /// Rows dropped and made out of sight move those in sight along in the layer, which
    /// draw as before; with as many made as dropped, too, when every item is another
    /// than the one that was in its place.
    #[test]
    fn items_clipped_out_of_sight_are_no_damage() {
        let view = rect(100.0, 100.0, 200.0, 300.0);
        // Rows `from` to `to`, 50 high, the one at 4 at the view's top.
        let rows = |from: i32, to: i32| {
            let quads = (from..to).map(|i| {
                let y = 100.0 + 50.0 * (i - 4) as f32;
                let color = Rgba([i as u8, 0, 0, 255]);
                QuadItem { clip: view, color, ..quad(rect(100.0, y, 200.0, 50.0)) }
            });
            list(vec![desktop(), Layer { key: (10, 0), quads: quads.collect(), ..Layer::default() }])
        };
        let shown = rows(2, 13);
        for (from, to, what) in [(3, 13, "dropped"), (2, 15, "made"), (3, 14, "one of each"), (0, 11, "two")]
        {
            let mut t = tracker_after(&shown);
            assert_eq!(t.next_frame(&rows(from, to), SCREEN), Some(vec![]), "{what}");
            assert_eq!(layers_diff(&shown, &rows(from, to), true), Some(vec![]), "{what}, compared closely");
        }
        // A row in sight changed as well: only it.
        let mut changed = rows(3, 14);
        changed.layers[1].quads[3].color = GREY;
        let mut t = tracker_after(&shown);
        assert_eq!(t.next_frame(&changed, SCREEN), Some(vec![rect(100.0, 198.0, 200.0, 54.0)]));
        // One in sight gone, and none made: where it was.
        let mut gone = rows(3, 14);
        gone.layers[1].quads.remove(3);
        let mut t = tracker_after(&shown);
        assert_eq!(t.next_frame(&gone, SCREEN), Some(vec![rect(100.0, 198.0, 200.0, 54.0)]));
    }

    #[test]
    fn changed_text_damages_its_box() {
        let text = |s: &str| TextItem {
            node: 7,
            slot: 0,
            text: s.into(),
            font: crate::style::Font { size: 13.0, ..crate::style::Font::default() },
            color: GREY,
            align: crate::scene::Align::Left,
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect: rect(300.0, 10.0, 200.0, 20.0),
            clip: Rect::INFINITE,
        };
        let mut a = list(vec![desktop()]);
        a.layers[0].texts.push(text("12:00"));
        let mut b = a.clone();
        b.layers[0].texts[0] = text("12:01");
        let mut t = tracker_after(&a);
        assert_eq!(t.next_frame(&b, SCREEN), Some(vec![rect(298.0, 8.0, 204.0, 24.0)]));
    }

    #[test]
    fn opening_closing_and_raising_windows() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0), window(20, 600.0, 400.0)]);
        // A window opens on top.
        let opened =
            list(vec![desktop(), window(10, 50.0, 50.0), window(20, 600.0, 400.0), window(30, 300.0, 300.0)]);
        let mut t = tracker_after(&a);
        assert_eq!(t.next_frame(&opened, SCREEN), Some(vec![rect(298.0, 298.0, 104.0, 84.0)]));
        // It closes again.
        assert_eq!(t.next_frame(&a, SCREEN), Some(vec![rect(298.0, 298.0, 104.0, 84.0)]));
        // Raising window 10 above 20 changes both places in the stacking order.
        let raised = list(vec![desktop(), window(20, 600.0, 400.0), window(10, 50.0, 50.0)]);
        let mut d = t.next_frame(&raised, SCREEN).expect("partial");
        d.sort_by(|p, q| p.x.total_cmp(&q.x));
        assert_eq!(d, vec![rect(48.0, 48.0, 104.0, 84.0), rect(598.0, 398.0, 104.0, 84.0)]);
    }

    #[test]
    fn large_changes_and_new_screens_redraw_everything() {
        let a = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let mut t = tracker_after(&a);
        // The desktop itself changing covers the whole screen.
        let mut b = a.clone();
        b.layers[0].quads[0].color = Rgba([0, 0, 0, 255]);
        assert_eq!(t.next_frame(&b, SCREEN), None);
        // A new screen size.
        assert_eq!(t.next_frame(&b, (1200.0, 800.0)), None);
    }

    #[test]
    fn layers_that_cannot_be_matched_redraw_everything() {
        let mut t = tracker_after(&list(vec![desktop(), window(10, 50.0, 50.0)]));
        let twins = list(vec![desktop(), window(10, 50.0, 50.0), window(10, 300.0, 50.0)]);
        assert_eq!(t.next_frame(&twins, SCREEN), None);
    }

    #[test]
    fn each_buffer_gets_everything_since_it_was_drawn() {
        let frames: Vec<DrawList> =
            (0..4).map(|i| list(vec![desktop(), window(10, 50.0 + 200.0 * i as f32, 50.0)])).collect();
        let mut t = DamageTracker::new(3);
        // Frame 1 is whole, into buffer 0.
        assert_eq!(t.next_frame(&frames[0], SCREEN), None);
        assert_eq!(t.region_for(0, SCREEN), None);
        t.drew(0);
        // Frame 2 into buffer 1, never drawn: whole.
        t.next_frame(&frames[1], SCREEN).expect("partial");
        assert_eq!(t.region_for(1, SCREEN), None);
        t.drew(1);
        // Frame 3 into buffer 2: whole too. Frame 4 back into buffer 0, which holds
        // frame 1: the window's places in frames 1 to 4.
        t.next_frame(&frames[2], SCREEN).expect("partial");
        t.drew(2);
        t.next_frame(&frames[3], SCREEN).expect("partial");
        let region = t.region_for(0, SCREEN).expect("partial");
        for x in [50.0, 250.0, 450.0, 650.0] {
            assert!(
                region.iter().any(|r| r.contains(x + 50.0, 90.0)),
                "window at {x} not redrawn: {region:?}"
            );
        }
        assert!(region.len() <= MAX_RECTS);
        // The newest buffer only needs frame 4's damage.
        let newest = t.region_for(2, SCREEN).expect("partial");
        assert!(
            newest.iter().any(|r| r.contains(700.0, 90.0)) && !newest.iter().any(|r| r.contains(100.0, 90.0))
        );
    }

    #[test]
    fn after_invalidating_the_same_frame_is_drawn_whole_in_every_buffer() {
        let frame = list(vec![desktop(), window(10, 50.0, 50.0)]);
        let mut t = DamageTracker::new(3);
        for buffer in 0..3 {
            t.next_frame(&frame, SCREEN);
            t.drew(buffer);
        }
        // Unchanged, the frame would be skipped.
        assert_eq!(t.next_frame(&frame, SCREEN), Some(vec![]));
        t.invalidate();
        assert_eq!(t.next_frame(&frame, SCREEN), None, "not skipped: whole");
        for buffer in 0..3 {
            assert_eq!(t.region_for(buffer, SCREEN), None, "buffer {buffer} whole");
        }
        t.drew(0);
        // Buffer 0 is now up to date; the others are still due a whole frame.
        assert_eq!(t.next_frame(&frame, SCREEN), Some(vec![]));
        assert_eq!(t.region_for(1, SCREEN), None);
    }

    #[test]
    fn a_buffer_older_than_the_history_is_redrawn_whole() {
        let mut t = tracker_after(&list(vec![desktop(), window(10, 0.0, 50.0)]));
        for i in 1..=HISTORY + 1 {
            t.next_frame(&list(vec![desktop(), window(10, i as f32 * 10.0, 50.0)]), SCREEN);
            t.drew(1);
        }
        assert_eq!(t.region_for(0, SCREEN), None);
        assert!(t.region_for(1, SCREEN).is_some());
    }

    /// The same items split into layers differently draw the same; an item
    /// changed is drawn again where it was and is; one added or removed, what
    /// lies between the common start and end.
    #[test]
    fn order_diff_compares_items_in_the_order_they_are_drawn() {
        let items: Vec<QuadItem> = (0..6).map(|i| quad(rect(i as f32 * 50.0, 0.0, 40.0, 40.0))).collect();
        let layer = |q: &[QuadItem]| Layer { quads: q.to_vec(), ..Layer::default() };
        let area = rect(-1e5, -1e5, 2e5, 2e5);
        let one = [layer(&items)];
        let split = [layer(&items[..2]), layer(&items[2..])];
        let mut out = Vec::new();
        order_diff(&one, &split, area, &mut out);
        assert!(out.is_empty(), "{out:?}");

        let mut changed = items.clone();
        changed[3].color = Rgba([255, 0, 0, 255]);
        order_diff(&one, &[layer(&changed)], area, &mut out);
        assert_eq!(out, vec![quad_bounds(&items[3]); 2]);

        // Outside `area`, nothing.
        out.clear();
        order_diff(&one, &[layer(&changed)], rect(0.0, 0.0, 60.0, 40.0), &mut out);
        assert!(out.is_empty(), "{out:?}");

        let mut fewer = items.clone();
        fewer.remove(2);
        order_diff(&one, &[layer(&fewer)], area, &mut out);
        assert_eq!(out, vec![quad_bounds(&items[2])], "the common start and end left out");
    }

    /// What changes under a plane isn't damage until the plane goes or moves; then
    /// all it uncovers is, in every buffer drawn while it was there.
    #[test]
    fn whats_under_a_plane_is_damage_once_uncovered() {
        let mut t = DamageTracker::new(1);
        let at = |x: f32| list(vec![desktop(), window(10, x, 50.0)]);
        let cover = rect(0.0, 0.0, 300.0, 300.0);
        t.next_frame(&at(10.0), SCREEN);
        t.drew(0);
        // Moved wholly under it: nothing to draw.
        assert_eq!(t.next_frame_under(&at(20.0), SCREEN, Some(cover)), Some(vec![]));
        // Reaching out of it: only what's outside.
        let out = t.next_frame_under(&at(250.0), SCREEN, Some(cover)).expect("part of it");
        assert!(!out.is_empty() && out.iter().all(|r| r.intersect(&cover).is_empty()), "{out:?}");
        t.drew(0);
        // Nothing changed but the plane: what it covered is drawn.
        let same = t.next_frame_under(&at(250.0), SCREEN, None);
        assert_eq!(same, Some(vec![cover]));
        assert_eq!(t.region_for(0, SCREEN), Some(vec![cover]));
    }

    #[test]
    fn simplify_keeps_at_most_four_rectangles() {
        let many: Vec<Rect> = (0..10).map(|i| rect(i as f32 * 90.0, 0.0, 20.0, 20.0)).collect();
        let r = simplify(many, SCREEN).expect("small");
        assert!(r.len() <= MAX_RECTS, "{r:?}");
        for i in 0..10 {
            assert!(r.iter().any(|x| x.contains(i as f32 * 90.0 + 10.0, 10.0)));
        }
    }

    #[test]
    fn an_animating_window_damages_where_it_is_drawn_and_its_ghost_where_it_was() {
        use crate::scene::Effect;
        let frame = rect(100.0, 100.0, 200.0, 100.0);
        let fx = |opacity: f32, to: Rect| Some(Effect { opacity, from: frame, to, warp: None });
        let with = |effect| Layer { effect, ..window(5, 100.0, 100.0) };
        let small = rect(150.0, 125.0, 100.0, 50.0);
        let a = list(vec![desktop(), with(fx(0.5, small))]);
        let b = list(vec![desktop(), with(fx(0.6, frame))]);
        // The effect changed: both where it was drawn and where it is now.
        let rects = diff(&a, &b).unwrap();
        let all = rects.iter().fold(rects[0], |acc, r| acc.union(r));
        assert!(all.contains(101.0, 101.0) && all.contains(199.0, 179.0), "{rects:?}");
        // Unchanged: nothing.
        assert!(diff(&b, &b).unwrap().is_empty());
        // The ghost goes when its animation ends: where it was last drawn.
        let gone = list(vec![desktop()]);
        let rects = diff(&a, &gone).unwrap();
        assert_eq!(rects.len(), 1);
        assert!(rects[0].contains(151.0, 126.0) && !rects[0].contains(120.0, 110.0), "{rects:?}");
    }

    /// The desktop under a window at (300, 200), its gradient `colour` of the way
    /// along, as an animated background draws it: where it shows is the four strips
    /// around the window.
    fn animated(colour: u8, particles: Option<f32>) -> DrawList {
        let mut d = desktop();
        d.quads[0].color = Rgba([colour, 0, 0, 255]);
        DrawList {
            layers: vec![d, window(5, 300.0, 200.0)],
            particles: particles.map(|time| crate::background::Particles { time, per_megapixel: 100.0 }),
            backdrop_damage: Some(vec![
                rect(0.0, 0.0, 1000.0, 200.0),
                rect(0.0, 280.0, 1000.0, 520.0),
                rect(0.0, 200.0, 300.0, 80.0),
                rect(400.0, 200.0, 600.0, 80.0),
            ]),
        }
    }

    #[test]
    fn an_animated_desktop_damages_only_where_it_shows() {
        let damage = diff(&animated(10, None), &animated(11, None)).unwrap();
        assert_eq!(damage, animated(11, None).backdrop_damage.unwrap());
        // Not the window's body.
        assert!(damage.iter().all(|r| r.intersect(&rect(301.0, 201.0, 98.0, 78.0)).is_empty()), "{damage:?}");
    }

    #[test]
    fn snow_moving_damages_only_where_the_desktop_shows() {
        let damage = diff(&animated(10, Some(1.0)), &animated(10, Some(1.1))).unwrap();
        assert_eq!(damage, animated(10, None).backdrop_damage.unwrap());
        assert_eq!(diff(&animated(10, Some(1.0)), &animated(10, Some(1.0))).unwrap(), vec![]);
    }

    #[test]
    fn a_window_moving_over_an_animated_desktop_damages_as_ever() {
        let before = animated(10, None);
        let mut after = animated(10, None);
        after.layers[1] = window(5, 320.0, 200.0);
        let damage = diff(&before, &after).unwrap();
        assert!(damage.iter().any(|r| r.x <= 300.0 && r.x + r.w >= 400.0), "where it was: {damage:?}");
        assert!(damage.iter().any(|r| r.x <= 320.0 && r.x + r.w >= 420.0), "and is: {damage:?}");
    }

    #[test]
    fn without_backdrop_damage_the_desktop_changing_damages_all_of_it() {
        let (mut a, mut b) = (animated(10, None), animated(11, None));
        (a.backdrop_damage, b.backdrop_damage) = (None, None);
        let whole = quad_bounds(&quad(rect(0.0, 0.0, 1000.0, 800.0)));
        assert_eq!(diff(&a, &b).unwrap(), vec![whole, whole]);
    }
}
