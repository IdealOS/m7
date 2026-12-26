//! The `magnifier` node ([`protocol::NodeKind::Magnifier`]): what's under it on the
//! screen, enlarged with hard-edged pixels.
//!
//! Nothing is read back from the screen. A frame is a list of what to draw, so what
//! a lens shows is the part of the list below its window, drawn again into a small
//! texture at the screen's own pixels, and that texture put over the node with each
//! texel `zoom` pixels a side. It's a [`Group`] of its own kind ([`Lens`]), so its
//! texture is kept while nothing under it changes, and a change under it is damage
//! where the lens is, as for any group.
//!
//! The middle of the node shows what's right under its middle. The app holding the
//! node never sees the pixels.
//!
//! Not shown in it: the pointer (it isn't in the list), and snow falling on the
//! desktop. A window animating is shown where it will be when it's done.

use std::sync::Arc;

use crate::groups::{Blend, Group, Lens};
use crate::render::{layer_bounds, text_bounds};
use crate::scene::{DrawList, ImageItem, Layer, Rect};

/// How much a lens can enlarge.
pub const ZOOM: std::ops::RangeInclusive<u32> = 1..=32;
/// How much it does without a `zoom`.
pub const DEFAULT_ZOOM: u32 = 8;

/// The item a magnifier node draws, before [`fill`] says what's under it.
pub fn item(node: protocol::NodeId, zoom: f32, rect: Rect, clip: Rect) -> ImageItem {
    let zoom = (zoom.round() as u32).clamp(*ZOOM.start(), *ZOOM.end());
    let group = Group {
        layers: Vec::new(),
        clip: None,
        mask: None,
        opacity: 1.0,
        blend: Blend::Normal,
        lens: Some(Lens { zoom, size: (0, 0) }),
    };
    ImageItem {
        node,
        blob: format!("lens:{node}"),
        pixels: None,
        shared: None,
        rect,
        clip,
        radius: 0.0,
        uv: Rect::UNIT,
        turn: 0,
        shader: None,
        group: Some(Arc::new(group)),
    }
}

/// Whether anything in `l` is a lens: it changes as it moves, so it can't be drawn
/// once and moved about on a display plane.
pub fn has_lens(l: &Layer) -> bool {
    l.images.iter().any(|i| i.group.as_ref().is_some_and(|g| g.lens.is_some()))
}

/// Give each lens in `list` what's under its window, for a display of `scale`
/// physical pixels to a logical one. Bottom to top, so a lens over another
/// magnifies what that one shows.
pub fn fill(list: &mut DrawList, scale: f32) {
    for at in 0..list.layers.len() {
        if !has_lens(&list.layers[at]) {
            continue;
        }
        let window = list.layers[at].key.0;
        let below = list.layers.iter().position(|l| l.key.0 == window).unwrap_or(at);
        let mut images = std::mem::take(&mut list.layers[at].images);
        for i in &mut images {
            let Some(lens) = i.group.as_ref().and_then(|g| g.lens) else { continue };
            let (from, size, to) = place(i.rect, lens.zoom, scale);
            let group = Arc::make_mut(i.group.as_mut().expect("a lens"));
            group.layers = list.layers[..below].iter().filter_map(|l| part(l, from)).collect();
            group.lens = Some(Lens { size, ..lens });
            i.clip = i.clip.intersect(&i.rect);
            i.rect = to;
        }
        list.layers[at].images = images;
    }
}

/// For a lens over `node`: the part of the screen it shows (logical pixels, on whole
/// physical ones), that part's size in physical pixels, and where that goes, enlarged.
/// It covers the node, and the point in the node's middle stays where it is.
fn place(node: Rect, zoom: u32, scale: f32) -> (Rect, (u32, u32), Rect) {
    let z = zoom as f32;
    // One way across: where it starts, how many pixels, and where they go.
    let along = |start: f32, len: f32| {
        let (start, len) = ((start * scale).round(), (len * scale).round().max(1.0));
        let middle = (start + len / 2.0).floor();
        let first = (middle - len / (2.0 * z)).floor();
        let to = middle - (middle - first) * z;
        let count = ((start + len - to) / z).ceil().max(1.0);
        (first, count, to)
    };
    let (x, w, to_x) = along(node.x, node.w);
    let (y, h, to_y) = along(node.y, node.h);
    (
        Rect { x: x / scale, y: y / scale, w: w / scale, h: h / scale },
        (w as u32, h as u32),
        Rect { x: to_x / scale, y: to_y / scale, w: w * z / scale, h: h * z / scale },
    )
}

/// What of layer `l` shows in `area`, from the area's corner; `None` for nothing.
fn part(l: &Layer, area: Rect) -> Option<Layer> {
    // Not on the screen yet, or any more.
    if l.effect.is_some_and(|e| e.opacity <= 0.0) {
        return None;
    }
    let shows = |r: Rect| !r.is_empty() && !r.intersect(&area).is_empty();
    if !layer_bounds(l).is_some_and(shows) {
        return None;
    }
    let mut out = Layer { key: l.key, transform: l.transform, zooming: l.zooming, ..Layer::default() };
    // Inside a transform, items aren't where they show: all of them.
    let all = l.transform.is_some();
    let near = |r: Rect, clip: &Rect| all || shows(r.expand(2.0).intersect(clip));
    out.quads.extend(l.quads.iter().filter(|q| near(q.rect, &q.clip)).cloned());
    out.texts.extend(l.texts.iter().filter(|t| all || shows(text_bounds(t).expand(2.0))).cloned());
    out.images.extend(l.images.iter().filter(|i| near(i.rect, &i.clip)).cloned());
    out.paths.extend(l.paths.iter().filter(|p| near(p.rect, &p.clip)).cloned());
    let empty = out.quads.is_empty() && out.texts.is_empty() && out.images.is_empty() && out.paths.is_empty();
    (!empty).then(|| out.shifted(-area.x, -area.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lens_covers_its_node_with_whole_pixels_about_its_middle() {
        for scale in [1.0, 2.0] {
            for zoom in [1, 2, 3, 8, 32] {
                for x in [0.0, 10.0, 11.0, 333.0] {
                    let node = Rect { x, y: 40.0, w: 201.0, h: 120.0 };
                    let (from, size, to) = place(node, zoom, scale);
                    let whole = |v: f32| ((v * scale) - (v * scale).round()).abs() < 1e-2;
                    assert!(whole(from.x) && whole(from.y) && whole(to.x) && whole(to.y));
                    assert!(
                        to.x <= node.x + 1e-3 && to.x + to.w >= node.x + node.w - 1e-3,
                        "{node:?} {to:?}"
                    );
                    assert!(
                        to.y <= node.y + 1e-3 && to.y + to.h >= node.y + node.h - 1e-3,
                        "{node:?} {to:?}"
                    );
                    assert!((to.w * scale - (size.0 * zoom) as f32).abs() < 1e-2);
                    // The middle's own pixel is where it was.
                    let middle = ((node.x * scale).round() + (node.w * scale).round() / 2.0).floor() / scale;
                    let shown = to.x + (middle - from.x) * zoom as f32;
                    assert!((shown - middle).abs() < 1e-2, "{shown} {middle}");
                }
            }
        }
    }
}
