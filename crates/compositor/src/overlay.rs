//! Video on a display plane: while nothing covers a video surface, its frame goes
//! to an overlay plane above the desktop, scanned out and scaled by the display
//! hardware, and the GPU draws nothing for it (#229).
//!
//! [`take`] looks through a frame's draw list for a video frame (a surface's, in
//! [`crate::surface::SharedFormat::Nv12`] or `Columns`) that is drawn square, whole, unmoved and
//! with nothing over it, and takes it out of the list: the backend shows it on the
//! plane instead. Anything drawn over it (a later layer, a menu, a shadow, text in
//! its own layer) leaves it in the list, so the GPU draws it as before, in the same
//! frame. What lies under the plane doesn't matter: an NV12 frame is opaque.
//!
//! In full screen, with only black round it, it stays there under a player's controls too:
//! [`take_under`].
//!
//! One video at a time, the first one found: the display has planes to spare, but
//! the Pi's memory bandwidth for scanning out more is another question.
//!
//! A window on a plane (#167): [`take_window`] lifts out the window being dragged,
//! or one opening or closing, while nothing is drawn over it. The backend draws it
//! once into a buffer the display can scan out, and moves, scales and fades the plane
//! instead of compositing it on the GPU every frame; the desktop under it is drawn
//! without it, and only when that changes. It's on by default; `--overlay-windows
//! off` turns it off. Windows minimizing, restoring and zooming stay on the GPU
//! (#380, see [`crate::winanim`]).

use std::collections::HashMap;
use std::sync::Arc;

use protocol::NodeId;

use crate::image::Image;

use crate::scene::{DrawList, ImageItem, Layer, QuadItem, Rect};
use crate::surface::SharedBuffer;

/// What a plane shows: a frame, whose id no other has.
#[derive(Debug, Clone)]
pub enum Frame {
    /// A video's, in the decoder's own buffer.
    Video(Arc<SharedBuffer>),
    /// One an app drew, which the backend copies into a buffer of the display's.
    Drawn { id: u64, image: Arc<Image> },
}

impl Frame {
    pub fn id(&self) -> u64 {
        match self {
            Frame::Video(b) => b.id,
            Frame::Drawn { id, .. } => *id,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Frame::Video(b) => (b.width, b.height),
            Frame::Drawn { image, .. } => (image.width, image.height),
        }
    }
}

/// Frames compare by which frame, not by what's in them.
impl PartialEq for Frame {
    fn eq(&self, other: &Frame) -> bool {
        self.id() == other.id()
    }
}

/// A video frame, or an app's, to show on the plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub frame: Frame,
    /// Where on screen, in frame pixels: x, y, width, height.
    pub dest: (i32, i32, u32, u32),
    /// The part of the frame shown, in its pixels: x, y, width, height.
    pub src: (u32, u32, u32, u32),
}

/// Take the first video frame nothing covers out of `list`, to show on a plane:
/// where it goes on a `screen` of frame pixels, `scale` of them to a logical one.
/// `fits` says whether the plane can show a frame placed so (the display's scaler
/// has limits). `None` (and `list` untouched) if every video is covered or doesn't
/// fit, or there is none.
///
/// `drawn` are the surface nodes whose apps are drawing an animation, with the id of
/// the frame each shows: those are taken like video.
pub fn take(
    list: &mut DrawList,
    scale: f32,
    screen: (u32, u32),
    drawn: &HashMap<NodeId, u64>,
    mut fits: impl FnMut(&Placement) -> bool,
) -> Option<Placement> {
    let (l, i, placement) = list.layers.iter().enumerate().find_map(|(l, layer)| {
        layer.images.iter().enumerate().find_map(|(i, item)| {
            let placement = placement(layer, item, scale, screen, drawn)?;
            (!covered(list, l, i, item.rect) && fits(&placement)).then_some((l, i, placement))
        })
    })?;
    list.layers[l].images.remove(i);
    Some(placement)
}

/// Whether all `list` draws on a `screen` of logical pixels, besides video frames, is
/// black: with a video on its plane, the display then needs nothing else to show, as
/// it shows black where there's no plane.
pub fn only_black(list: &DrawList, screen: (f32, f32)) -> bool {
    let screen = Rect { x: 0.0, y: 0.0, w: screen.0, h: screen.1 };
    let black = list.layers.iter().fold(None, |black, l| black_after(black, l, &l.images, true, screen));
    black.is_some_and(|b| !snow_shows(list, b))
}

/// Whether falling snow shows over `black`, a rect of `list`'s that hides what's under
/// it: snow is over the desktop's own first rect and under all else.
fn snow_shows(list: &DrawList, black: &QuadItem) -> bool {
    let first = list.layers.first().and_then(|l| l.quads.first());
    list.particles.is_some() && first.is_some_and(|q| std::ptr::eq(q, black))
}

/// Whether `q` draws nothing.
fn is_clear(q: &QuadItem) -> bool {
    q.gradient.is_none()
        && q.border_gradient.is_none()
        && q.inset.is_none()
        && q.color.0[3] == 0
        && (q.border_width <= 0.0 || q.border_color.0[3] == 0)
}

/// The rect that makes all of `screen` black, video frames aside, once `layer` is drawn
/// over what `black` says that of: its rects, `images`, and, if `rest`, its paths and
/// text. `None` if something else shows.
fn black_after<'a>(
    mut black: Option<&'a QuadItem>,
    layer: &'a Layer,
    images: &[ImageItem],
    rest: bool,
    screen: Rect,
) -> Option<&'a QuadItem> {
    let moved = layer.effect.is_some() || layer.transform.is_some();
    let seen = |r: Rect, clip: Rect| moved || !r.intersect(&clip).intersect(&screen).is_empty();
    for q in layer.quads.iter().filter(|q| seen(q.rect, q.clip)) {
        let plain = !moved && q.gradient.is_none() && q.border_gradient.is_none() && q.inset.is_none();
        if plain && is_clear(q) {
            continue;
        }
        let square = q.radius <= 0.0 && q.corners.is_none() && q.border_width <= 0.0 && q.blur <= 0.0;
        if !(plain && square && q.color.0 == [0, 0, 0, 255]) {
            black = None;
        } else if q.rect.intersect(&q.clip).intersect(&screen) == screen {
            black = Some(q);
        }
    }
    let is_video = |i: &ImageItem| i.shared.as_ref().is_some_and(|b| b.format.colour().is_some());
    let shows = images.iter().any(|i| seen(i.rect, i.clip) && !is_video(i))
        || rest
            && (layer.texts.iter().any(|t| seen(t.rect, t.clip))
                || layer.paths.iter().any(|p| seen(p.rect, p.clip)));
    black.filter(|_| !shows)
}

/// Part of the screen, in frame pixels: x, y, width, height.
pub type Area = (u32, u32, u32, u32);

/// Take a video with something drawn over it, and nothing but black round and under it,
/// out of `list`: what's left is only what's over it, on a black background a frame can
/// leave out ([`crate::render::Renderer::set_transparent_backdrop`]). So the video keeps
/// its plane while a player's controls show, and the frame goes over it, cropped to the
/// area they take, which comes back with it. `scale` and `screen` as for [`take`];
/// `fits` says whether the display can show a video with the frame's area over it.
/// `None` (and `list` untouched) if not, or if nothing is over it: see [`only_black`].
pub fn take_under(
    list: &mut DrawList,
    scale: f32,
    screen: (u32, u32),
    mut fits: impl FnMut(&Placement, Area) -> bool,
) -> Option<(Placement, Area)> {
    let all = Rect { x: 0.0, y: 0.0, w: screen.0 as f32 / scale, h: screen.1 as f32 / scale };
    let (l, i, video) = list.layers.iter().enumerate().find_map(|(l, layer)| {
        let mut images = layer.images.iter().enumerate();
        images.find_map(|(i, item)| Some((l, i, placement(layer, item, scale, screen, &HashMap::new())?)))
    })?;
    let own = &list.layers[l];
    let under = list.layers[..l].iter().fold(None, |b, l| black_after(b, l, &l.images, true, all));
    let black = black_after(under, own, &own.images[..i], false, all)?;
    if snow_shows(list, black) {
        return None;
    }
    let black = black.clone();
    let mut bounds: Option<Rect> = None;
    let mut add = |r: Rect| {
        let r = r.intersect(&all);
        if !r.is_empty() {
            bounds = Some(bounds.map_or(r, |b| b.union(&r)));
        }
    };
    // Its own layer's rects are under its pictures; its text and paths are over them.
    let over = std::iter::once((&[][..], &own.images[i + 1..], own))
        .chain(list.layers[l + 1..].iter().map(|l| (&l.quads[..], &l.images[..], l)));
    for (quads, images, l) in over {
        // Fading, or moving as a whole; bent, there's no saying where all of it is.
        let effect = match l.effect {
            Some(e) if e.warp.is_some() => return None,
            Some(e) if e.opacity <= 0.0 => continue,
            e => e,
        };
        // As far as each is drawn, as `render::layer_bounds` has it.
        let mut add = |r: Rect| {
            let r = l.transform.map_or(r, |t| t.bounds(r).expand(2.0));
            add(effect.map_or(r, |e| e.map(r)));
        };
        quads.iter().filter(|q| !is_clear(q)).for_each(|q| add(q.rect.expand(2.0).intersect(&q.clip)));
        images.iter().for_each(|i| add(i.rect.expand(2.0).intersect(&i.clip)));
        l.paths.iter().for_each(|p| add(p.rect.expand(2.0).intersect(&p.clip)));
        l.texts.iter().for_each(|t| add(crate::render::text_bounds(t).expand(2.0)));
    }
    let b = rounded_out(bounds?, scale).intersect(&all);
    let px = |v: f32| (v * scale).round() as u32;
    let area = (px(b.x), px(b.y), px(b.w), px(b.h));
    if !fits(&video, area) {
        return None;
    }
    // What's under the black goes, snow with it. The first layer is no longer the
    // desktop's, so what changes in it is damage wherever it is.
    (list.particles, list.backdrop_damage) = (None, None);
    list.layers.drain(..l);
    let own = &mut list.layers[0];
    own.quads = vec![black];
    own.images.drain(..=i);
    Some((video, area))
}

/// Where `item` goes on the plane, if it's a video frame (or one of `drawn`) a plane can
/// show as it's drawn: square, whole (not clipped), on screen, its layer not fading or
/// moving.
fn placement(
    layer: &Layer,
    item: &ImageItem,
    scale: f32,
    screen: (u32, u32),
    drawn: &HashMap<NodeId, u64>,
) -> Option<Placement> {
    let frame = match (&item.shared, &item.pixels) {
        (Some(buffer), _) => {
            buffer.format.colour()?;
            Frame::Video(buffer.clone())
        }
        (None, Some(image)) => Frame::Drawn { id: *drawn.get(&item.node)?, image: image.clone() },
        (None, None) => return None,
    };
    if layer.effect.is_some() || item.radius > 0.0 || item.turn != 0 {
        return None;
    }
    if item.rect.intersect(&item.clip) != item.rect || item.rect.is_empty() {
        return None;
    }
    let px = |v: f32| (v * scale).round();
    let (x, y) = (px(item.rect.x), px(item.rect.y));
    let (r, b) = (px(item.rect.x + item.rect.w), px(item.rect.y + item.rect.h));
    if x < 0.0 || y < 0.0 || r > screen.0 as f32 || b > screen.1 as f32 || r <= x || b <= y {
        return None;
    }
    let (bw, bh) = (frame.size().0 as f32, frame.size().1 as f32);
    let uv = item.uv;
    let src = ((uv.x * bw).round(), (uv.y * bh).round(), (uv.w * bw).round(), (uv.h * bh).round());
    if src.0 < 0.0 || src.1 < 0.0 || src.2 < 1.0 || src.3 < 1.0 || src.0 + src.2 > bw || src.1 + src.3 > bh {
        return None;
    }
    Some(Placement {
        frame,
        dest: (x as i32, y as i32, (r - x) as u32, (b - y) as u32),
        src: (src.0 as u32, src.1 as u32, src.2 as u32, src.3 as u32),
    })
}

/// Whether anything drawn after image `image` of layer `layer` shows over `rect`:
/// its layer's text and paths (drawn over its images), the images after it, and everything
/// in the layers above.
fn covered(list: &DrawList, layer: usize, image: usize, rect: Rect) -> bool {
    let over = |r: Rect, clip: Rect| !r.intersect(&clip).intersect(&rect).is_empty();
    let own = &list.layers[layer];
    if own.texts.iter().any(|t| over(t.rect, t.clip))
        || own.images[image + 1..].iter().any(|m| over(m.rect, m.clip))
        || own.paths.iter().any(|p| over(p.rect, p.clip))
    {
        return true;
    }
    list.layers[layer + 1..].iter().any(|l| {
        let shows = |r: Rect, clip: Rect| match &l.effect {
            // Moving or scaling, it's drawn elsewhere; count where, and where it was.
            Some(e) => over(e.map(r), Rect::INFINITE) || over(r, clip),
            None => over(r, clip),
        };
        l.quads.iter().any(|q| shows(q.rect, q.clip))
            || l.texts.iter().any(|t| shows(t.rect, t.clip))
            || l.images.iter().any(|m| shows(m.rect, m.clip))
            || l.paths.iter().any(|p| shows(p.rect, p.clip))
    })
}

/// A window lifted out of a frame to show on an overlay plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Lifted {
    pub window: NodeId,
    /// Its layers as drawn unmoved and unscaled, moved so that `bounds`' corner is
    /// at 0, 0: what goes into the plane's buffer.
    pub layers: Vec<Layer>,
    /// Where they were drawn unmoved, logical pixels, rounded out to whole
    /// physical pixels.
    pub bounds: Rect,
    /// Where they show this frame (the animation moved and scaled them), and how
    /// opaque.
    pub dest: Rect,
    pub opacity: f32,
    /// Where the layers were in the list, as they were: [`Lifted::restore`] puts
    /// them back.
    at: usize,
    taken: Vec<Layer>,
}

impl Lifted {
    /// Put the window back into `list`, to be drawn on the GPU after all (the plane
    /// refused it).
    pub fn restore(self, list: &mut DrawList) {
        list.layers.splice(self.at..self.at, self.taken);
    }

    /// Whether a surface's frame (video, a web page) is in it, drawn from the service's
    /// own buffer.
    pub fn shows_surface(&self) -> bool {
        let shared = |i: &ImageItem| i.shared.is_some();
        self.layers
            .iter()
            .flat_map(|l| &l.images)
            .any(|i| shared(i) || i.group.as_ref().is_some_and(|g| g.any_image(&shared)))
    }
}

/// Take a window out of `list` to show on a plane: the one being `dragged`, or one
/// animating (its layers have an effect) in a way that `on_plane` says may be on one
/// ([`crate::scene::Scene::animates_on_plane`]), whose layers nothing drawn after
/// them overlaps. A dragged one still in another animation waits for that to end.
/// Its layers must be one run in the list, with no transform (a rotated
/// group needs the GPU) and one effect between them, which doesn't bend it (the
/// genie does). `scale` physical pixels to a logical one. `None` (and `list`
/// untouched) if there is no such window.
pub fn take_window(
    list: &mut DrawList,
    dragged: Option<NodeId>,
    on_plane: impl Fn(NodeId) -> bool,
    scale: f32,
) -> Option<Lifted> {
    let mut candidates: Vec<NodeId> = dragged.into_iter().collect();
    candidates.extend(animating(list).into_iter().filter(|w| Some(*w) != dragged));
    lift(list, candidates, on_plane, scale, false)
}

/// Take a window that's about to fade in, still invisible, out of `list`, to be drawn
/// into the plane's buffer ahead of the first frame that shows it: the topmost one
/// `about_to_open` says yes to ([`crate::scene::Scene::about_to_open`]) that
/// [`take_window`] would take once it shows. For when nothing visible is on the
/// plane: there's one plane, so of several windows opening at once only this one is
/// drawn ahead, and the others open as they would without it.
pub fn take_ahead(list: &mut DrawList, about_to_open: impl Fn(NodeId) -> bool, scale: f32) -> Option<Lifted> {
    let candidates = animating(list);
    lift(list, candidates, about_to_open, scale, true)
}

/// The windows in `list` with an effect, topmost first.
fn animating(list: &DrawList) -> Vec<NodeId> {
    let mut found: Vec<NodeId> = Vec::new();
    for l in list.layers.iter().rev() {
        if l.effect.is_some() && !found.contains(&l.key.0) {
            found.push(l.key.0);
        }
    }
    found
}

/// Take the first of `candidates` a plane can show out of `list` (see
/// [`take_window`]): one that's invisible if `ahead`, one that isn't if not.
fn lift(
    list: &mut DrawList,
    candidates: Vec<NodeId>,
    on_plane: impl Fn(NodeId) -> bool,
    scale: f32,
    ahead: bool,
) -> Option<Lifted> {
    let (window, at, end, bounds, dest, opacity) = candidates.into_iter().find_map(|window| {
        let at = list.layers.iter().position(|l| l.key.0 == window)?;
        let end = at + list.layers[at..].iter().take_while(|l| l.key.0 == window).count();
        let run = &list.layers[at..end];
        if list.layers[end..].iter().any(|l| l.key.0 == window) {
            return None;
        }
        let effect = run[0].effect;
        // A lens shows something else wherever it goes.
        if run.iter().any(|l| l.transform.is_some() || l.effect != effect || crate::lens::has_lens(l)) {
            return None;
        }
        if effect.is_some() && !on_plane(window) {
            return None;
        }
        // Bent by the genie: a plane shows only a rectangle, and `Effect::map` of a
        // warp is just the box around the bent shape.
        if effect.is_some_and(|e| e.warp.is_some()) {
            return None;
        }
        let bounds = run.iter().filter_map(crate::render::layer_bounds).reduce(|a, b| a.union(&b))?;
        let bounds = rounded_out(bounds, scale);
        let (dest, opacity) = match effect {
            Some(e) => (e.map(bounds), e.opacity),
            None => (bounds, 1.0),
        };
        if dest.w < 1.0 || dest.h < 1.0 || ahead != (opacity <= 0.0) {
            return None;
        }
        if list.layers[end..].iter().any(|l| drawn_over(l, dest)) {
            return None;
        }
        Some((window, at, end, bounds, dest, opacity.min(1.0)))
    })?;
    let taken: Vec<Layer> = list.layers.drain(at..end).collect();
    let layers = taken
        .iter()
        .map(|l| {
            let flat = Layer { effect: None, ..l.clone() };
            crate::buffered::moved(&flat, -bounds.x, -bounds.y)
        })
        .collect();
    Some(Lifted { window, layers, bounds, dest, opacity, at, taken })
}

/// `r` grown to whole physical pixels.
fn rounded_out(r: Rect, scale: f32) -> Rect {
    let x0 = (r.x * scale).floor() / scale;
    let y0 = (r.y * scale).floor() / scale;
    let x1 = ((r.x + r.w) * scale).ceil() / scale;
    let y1 = ((r.y + r.h) * scale).ceil() / scale;
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

/// Whether anything of layer `l` shows over `rect`, where it's drawn this frame and,
/// moving, where it was.
pub(crate) fn drawn_over(l: &Layer, rect: Rect) -> bool {
    let over = |r: Rect, clip: Rect| !r.intersect(&clip).intersect(&rect).is_empty();
    let shows = |r: Rect, clip: Rect| match &l.effect {
        Some(e) => over(e.map(r), Rect::INFINITE) || over(r, clip),
        None => over(r, clip),
    };
    let shows = |r: Rect, clip: Rect| match l.transform {
        Some(t) => over(t.bounds(r), Rect::INFINITE),
        None => shows(r, clip),
    };
    l.quads.iter().any(|q| shows(q.rect.expand(2.0), q.clip))
        || l.texts.iter().any(|t| shows(t.rect, t.clip))
        || l.images.iter().any(|m| shows(m.rect, m.clip))
        || l.paths.iter().any(|p| shows(p.rect, p.clip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Effect, Rgba, TextItem};
    use crate::surface::SharedFormat;
    use protocol::surface::Colour;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn buffer(format: SharedFormat) -> Arc<SharedBuffer> {
        static ID: AtomicU64 = AtomicU64::new(1);
        let id = ID.fetch_add(1, Ordering::Relaxed);
        let fd = std::fs::File::open("/dev/null").unwrap().into();
        Arc::new(SharedBuffer { id, set: id, fd, width: 1920, height: 1080, stride: 1920, offset: 0, format })
    }

    fn nv12() -> SharedFormat {
        SharedFormat::Nv12 { chroma_offset: 1920 * 1088, colour: Colour::default(), tiled: false, ten: false }
    }

    fn video(r: Rect) -> ImageItem {
        ImageItem {
            node: 7,
            blob: "surface:7:1".into(),
            pixels: None,
            shared: Some(buffer(nv12())),
            rect: r,
            clip: Rect::INFINITE,
            radius: 0.0,
            uv: Rect::UNIT,
            turn: 0,
            shader: None,
            group: None,
        }
    }

    fn quad(r: Rect) -> QuadItem {
        QuadItem {
            rect: r,
            color: Rgba([255, 255, 255, 255]),
            border_color: Rgba([0, 0, 0, 0]),
            border_width: 0.0,
            radius: 0.0,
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

    fn text(r: Rect) -> TextItem {
        TextItem {
            node: 9,
            slot: 0,
            text: "Play".into(),
            font: Default::default(),
            color: Rgba([0, 0, 0, 255]),
            align: Default::default(),
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect: r,
            clip: Rect::INFINITE,
        }
    }

    /// The desktop, then a window holding the video at (60, 80), 960x540.
    fn desktop() -> DrawList {
        let back =
            Layer { key: (1, 0), quads: vec![quad(rect(0.0, 0.0, 3440.0, 1440.0))], ..Default::default() };
        let window = Layer {
            key: (2, 0),
            quads: vec![quad(rect(40.0, 40.0, 1000.0, 640.0))],
            texts: vec![text(rect(60.0, 630.0, 80.0, 30.0))],
            images: vec![video(rect(60.0, 80.0, 960.0, 540.0))],
            paths: Vec::new(),
            effect: None,
            transform: None,
            canvas: None,
            scroll: None,
            links: None,
            zooming: 0,
        };
        DrawList { layers: vec![back, window], ..Default::default() }
    }

    /// A film over a black window that fills the screen, the desktop under it.
    fn full_screen() -> DrawList {
        let black = |r| QuadItem { color: Rgba([0, 0, 0, 255]), ..quad(r) };
        let screen = rect(0.0, 0.0, 3440.0, 1440.0);
        let back = Layer { key: (1, 0), quads: vec![quad(screen)], ..Default::default() };
        let window = Layer {
            key: (2, 0),
            // Its frame reaches past the screen, its title bar off it.
            quads: vec![
                quad(rect(-1.0, -36.0, 3442.0, 1477.0)),
                quad(rect(0.0, -35.0, 3440.0, 35.0)),
                black(screen),
            ],
            texts: vec![text(rect(100.0, -30.0, 200.0, 20.0))],
            images: vec![video(rect(107.0, 0.0, 3226.0, 1440.0))],
            ..Default::default()
        };
        DrawList { layers: vec![back, window], ..Default::default() }
    }

    #[test]
    fn a_film_alone_on_black_needs_nothing_else() {
        let screen = (3440.0, 1440.0);
        assert!(only_black(&full_screen(), screen));
        assert!(!only_black(&desktop(), screen), "a desktop round it");

        let with = |change: &dyn Fn(&mut DrawList)| {
            let mut list = full_screen();
            change(&mut list);
            only_black(&list, screen)
        };
        let over = |l: Layer| move |list: &mut DrawList| list.layers.push(l.clone());
        let bar = rect(0.0, 1392.0, 3440.0, 48.0);
        assert!(!with(&over(Layer { quads: vec![quad(bar)], ..Default::default() })), "controls");
        assert!(!with(&over(Layer { texts: vec![text(bar)], ..Default::default() })), "text");
        assert!(!with(&|l| l.layers[1].quads[2].color = Rgba([0, 0, 0, 250])), "not quite black");
        assert!(!with(&|l| l.layers[1].quads[2].radius = 8.0), "its corners show what's under it");
        assert!(!with(&|l| l.layers[1].quads[2].rect.w -= 1.0), "nor all of the screen");
        assert!(!with(&|l| l.layers[1].images[0].shared = None), "a picture isn't a video");
        let clear = QuadItem { color: Rgba([255, 255, 255, 0]), ..quad(bar) };
        assert!(with(&over(Layer { quads: vec![clear], ..Default::default() })), "nothing to see");
    }

    /// A group drawn as one, as a player's controls are, over the video.
    fn controls(r: Rect) -> ImageItem {
        ImageItem { shared: None, blob: "group:8".into(), ..video(r) }
    }

    #[test]
    fn a_film_keeps_its_plane_under_its_controls() {
        let mut list = full_screen();
        let bar = rect(0.0, 0.0, 3440.0, 48.0);
        list.layers[1].images.push(controls(bar));
        // A note in a layer of its own, and what can't be seen: a clear rect, and text
        // off the screen.
        let clear = QuadItem { color: Rgba([255, 255, 255, 0]), ..quad(rect(0.0, 0.0, 3440.0, 1440.0)) };
        list.layers.push(Layer {
            key: (3, 0),
            quads: vec![clear, quad(rect(1600.0, 60.0, 240.0, 30.0))],
            texts: vec![text(rect(1610.0, 64.0, 80.0, 20.0)), text(rect(0.0, 1500.0, 80.0, 20.0))],
            ..Default::default()
        });
        let (film, area) = take_under(&mut list, 1.0, (3440, 1440), |_, _| true).expect("on its plane");
        assert_eq!(film.dest, (107, 0, 3226, 1440));
        assert_eq!(area, (0, 0, 3440, 92), "as far down as the note's edge");
        // Left to draw: black the frame can leave out, and what's over the film.
        assert!(crate::render::backdrop(&list, (3440, 1440), 1.0).is_some());
        assert_eq!(list.layers.len(), 2);
        assert_eq!((list.layers[0].quads.len(), list.layers[0].images.len()), (1, 1));
        assert_eq!(list.layers[0].images[0].blob, "group:8");
    }

    #[test]
    fn a_film_goes_under_the_frame_only_on_black_with_something_over_it() {
        let bar = rect(0.0, 0.0, 3440.0, 48.0);
        let with = |change: &dyn Fn(&mut DrawList), fits: bool| {
            let mut list = full_screen();
            list.layers[1].images.push(controls(bar));
            change(&mut list);
            let before = list.clone();
            let taken = take_under(&mut list, 1.0, (3440, 1440), |_, _| fits);
            assert!(taken.is_some() || list == before, "left as it was");
            taken.map(|(_, area)| area)
        };
        assert_eq!(with(&|_| (), true), Some((0, 0, 3440, 50)));
        assert_eq!(with(&|_| (), false), None, "the display can't");
        assert_eq!(with(&|l| l.layers[1].images.truncate(1), true), None, "nothing over it");
        assert_eq!(with(&|l| l.layers[1].quads[2].rect.w -= 1.0, true), None, "a desktop round it");
        assert_eq!(with(&|l| l.layers[1].images.insert(0, controls(bar)), true), None, "a picture under it");
        let over = |effect| Layer {
            key: (3, 0),
            quads: vec![quad(bar)],
            effect: Some(effect),
            ..Default::default()
        };
        let fading = Effect { opacity: 0.5, from: bar, to: Rect { y: 100.0, ..bar }, warp: None };
        let area = |e| with(&|l| l.layers.push(over(e)), true);
        assert_eq!(area(fading), Some((0, 0, 3440, 150)), "where it's drawn");
        assert_eq!(area(Effect { opacity: 0.0, ..fading }), Some((0, 0, 3440, 50)), "not seen yet");
        let into = crate::scene::Genie { into: bar, t: 0.5 };
        assert_eq!(area(Effect { warp: Some(into), ..fading }), None, "bent");
    }

    #[test]
    fn snow_falling_behind_a_film_changes_nothing() {
        let snow = Some(crate::background::Particles { time: 1.0, per_megapixel: 100.0 });
        let screen = (3440.0, 1440.0);
        let mut list = full_screen();
        list.particles = snow;
        assert!(only_black(&list, screen), "it's under the window");
        list.layers[1].images.push(controls(rect(0.0, 0.0, 3440.0, 48.0)));
        // Only where the desktop shows, which is nowhere.
        list.backdrop_damage = Some(Vec::new());
        let on_black = |mut list: DrawList| {
            // The film straight on a black desktop: snow falls between them.
            list.layers.remove(0);
            list.layers[0].quads.drain(..2);
            list
        };
        let mut bare = on_black(list.clone());
        assert!(take_under(&mut bare, 1.0, (3440, 1440), |_, _| true).is_none());
        bare.layers[0].images.truncate(1);
        assert!(!only_black(&bare, screen));

        let (_, area) = take_under(&mut list, 1.0, (3440, 1440), |_, _| true).expect("on its plane");
        assert_eq!(area, (0, 0, 3440, 50));
        // The frame can leave the black out, and draws the controls when they change.
        assert_eq!((list.particles, &list.backdrop_damage), (None, &None));
        let mut damage = crate::damage::DamageTracker::new(1);
        damage.next_frame_under(&list, screen, None);
        list.layers[0].images[0].blob = "group:9".into();
        let changed = damage.next_frame_under(&list, screen, None).expect("not all of it");
        assert!(changed.iter().any(|r| r.contains(100.0, 24.0)), "{changed:?}");
    }

    #[test]
    fn a_magnifier_over_a_film_keeps_its_own_copy_of_it() {
        let mut list = full_screen();
        let node = rect(400.0, 300.0, 240.0, 160.0);
        let lens = crate::lens::item(9, 8.0, node, Rect::INFINITE);
        list.layers.push(Layer { key: (3, 0), images: vec![lens], ..Default::default() });
        crate::lens::fill(&mut list, 1.0);
        let lens = list.layers[2].images[0].clone();
        let (_, area) = take_under(&mut list, 1.0, (3440, 1440), |_, _| true).expect("on its plane");
        assert_eq!(area, (400, 300, 240, 160), "no more than its window, enlarged or not");
        // The film is gone from under it, not from what it shows.
        assert!(list.layers[0].images.is_empty());
        assert_eq!(list.layers[1].images[0], lens);
        let shown = lens.group.as_ref().unwrap();
        assert!(shown.any_image(&|i| i.shared.is_some()), "the film, enlarged");
        assert!(shown.layers.iter().any(|l| l.quads.iter().any(|q| q.color.0 == [0, 0, 0, 255])));
    }

    #[test]
    fn a_window_says_whether_a_surface_is_in_it() {
        let lifted = |images| Lifted {
            window: 1,
            layers: vec![Layer::default(), Layer { images, ..Layer::default() }],
            bounds: Rect::UNIT,
            dest: Rect::UNIT,
            opacity: 1.0,
            at: 0,
            taken: Vec::new(),
        };
        let r = rect(0.0, 0.0, 10.0, 10.0);
        let picture = || ImageItem { shared: None, ..video(r) };
        assert!(!lifted(vec![]).shows_surface());
        assert!(!lifted(vec![picture()]).shows_surface());
        assert!(lifted(vec![picture(), video(r)]).shows_surface());
    }

    #[test]
    fn an_uncovered_video_goes_to_the_plane_and_out_of_the_list() {
        let mut list = desktop();
        let p = take(&mut list, 1.0, (3440, 1440), &HashMap::new(), |_| true).expect("on the plane");
        assert_eq!((p.dest, p.src), ((60, 80, 960, 540), (0, 0, 1920, 1080)));
        assert!(list.layers[1].images.is_empty(), "the GPU doesn't draw it");
        assert_eq!(list.layers[1].quads.len(), 1, "the window still is");
    }

    #[test]
    fn anything_over_it_keeps_it_drawn() {
        let menu = |r| Layer { key: (3, 0), quads: vec![quad(r)], ..Default::default() };
        let cases: Vec<(&str, DrawList)> = vec![
            ("a window over a corner", {
                let mut l = desktop();
                l.layers.push(menu(rect(1000.0, 600.0, 300.0, 300.0)));
                l
            }),
            ("a shadow's edge", {
                let mut l = desktop();
                let mut shadow = quad(rect(1010.0, 0.0, 300.0, 300.0));
                shadow.blur = 20.0;
                l.layers.push(Layer { key: (3, 0), quads: vec![shadow], ..Default::default() });
                l
            }),
            ("its own window's text", {
                let mut l = desktop();
                l.layers[1].texts.push(text(rect(100.0, 100.0, 200.0, 30.0)));
                l
            }),
            ("an image after it", {
                let mut l = desktop();
                let mut over = video(rect(500.0, 300.0, 100.0, 100.0));
                over.shared = None;
                l.layers[1].images.push(over);
                l
            }),
            ("a window moving in from elsewhere", {
                let mut l = desktop();
                let mut m = menu(rect(2000.0, 900.0, 300.0, 300.0));
                let at = rect(2000.0, 900.0, 300.0, 300.0);
                m.effect =
                    Some(Effect { opacity: 0.5, from: at, to: rect(400.0, 300.0, 300.0, 300.0), warp: None });
                l.layers.push(m);
                l
            }),
        ];
        for (what, mut list) in cases {
            let before = list.clone();
            assert_eq!(take(&mut list, 1.0, (3440, 1440), &HashMap::new(), |_| true), None, "{what}");
            assert_eq!(list, before, "{what}: left as it was");
        }
    }

    #[test]
    fn things_beside_or_under_it_dont_count() {
        let mut list = desktop();
        // A window elsewhere, and one under it (an earlier layer).
        list.layers.push(Layer {
            key: (3, 0),
            quads: vec![quad(rect(1100.0, 0.0, 400.0, 400.0))],
            ..Default::default()
        });
        list.layers.insert(
            1,
            Layer { key: (4, 0), quads: vec![quad(rect(0.0, 0.0, 2000.0, 1000.0))], ..Default::default() },
        );
        // Clipped away: a menu item scrolled out of its list over the video.
        let mut hidden = quad(rect(100.0, 100.0, 50.0, 50.0));
        hidden.clip = rect(1500.0, 0.0, 10.0, 10.0);
        list.layers.push(Layer { key: (5, 0), quads: vec![hidden], ..Default::default() });
        assert!(take(&mut list, 1.0, (3440, 1440), &HashMap::new(), |_| true).is_some());
    }

    #[test]
    fn only_a_whole_square_unmoved_video_on_screen_fits_a_plane() {
        let check = |what: &str, f: &dyn Fn(&mut DrawList)| {
            let mut list = desktop();
            f(&mut list);
            assert_eq!(take(&mut list, 1.0, (3440, 1440), &HashMap::new(), |_| true), None, "{what}");
        };
        check("rounded", &|l| l.layers[1].images[0].radius = 8.0);
        check("clipped by its window", &|l| l.layers[1].images[0].clip = rect(60.0, 80.0, 500.0, 540.0));
        check("partly off screen", &|l| l.layers[1].images[0].rect.x = 3000.0);
        check("fading in", &|l| {
            let r = rect(40.0, 40.0, 1000.0, 640.0);
            l.layers[1].effect = Some(Effect { opacity: 0.5, from: r, to: r, warp: None });
        });
        check("not video", &|l| l.layers[1].images[0].shared = Some(buffer(SharedFormat::Rgba)));
        check("a picture", &|l| l.layers[1].images[0].shared = None);
        check("a picture that's still", &|l| drawn(&mut l.layers[1].images[0]));
    }

    /// Make `item` a frame an app drew, 640 by 400.
    fn drawn(item: &mut ImageItem) {
        item.shared = None;
        item.pixels = Some(Arc::new(Image { width: 640, height: 400, rgba: Vec::new() }));
    }

    #[test]
    fn an_animation_an_app_draws_goes_on_the_plane_like_video() {
        let moving = HashMap::from([(7, 42)]);
        let mut list = desktop();
        drawn(&mut list.layers[1].images[0]);
        let mut covered = list.clone();
        let p = take(&mut list, 1.0, (3440, 1440), &moving, |_| true).expect("on the plane");
        assert_eq!((p.frame.id(), p.dest, p.src), (42, (60, 80, 960, 540), (0, 0, 640, 400)));
        assert!(list.layers[1].images.is_empty(), "the GPU doesn't draw it");

        covered.layers[1].texts.push(text(rect(100.0, 100.0, 200.0, 30.0)));
        assert_eq!(take(&mut covered, 1.0, (3440, 1440), &moving, |_| true), None);
        assert_eq!(covered.layers[1].images.len(), 1, "it's drawn");
    }

    #[test]
    fn one_the_plane_cant_show_is_drawn() {
        let mut list = desktop();
        let before = list.clone();
        let mut asked = Vec::new();
        assert_eq!(
            take(&mut list, 1.0, (3440, 1440), &HashMap::new(), |p| {
                asked.push(p.dest);
                false
            }),
            None
        );
        assert_eq!(asked, vec![(60, 80, 960, 540)], "asked about that placement");
        assert_eq!(list, before);
    }

    #[test]
    fn a_cropped_or_scaled_video_shows_that_part_at_those_pixels() {
        let mut list = desktop();
        // `fit: cover` showing the middle half across; a screen at 2x.
        list.layers[1].images[0].uv = rect(0.25, 0.0, 0.5, 1.0);
        let p = take(&mut list, 2.0, (3440, 1440), &HashMap::new(), |_| true).unwrap();
        assert_eq!((p.dest, p.src), ((120, 160, 1920, 1080), (480, 0, 960, 1080)));
    }

    /// The desktop, a window at (100, 100) 400x300 with a text, and the top bar.
    fn windows() -> DrawList {
        let back =
            Layer { key: (1, 0), quads: vec![quad(rect(0.0, 0.0, 3440.0, 1440.0))], ..Default::default() };
        let window = Layer {
            key: (2, 0),
            quads: vec![quad(rect(100.0, 100.0, 400.0, 300.0))],
            texts: vec![text(rect(120.0, 110.0, 80.0, 20.0))],
            ..Default::default()
        };
        let bar =
            Layer { key: (3, 0), quads: vec![quad(rect(0.0, 0.0, 3440.0, 30.0))], ..Default::default() };
        DrawList { layers: vec![back, window, bar], ..Default::default() }
    }

    #[test]
    fn a_dragged_window_nothing_covers_goes_to_a_plane_and_out_of_the_list() {
        let mut list = windows();
        let lifted = take_window(&mut list, Some(2), |_| true, 1.0).expect("on a plane");
        assert_eq!(list.layers.len(), 2, "the desktop and the bar are left");
        // Its bounds take in the quads' 2 px of antialiasing.
        assert_eq!(lifted.bounds, rect(98.0, 98.0, 404.0, 304.0));
        assert_eq!((lifted.dest, lifted.opacity), (lifted.bounds, 1.0));
        assert_eq!(lifted.layers[0].quads[0].rect, rect(2.0, 2.0, 400.0, 300.0), "moved to 0, 0");
        let mut back = list.clone();
        lifted.restore(&mut back);
        assert_eq!(back, windows(), "put back as it was");
    }

    #[test]
    fn a_window_under_something_or_not_moving_stays_drawn() {
        // Not dragged and not animating.
        let mut list = windows();
        assert_eq!(take_window(&mut list, None, |_| true, 1.0), None);
        // Dragged up under the top bar.
        let mut list = windows();
        list.layers[1].quads[0].rect.y = 20.0;
        assert_eq!(take_window(&mut list, Some(2), |_| true, 1.0), None);
        assert_eq!(list.layers.len(), 3);
        // Rotated.
        let mut list = windows();
        list.layers[1].transform = Some(crate::transform::Affine::rotate(10.0));
        assert_eq!(take_window(&mut list, Some(2), |_| true, 1.0), None);
    }

    #[test]
    fn an_animating_window_shows_where_its_effect_puts_it_faded() {
        let mut list = windows();
        let from = rect(100.0, 100.0, 400.0, 300.0);
        let to = rect(120.0, 115.0, 360.0, 270.0);
        list.layers[1].effect = Some(Effect { opacity: 0.4, from, to, warp: None });
        let lifted = take_window(&mut list, None, |_| true, 1.0).expect("on a plane");
        assert_eq!(lifted.opacity, 0.4);
        assert_eq!(lifted.dest, Effect { opacity: 0.4, from, to, warp: None }.map(lifted.bounds));
        assert!(lifted.layers[0].effect.is_none(), "drawn into the buffer unfaded");
    }

    /// Minimizing, say (#380): neither for its own sake nor as the one dragged. It
    /// doesn't keep another window off the plane.
    #[test]
    fn a_window_in_an_animation_not_for_planes_stays_drawn() {
        let mut list = windows();
        let from = rect(100.0, 100.0, 400.0, 300.0);
        let to = rect(120.0, 115.0, 360.0, 270.0);
        list.layers[1].effect = Some(Effect { opacity: 0.4, from, to, warp: None });
        let before = list.clone();
        for dragged in [None, Some(2)] {
            assert_eq!(take_window(&mut list, dragged, |_| false, 1.0), None, "dragged {dragged:?}");
            assert_eq!(list, before, "left as it was");
        }
        let at = rect(1000.0, 100.0, 400.0, 300.0);
        let effect = Some(Effect { opacity: 0.4, from: at, to: at, warp: None });
        list.layers.insert(1, Layer { key: (4, 0), quads: vec![quad(at)], effect, ..Default::default() });
        let lifted = take_window(&mut list, None, |id| id == 4, 1.0).expect("on a plane");
        assert_eq!(lifted.window, 4);
    }

    /// A window about to fade in (#380): `take_window` leaves it, `take_ahead` takes it
    /// as the next frame will show it, and nothing else.
    #[test]
    fn a_window_about_to_fade_in_is_lifted_to_be_drawn_ahead() {
        let from = rect(100.0, 100.0, 400.0, 300.0);
        let effect = |opacity, by: f32| {
            let to = rect(100.0 + by, 100.0 + by, 400.0 - 2.0 * by, 300.0 - 2.0 * by);
            Some(Effect { opacity, from, to, warp: None })
        };
        let mut list = windows();
        list.layers[1].effect = effect(0.0, 10.0);
        let before = list.clone();
        assert_eq!(take_window(&mut list, None, |_| true, 1.0), None);
        assert_eq!(take_ahead(&mut list, |_| false, 1.0), None, "not opening");
        assert_eq!(list, before, "left as it was");
        let ahead = take_ahead(&mut list, |id| id == 2, 1.0).expect("drawn ahead");
        assert_eq!((ahead.window, ahead.opacity, list.layers.len()), (2, 0.0, 2));
        let mut refused = list.clone();
        ahead.clone().restore(&mut refused);
        assert_eq!(refused, before, "put back if the plane refuses it");
        // The next frame shows just what was drawn.
        let mut next = windows();
        next.layers[1].effect = effect(0.3, 7.0);
        assert_eq!(take_ahead(&mut next, |_| true, 1.0), None, "no longer invisible");
        let shown = take_window(&mut next, None, |_| true, 1.0).expect("on the plane");
        assert_eq!((shown.layers, shown.bounds), (ahead.layers, ahead.bounds));
        // Covered where it opens, it's left for the GPU.
        let mut list = windows();
        list.layers[1].quads[0].rect.y = 20.0;
        list.layers[1].effect = effect(0.0, 0.0);
        assert_eq!(take_ahead(&mut list, |_| true, 1.0), None);
    }

    /// A plane shows a rectangle: a window the genie bends would be a plain
    /// shrinking box on one (#380).
    #[test]
    fn a_window_poured_by_the_genie_stays_drawn() {
        let mut list = windows();
        let frame = rect(100.0, 100.0, 400.0, 300.0);
        let into = rect(600.0, 3.0, 120.0, 24.0);
        for t in [0.0, 0.3, 0.9] {
            let warp = Some(crate::scene::Genie { into, t });
            list.layers[1].effect = Some(Effect { opacity: 1.0, from: frame, to: frame, warp });
            let before = list.clone();
            assert_eq!(take_window(&mut list, None, |_| true, 1.0), None, "t {t}");
            assert_eq!(list, before, "left as it was");
        }
    }
}
