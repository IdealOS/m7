//! What the background plane (#108) holds, and what the frame leaves out for it.
//!
//! The plane under the frame shows the desktop's background: its full-screen first
//! quad (a colour or any opaque gradient, repeating and conic ones too, with grain),
//! the photo or the globe over it, and snow (#716). It's drawn into the plane's own buffers when
//! it changes, at its own rate, and the frame leaves it out: snow falling, or a
//! gradient drifting, then redraws none of the windows.
//!
//! The globe (#111) turns every few seconds: on the plane a step redraws only the
//! plane's buffer, put off until after the frame's commit as snow's steps are, and
//! no part of the frame.
//!
//! Snow is drawn at half size and scaled up by the display hardware ([`HALF`]): it
//! costs the GPU a quarter of the pixels, and soft falling flakes don't need more.
//!
//! The frame keeps a stand-in for the background's quad ([`leave_out`]): a plain
//! one that never changes, so a background changing on its plane damages nothing in
//! the frame, and that [`crate::render::backdrop`] knows to leave out.

use std::sync::Arc;

use protocol::NodeId;

use crate::background::Particles;
use crate::scene::{DrawList, ImageItem, Layer, QuadItem, Rect, Rgba};

/// The scale snow is drawn at on the plane: half size, scaled up by the display.
pub const HALF: f32 = 0.5;

/// The background, as the plane draws it.
#[derive(Debug, Clone)]
pub struct PlaneBackground {
    /// The desktop's full-screen first quad.
    pub quad: QuadItem,
    /// The photo over it, or the globe (a shader node's picture), if there is one.
    pub photo: Option<ImageItem>,
    /// Snow over both.
    pub particles: Option<Particles>,
}

impl PlaneBackground {
    /// The background `list` (drawn at `scale` on a screen of `size`) has that a
    /// plane can hold, if it has one: an opaque first quad over the whole screen,
    /// plain (no corners, border or shadow), drawn as itself (no fade or
    /// transform); and `photo`'s layer, if it has one, just over it with only the
    /// photo in it. `None` otherwise, for the frame to draw it as before.
    pub fn of(list: &DrawList, size: (u32, u32), scale: f32, photo: Option<NodeId>) -> Option<Self> {
        let first = list.layers.first()?;
        let quad = first.quads.first()?;
        if first.effect.is_some() || first.transform.is_some() || !fills(quad, size, scale) {
            return None;
        }
        let photo = match photo.and_then(|id| list.layers.iter().position(|l| l.key.0 == id)) {
            None => None,
            // Just over the desktop's own layer, which has nothing over its quad
            // (the photo would go under it), and alone in its layer.
            Some(1) if alone(first) && only_photo(&list.layers[1]) => Some(list.layers[1].images[0].clone()),
            Some(_) => return None,
        };
        Some(PlaneBackground { quad: quad.clone(), photo, particles: list.particles })
    }

    /// Whether it changes by itself (snow falling, the globe turning), so a new
    /// step is drawn after the frame's commit rather than waited for.
    pub fn animated(&self) -> bool {
        self.particles.is_some() || self.photo.as_ref().is_some_and(|p| p.shader.is_some())
    }

    /// The scale it's drawn at on the plane, the frame's being `scale`: half that
    /// for snow, the same otherwise.
    pub fn scale(&self, scale: f32) -> f32 {
        if self.particles.is_some() { scale * HALF } else { scale }
    }

    /// The size of a plane buffer it's drawn into, on a screen of `size`, the frame
    /// drawn at `scale`.
    pub fn buffer_size(&self, size: (u32, u32), scale: f32) -> (u32, u32) {
        let k = self.scale(scale) / scale;
        let at = |v: u32| ((v as f32 * k).ceil() as u32).max(1);
        (at(size.0), at(size.1))
    }

    /// A draw list that draws it.
    pub fn list(&self) -> DrawList {
        let mut layers = vec![Layer { quads: vec![self.quad.clone()], ..Layer::default() }];
        if let Some(p) = &self.photo {
            layers.push(Layer { key: (p.node, 0), images: vec![p.clone()], ..Layer::default() });
        }
        DrawList { layers, particles: self.particles, backdrop_damage: None }
    }

    /// Whether it draws the same as `other`. Cheaper than comparing the photo's
    /// pixels: the same decoded picture is the same allocation.
    pub fn same(&self, other: &PlaneBackground) -> bool {
        let photos = match (&self.photo, &other.photo) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.blob == b.blob
                    && a.rect == b.rect
                    && a.clip == b.clip
                    && a.uv == b.uv
                    && a.turn == b.turn
                    && a.radius == b.radius
                    && a.shader == b.shader
                    && match (&a.pixels, &b.pixels) {
                        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                        (None, None) => true,
                        _ => false,
                    }
            }
            _ => false,
        };
        photos && self.quad == other.quad && self.particles == other.particles
    }
}

/// Leave the background out of `list`, for the plane to show it: snow and the
/// photo's layer gone, and the desktop's quad a plain, unchanging stand-in, which
/// the renderer leaves out ([`crate::render::backdrop`]).
pub fn leave_out(list: &mut DrawList, photo: Option<NodeId>) {
    list.particles = None;
    if let Some(id) = photo {
        list.layers.retain(|l| l.key.0 != id);
    }
    if let Some(q) = list.layers.first_mut().and_then(|l| l.quads.first_mut()) {
        *q = QuadItem { color: Rgba::BLACK, gradient: None, ..q.clone() };
    }
}

/// `q` fills a screen of `size` (drawn at `scale`) with opaque pixels.
fn fills(q: &QuadItem, (w, h): (u32, u32), scale: f32) -> bool {
    let covers = |r: Rect| {
        r.x * scale <= 0.0
            && r.y * scale <= 0.0
            && (r.x + r.w) * scale >= w as f32
            && (r.y + r.h) * scale >= h as f32
    };
    let opaque = q.color.0[3] == 255 && q.gradient.as_ref().is_none_or(|g| g.is_opaque());
    let plain = q.radius <= 0.0 && q.border_width <= 0.0 && !q.is_shadow();
    opaque && plain && covers(q.rect) && covers(q.clip)
}

/// The layer has its one quad and nothing else.
fn alone(l: &Layer) -> bool {
    l.quads.len() == 1 && l.texts.is_empty() && l.images.is_empty() && l.paths.is_empty()
}

/// The layer is one picture, a still one from a blob or a shader node's (the
/// globe), and nothing else.
fn only_photo(l: &Layer) -> bool {
    l.effect.is_none()
        && l.transform.is_none()
        && l.quads.is_empty()
        && l.texts.is_empty()
        && l.paths.is_empty()
        && matches!(l.images.as_slice(), [i] if i.shared.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Gradient, GradientShape, Length};

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 };

    fn quad(rect: Rect, color: Rgba) -> QuadItem {
        QuadItem {
            rect,
            color,
            border_color: Rgba::TRANSPARENT,
            border_width: 0.0,
            radius: 0.0,
            clip: SCREEN,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }

    fn photo(node: NodeId) -> Layer {
        let image = ImageItem {
            node,
            blob: "abc".into(),
            pixels: None,
            shared: None,
            rect: SCREEN,
            clip: SCREEN,
            radius: 0.0,
            uv: Rect::UNIT,
            turn: 0,
            shader: None,
            group: None,
        };
        Layer { key: (node, 0), images: vec![image], ..Layer::default() }
    }

    fn desktop(q: QuadItem) -> Layer {
        Layer { key: (1, 0), quads: vec![q], ..Layer::default() }
    }

    fn window() -> Layer {
        Layer {
            key: (9, 0),
            quads: vec![quad(Rect { x: 10.0, y: 10.0, w: 50.0, h: 50.0 }, Rgba::BLACK)],
            ..Layer::default()
        }
    }

    #[test]
    fn a_repeating_or_conic_gradient_goes_on_the_plane() {
        let blue = Rgba([0, 0, 255, 255]);
        let conic = GradientShape::Conic { from: 0.0, center: [0.5, 0.5].map(Length::fraction) };
        for shape in [GradientShape::Linear { angle: 90.0 }, conic] {
            let g = Gradient::new(&[blue, Rgba::BLACK], None, 90.0)
                .unwrap()
                .with_shape(shape)
                .with_repeating(true);
            let list = DrawList {
                layers: vec![desktop(QuadItem { gradient: Some(g), ..quad(SCREEN, blue) }), window()],
                ..DrawList::default()
            };
            assert!(PlaneBackground::of(&list, (400, 300), 1.0, None).is_some());
        }
    }

    #[test]
    fn a_background_that_doesnt_fill_the_screen_stays_in_the_frame() {
        let small = DrawList {
            layers: vec![desktop(quad(Rect { w: 200.0, ..SCREEN }, Rgba::BLACK))],
            ..DrawList::default()
        };
        assert!(PlaneBackground::of(&small, (400, 300), 1.0, None).is_none());
        let clear =
            DrawList { layers: vec![desktop(quad(SCREEN, Rgba([0, 0, 0, 128])))], ..DrawList::default() };
        assert!(PlaneBackground::of(&clear, (400, 300), 1.0, None).is_none());
        // Drawn at twice the size, it covers half the screen.
        let fine = DrawList { layers: vec![desktop(quad(SCREEN, Rgba::BLACK))], ..DrawList::default() };
        assert!(PlaneBackground::of(&fine, (800, 600), 2.0, None).is_some());
        assert!(PlaneBackground::of(&fine, (801, 600), 2.0, None).is_none());
    }

    #[test]
    fn the_photo_goes_on_the_plane_only_just_over_a_bare_desktop() {
        let bg = quad(SCREEN, Rgba::BLACK);
        let list = DrawList { layers: vec![desktop(bg.clone()), photo(5), window()], ..DrawList::default() };
        let got = PlaneBackground::of(&list, (400, 300), 1.0, Some(5)).expect("on the plane");
        assert_eq!(got.photo.as_ref().map(|p| p.node), Some(5));
        assert_eq!(got.list().layers.len(), 2, "the quad, then the photo");

        // Something on the desktop under the photo: the photo would go under it.
        let mut busy = desktop(bg.clone());
        busy.quads.push(quad(Rect { x: 5.0, y: 5.0, w: 5.0, h: 5.0 }, Rgba::BLACK));
        let list = DrawList { layers: vec![busy, photo(5), window()], ..DrawList::default() };
        assert!(PlaneBackground::of(&list, (400, 300), 1.0, Some(5)).is_none());

        // Not just over it.
        let list = DrawList { layers: vec![desktop(bg), window(), photo(5)], ..DrawList::default() };
        assert!(PlaneBackground::of(&list, (400, 300), 1.0, Some(5)).is_none());
    }

    #[test]
    fn the_globe_goes_on_the_plane_and_turning_redraws_it_there() {
        let spec = |lon: f64| crate::shader::ShaderSpec {
            node: 5,
            code: "",
            params: serde_json::json!({"view_lon": lon}),
            source: "day".into(),
            source_px: None,
            backdrop: Some("night".into()),
            backdrop_px: None,
            progress: 0.0,
            seconds: 0.0,
            padding: 0.0,
            mouse: [0.0; 4],
            click: [0.0; 4],
        };
        let globe = |lon: f64| {
            let mut l = photo(5);
            l.images[0].shader = Some(Arc::new(spec(lon)));
            l
        };
        let list = |lon| DrawList {
            layers: vec![desktop(quad(SCREEN, Rgba::BLACK)), globe(lon), window()],
            ..DrawList::default()
        };
        let a = PlaneBackground::of(&list(-120.0), (400, 300), 1.0, Some(5)).expect("on the plane");
        assert!(a.animated(), "drawn after the commit, not waited for");
        let b = PlaneBackground::of(&list(-117.5), (400, 300), 1.0, Some(5)).unwrap();
        assert!(!a.same(&b), "a step redraws the plane");
        assert!(a.same(&PlaneBackground::of(&list(-120.0), (400, 300), 1.0, Some(5)).unwrap()));
        // And the frame, which leaves it out, doesn't change.
        let frame = |lon| {
            let mut l = list(lon);
            leave_out(&mut l, Some(5));
            l
        };
        assert_eq!(frame(-120.0), frame(-117.5));
        let still = PlaneBackground::of(
            &DrawList { layers: vec![desktop(quad(SCREEN, Rgba::BLACK)), photo(5)], ..DrawList::default() },
            (400, 300),
            1.0,
            Some(5),
        )
        .unwrap();
        assert!(!still.animated());
    }

    #[test]
    fn snow_is_drawn_at_half_size() {
        let list = DrawList {
            layers: vec![desktop(quad(SCREEN, Rgba::BLACK))],
            particles: Some(Particles { time: 1.0, per_megapixel: 100.0 }),
            ..DrawList::default()
        };
        let bg = PlaneBackground::of(&list, (400, 300), 1.0, None).unwrap();
        assert_eq!(bg.scale(1.0), 0.5);
        assert_eq!(bg.buffer_size((401, 301), 1.0), (201, 151), "rounded up, to cover the screen");
        let still = PlaneBackground { particles: None, ..bg };
        assert_eq!(still.buffer_size((401, 301), 1.0), (401, 301));
    }

    #[test]
    fn left_out_a_changing_background_changes_nothing_in_the_frame() {
        let frame = |c: Rgba, t: f32| {
            let mut list = DrawList {
                layers: vec![desktop(quad(SCREEN, c)), photo(5), window()],
                particles: Some(Particles { time: t, per_megapixel: 100.0 }),
                ..DrawList::default()
            };
            leave_out(&mut list, Some(5));
            list
        };
        let a = frame(Rgba([1, 2, 3, 255]), 1.0);
        assert_eq!(a, frame(Rgba([200, 2, 3, 255]), 2.0));
        assert_eq!(a.layers.len(), 2, "the photo's layer is out");
        assert!(a.particles.is_none());
        assert!(crate::render::backdrop(&a, (400, 300), 1.0).is_some(), "the renderer leaves it out");
    }

    #[test]
    fn the_same_background_needs_no_redraw() {
        let list = DrawList {
            layers: vec![desktop(quad(SCREEN, Rgba::BLACK)), photo(5)],
            particles: Some(Particles { time: 1.0, per_megapixel: 100.0 }),
            ..DrawList::default()
        };
        let a = PlaneBackground::of(&list, (400, 300), 1.0, Some(5)).unwrap();
        assert!(a.same(&a.clone()));
        let later =
            PlaneBackground { particles: Some(Particles { time: 1.1, per_megapixel: 100.0 }), ..a.clone() };
        assert!(!a.same(&later), "the snow moved");
        let mut loaded = a.clone();
        loaded.photo.as_mut().unwrap().pixels =
            Some(Arc::new(crate::image::Image { width: 1, height: 1, rgba: vec![0; 4] }));
        assert!(!a.same(&loaded), "the photo came");
    }
}
