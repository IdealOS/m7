//! What a plane's picture can be cleared to: the plain opaque fill drawn under
//! a canvas or a scroll view, worked out from the draw list alone.

use crate::scene::{Layer, Rect, Rgba};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::Affine;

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
}
