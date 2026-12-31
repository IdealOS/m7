//! A scroll view on a display plane (#1240; docs/canvas-on-a-plane.md): scrolling
//! moves the plane, and the GPU draws only the strip that comes into view.
//!
//! On the Pi 4 the GPU is limited by fill, so scrolling a window that fills a
//! 3440x1440 screen, drawn whole each step, ran at 30 fps, and copying what's
//! already drawn costs as much as drawing it. So the scroll view or list scrolled
//! last goes on the plane a big canvas would ([`crate::canvas_plane`]): what
//! scrolls in it is drawn into a buffer taller than the view (a *picture*), and
//! scrolling moves the part of it the plane shows.
//!
//! Apps do nothing for it, and the frame's own draw list stays as it was: the
//! scroll view is drawn there as before, and once more, apart, for the picture
//! ([`ScrollPart`], on the window's last layer). What's under the plane isn't seen,
//! so it isn't drawn again while the plane is over it, and is once it goes
//! ([`crate::damage::DamageTracker::next_frame_under`]). A frame the plane can't
//! show is so drawn as it always was.
//!
//! The scrollbar's column, a table's header, and the window's border and rounded
//! corners stay in the frame, round the plane. The view has to be over a plain
//! opaque fill, which the picture is cleared to, with nothing over it.

use std::sync::Arc;

use rustc_hash::FxHashMap as HashMap;

use protocol::NodeId;

use crate::canvas_plane::Lift;
use crate::damage::layer_bounds;
use crate::scene::{DrawList, Layer, Node, Rect, Rgba, Scene, num};
use crate::style::Style;
use crate::transform::Affine;
use crate::under::under;

/// The smallest view worth a plane, logical px of area: about 2 ms of a Pi 4's GPU
/// time to draw at 3440x1440. Smaller ones are quick enough drawn whole.
const MIN_AREA: f32 = 200_000.0;
/// How far past what's shown the picture's items are gathered: past what's drawn
/// of it ([`crate::canvas_plane::AHEAD`]), so an item is in the list before any
/// of it is drawn.
const MARGIN: f32 = crate::canvas::CULL_MARGIN;

/// A scroll view as a plane can show it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollPart {
    /// The scroll view or list.
    pub node: NodeId,
    /// What of it the plane shows, on screen: logical px, on whole ones.
    pub inner: Rect,
    /// Where its content's top left corner is on screen.
    pub corner: (f32, f32),
    /// The opaque colour under it.
    pub fill: Rgba,
    /// How tall all of its content is.
    pub height: f32,
    /// What scrolls, from the content's corner, a little past what's shown.
    /// Scrolling changes nothing in it but what's at its ends.
    pub picture: Arc<Vec<Layer>>,
}

impl ScrollPart {
    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        self.inner = Rect { x: self.inner.x + dx, y: self.inner.y + dy, ..self.inner };
        self.corner = (self.corner.0 + dx, self.corner.1 + dy);
    }
}

impl Scene {
    /// Scroll view or list `id`, drawn at `rect` within `clip` over `before`, as a
    /// plane can show it, or why it can't. And what's in it as the frame draws it
    /// (all but what a list draws of its rows itself), so it needn't be drawn twice.
    pub(crate) fn scroll_part<'a>(
        &self,
        id: NodeId,
        node: &Node,
        rect: Rect,
        clip: Rect,
        styles: &HashMap<NodeId, Style>,
        before: impl Iterator<Item = &'a Layer>,
    ) -> Result<(ScrollPart, Vec<Layer>), &'static str> {
        let p = &node.props;
        let m = self.table_metrics(id);
        let (body, height) = crate::draw::scroll_geometry(rect, p, m);
        // The scrollbars stay in the frame.
        let mut shown = body;
        if crate::draw::scroll_thumb(rect, p, m).is_none() {
            return Err("it doesn't scroll");
        }
        shown.w -= m.zone();
        if crate::table::x_thumb(rect, p, m).is_some() {
            shown.h -= m.zone();
        }
        let shown = shown.intersect(&clip);
        if shown.area() < MIN_AREA {
            return Err("too small to be worth it");
        }
        // Its own background, without what it draws of its content.
        let style = styles.get(&id).ok_or("it has no style")?;
        let mut bare = Node { children: Vec::new(), props: p.clone(), ..*node };
        for k in ["count", "columns", "striped", "_content", "content_width"] {
            bare.props.remove(k);
        }
        let mut own = Layer::default();
        crate::draw::draw(id, &bare, rect, clip, style, None, &mut own);
        let mut below: Vec<&Layer> = before.collect();
        below.push(&own);
        let (fill, inner) =
            under(below.into_iter(), shown, 1.0, true).ok_or("no plain opaque fill under it")?;
        if inner.area() < MIN_AREA {
            return Err("too little of it is over a plain fill");
        }
        let (scrolled_x, width) = match node.kind {
            protocol::scene::NodeKind::Vlist => {
                (crate::table::scroll_x(p, rect), crate::table::content_width(p, rect.w))
            }
            _ => (0.0, rect.w),
        };
        let corner = (body.x - scrolled_x, body.y - num(p, "_scroll", 0.0));
        // What's gathered, on whole px, so clips at its edges are told exactly.
        let view = body.intersect(&clip);
        let seen = Rect { x: view.x - corner.0, y: view.y - corner.1, ..view }.expand(MARGIN);
        let (x, y) = (seen.x.floor(), seen.y.floor());
        let wide = Rect { x, y, w: (seen.x + seen.w).ceil() - x, h: (seen.y + seen.h).ceil() - y };
        let (rows, mut layers) = self.scroll_layers(id, width, wide, styles).ok_or("a dialog is in it")?;
        if !layers.iter().all(keepable) {
            return Err("what's in it has effects, live pictures or a canvas");
        }
        // The frame shows the same, moved, and clipped to the view: made from this,
        // as drawing it all once more took as long as the rest of the draw list.
        let frame = layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut l = l.clone();
                if i == 0 {
                    // The list draws these itself, in the frame.
                    l.drop_first(rows);
                }
                let mut l = l.shifted(corner.0, corner.1);
                clip_to(&mut l, view);
                l
            })
            .collect();
        layers.retain(|l| l.items() > 0);
        layers.iter_mut().for_each(|l| open_clips(l, wide));
        Ok((ScrollPart { node: id, inner, corner, fill, height, picture: Arc::new(layers) }, frame))
    }
}

/// Plain items, drawn in place: what a picture can hold.
fn keepable(l: &Layer) -> bool {
    l.transform.is_none()
        && l.effect.is_none()
        && l.canvas.is_none()
        && l.images.iter().all(|i| i.shader.is_none() && i.shared.is_none() && i.group.is_none())
}

/// Clip `l`'s items to `view`, and drop those out of it.
fn clip_to(l: &mut Layer, view: Rect) {
    fn keep(rect: Rect, clip: &mut Rect, view: Rect) -> bool {
        *clip = clip.intersect(&view);
        // Room for what's drawn just outside its own rect.
        !rect.expand(2.0).intersect(clip).is_empty()
    }
    l.quads.retain_mut(|q| keep(q.rect, &mut q.clip, view));
    l.texts.retain_mut(|t| keep(t.rect, &mut t.clip, view));
    l.images.retain_mut(|i| keep(i.rect, &mut i.clip, view));
    l.paths.retain_mut(|p| keep(p.rect, &mut p.clip, view));
}

/// Clips cut off at `wide`'s edges, moved out of the way there: `wide` moves as
/// the view scrolls, and an item must compare the same when it does. The
/// picture's own edges clip it instead.
fn open_clips(l: &mut Layer, wide: Rect) {
    let all = Rect::INFINITE;
    let open = |c: &mut Rect| {
        let at = |a: f32, b: f32| (a - b).abs() < 0.01;
        let (mut x0, mut y0, mut x1, mut y1) = (c.x, c.y, c.x + c.w, c.y + c.h);
        if at(x0, wide.x) {
            x0 = all.x;
        }
        if at(y0, wide.y) {
            y0 = all.y;
        }
        if at(x1, wide.x + wide.w) {
            x1 = all.x + all.w;
        }
        if at(y1, wide.y + wide.h) {
            y1 = all.y + all.h;
        }
        *c = Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
    };
    l.quads.iter_mut().for_each(|q| open(&mut q.clip));
    l.texts.iter_mut().for_each(|t| open(&mut t.clip));
    l.images.iter_mut().for_each(|i| open(&mut i.clip));
    l.paths.iter_mut().for_each(|p| open(&mut p.clip));
}

/// Whether `l` draws anything within `inner`. A quad with its edges on whole
/// pixels ends at them, so one beside `inner` (a bar under a list) isn't over it.
pub(crate) fn paints_over(l: &Layer, inner: Rect) -> bool {
    let over = |r: Rect| {
        let r = r.intersect(&inner);
        r.w > 0.0 && r.h > 0.0
    };
    if l.effect.is_some() || l.transform.is_some() {
        return layer_bounds(l).into_iter().any(over);
    }
    let whole = |r: &Rect| [r.x, r.y, r.x + r.w, r.y + r.h].iter().all(|v| (v - v.round()).abs() < 1e-3);
    let quad = |q: &crate::scene::QuadItem| {
        let r = if whole(&q.rect) { q.rect } else { q.rect.expand(1.0) };
        over(r.intersect(&q.clip))
    };
    l.quads.iter().any(quad)
        || l.texts.iter().any(|t| over(t.rect.intersect(&t.clip)))
        || l.images.iter().any(|i| over(i.rect.intersect(&i.clip)))
        || l.paths.iter().any(|p| over(p.rect.intersect(&p.clip)))
}

/// The scroll view scrolled last, `node`, as `list` has it for a plane to show, or
/// why the GPU draws it (`None`: it isn't on screen). `list` needs no change: the
/// plane covers what it draws there.
pub fn lift(list: &DrawList, node: NodeId) -> Result<Lift, Option<&'static str>> {
    let (at, part) = list
        .layers
        .iter()
        .enumerate()
        .find_map(|(i, l)| l.scroll.as_ref().filter(|s| s.node == node).map(|s| (i, s)))
        .ok_or(None)?;
    if list.particles.is_some() {
        return Err(Some("snow falls over windows"));
    }
    let window = list.layers[at].key.0;
    if list.layers.iter().any(|l| l.key.0 == window && l.effect.is_some()) {
        return Err(Some("its window is animating"));
    }
    if list.layers[at + 1..].iter().any(|l| paints_over(l, part.inner)) {
        return Err(Some("something is drawn over it"));
    }
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    if ![part.inner.x, part.inner.y].into_iter().all(whole) {
        return Err(Some("its window is between pixels"));
    }
    let view = Affine::translate(part.corner.0, part.corner.1);
    Ok(Lift::whole(node, part.picture.to_vec(), view, part.inner, part.fill, part.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn quad(rect: Rect, clip: Rect) -> crate::scene::QuadItem {
        crate::scene::QuadItem {
            rect,
            color: Rgba::BLACK,
            border_color: Rgba::TRANSPARENT,
            border_width: 0.0,
            radius: 0.0,
            clip,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }

    /// A bar beside the view, edge to edge, isn't over it; one a pixel in is.
    #[test]
    fn what_ends_at_the_views_edge_isnt_over_it() {
        let inner = rect(10.0, 10.0, 100.0, 100.0);
        let bar = |y: f32| Layer {
            quads: vec![quad(rect(0.0, y, 200.0, 20.0), Rect::INFINITE)],
            ..Layer::default()
        };
        assert!(!paints_over(&bar(110.0), inner));
        assert!(paints_over(&bar(109.0), inner));
        assert!(paints_over(&bar(110.5), inner), "between pixels, it's soft at the edge");
    }

    /// A row half in view has the same clip wherever the view's edge cuts it.
    #[test]
    fn clips_cut_at_the_edges_open_and_others_stay() {
        let row = rect(0.0, 90.0, 100.0, 20.0);
        let cut = |wide: Rect| {
            let mut l = Layer { quads: vec![quad(row, row.intersect(&wide))], ..Layer::default() };
            open_clips(&mut l, wide);
            l.quads[0].clip
        };
        let (a, b) = (cut(rect(-10.0, 0.0, 200.0, 100.0)), cut(rect(-10.0, 0.0, 200.0, 104.0)));
        assert_eq!(a, b, "cut at the bottom");
        assert_eq!((a.x, a.y, a.w), (0.0, 90.0, 100.0), "its own edges stay");
        assert_eq!(cut(rect(-10.0, 0.0, 200.0, 300.0)), row, "wholly in view");
    }
}
