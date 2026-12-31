//! What opaque quads hide, so it isn't drawn.
//!
//! On a tiled GPU like the Pi 4's, blending is nearly free (it happens in tile
//! memory) but running the fragment shader is not, so every quad costs its whole
//! area even where an opaque quad drawn later covers it. A window's background
//! under its panes, under a text area, over the desktop's backdrop: a resize drag
//! on the Pi's real desktop ran the quad shader 2.65 times per redrawn pixel.
//!
//! So each quad is cut down to the [`Px`] pieces of it that nothing opaque drawn
//! after it covers, and drawn once per piece with the piece as its clip (the quad
//! shader shrinks a quad to its clip, so only the piece is shaded). The backdrop
//! is cut the same way. Only quads hide anything: text and images are drawn over
//! as before.
//!
//! The opaque part of a quad is taken in whole pixels inside its anti-aliased edge,
//! which is exactly the pixels the quad shader colours fully (its coverage is 1 half
//! a pixel inside the edge, at every pixel centre past the first whole pixel). So
//! pieces meet occluders on pixel edges, and nothing shows between them.

use crate::scene::QuadItem;

/// A rectangle in physical pixels, by its edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Px {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Px {
    /// From x, y, width and height.
    pub fn xywh([x, y, w, h]: [f32; 4]) -> Px {
        Px { l: x, t: y, r: x + w, b: y + h }
    }

    /// As x, y, width and height.
    pub fn to_xywh(self) -> [f32; 4] {
        [self.l, self.t, self.r - self.l, self.b - self.t]
    }

    pub fn is_empty(&self) -> bool {
        self.r <= self.l || self.b <= self.t
    }

    pub fn intersect(&self, o: &Px) -> Px {
        Px { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) }
    }

    pub fn area(&self) -> f64 {
        if self.is_empty() { 0.0 } else { f64::from(self.r - self.l) * f64::from(self.b - self.t) }
    }

    /// The whole pixels inside it. An edge a hair past a pixel's edge (float error)
    /// still counts that pixel: it's covered all but a thousandth, which an 8-bit
    /// target can't show.
    fn inner_pixels(&self) -> Px {
        const E: f32 = 1e-3;
        Px {
            l: (self.l - E).ceil(),
            t: (self.t - E).ceil(),
            r: (self.r + E).floor(),
            b: (self.b + E).floor(),
        }
    }
}

/// Past this many pieces a quad isn't cut up further: drawing what's hidden is only
/// slower, never wrong, and each piece costs (a quad's are instances of one draw,
/// but the backdrop's are a draw each).
pub const MAX_PIECES: usize = 24;

/// The pixels of quad `q` (drawn at `scale`, in a target `screen`) that it surely
/// covers opaquely: none if any of its fill is translucent, or it's a shadow
/// (which fades everywhere, whatever its colour). A rounded quad gives two
/// rectangles, a cross: inset by the radius across, and down.
pub fn opaque(q: &QuadItem, scale: f32, screen: &Px) -> [Option<Px>; 2] {
    // A shadow, or a bar in dashes or dots: its gaps show what's under it.
    if q.is_shadow() || (q.dash != crate::scene::Dash::Solid && q.border_width <= 0.0) {
        return [None, None];
    }
    let opaque_fill = match &q.gradient {
        Some(g) => g.is_opaque(),
        None => q.color.0[3] == 255,
    };
    if !opaque_fill {
        return [None, None];
    }
    let rect = Px::xywh([q.rect.x * scale, q.rect.y * scale, q.rect.w * scale, q.rect.h * scale]);
    let clip = Px::xywh([q.clip.x * scale, q.clip.y * scale, q.clip.w * scale, q.clip.h * scale]);
    let (w, h) = (rect.r - rect.l, rect.b - rect.t);
    // As the shader has them: the radius at most half the shorter side, and a
    // translucent border mixed into the fill across its width.
    let radius = (q.radius * scale).min(w * 0.5).min(h * 0.5).max(0.0);
    let translucent_border = match &q.border_gradient {
        Some(g) => !g.is_opaque(),
        None => q.border_color.0[3] < 255,
    };
    let border = if q.border_width > 0.0 && translucent_border { q.border_width * scale } else { 0.0 };
    let (side, corner) = (border, radius.max(border));
    // How far in from each side (top, right, bottom, left) its corners reach:
    // the one radius all round, or, for corners of their own, each side's
    // deepest, which the shader also keeps within half the rect.
    let reach = match &q.corners {
        // (A gradient border's shader draws them all with the one radius.)
        Some(c) if q.inset.is_none() && q.border_gradient.is_none() => {
            let c = c.get().map(|[x, y]| [(x * scale).clamp(0.0, w * 0.5), (y * scale).clamp(0.0, h * 0.5)]);
            [c[0][1].max(c[1][1]), c[1][0].max(c[2][0]), c[2][1].max(c[3][1]), c[0][0].max(c[3][0])]
                .map(|r| r.max(border))
        }
        _ => [corner; 4],
    };
    let within = clip.intersect(screen);
    let across = Px { l: rect.l + side, t: rect.t + reach[0], r: rect.r - side, b: rect.b - reach[2] };
    let down = Px { l: rect.l + reach[3], t: rect.t + side, r: rect.r - reach[1], b: rect.b - side };
    let keep = |p: Px| Some(p.intersect(&within).inner_pixels()).filter(|p| !p.is_empty());
    if reach.iter().all(|&r| r == side) {
        // Square corners: the two are the same.
        [keep(across), None]
    } else {
        [keep(across), keep(down)]
    }
}

/// What quad `q` would draw on, in physical pixels: its rect and the shader's
/// one-pixel anti-aliasing pad around it, within its clip and the target.
pub fn extent(q: &QuadItem, scale: f32, screen: &Px) -> Px {
    let pad = 1.0;
    let rect = Px::xywh([
        q.rect.x * scale - pad,
        q.rect.y * scale - pad,
        q.rect.w * scale + 2.0 * pad,
        q.rect.h * scale + 2.0 * pad,
    ]);
    let clip = Px::xywh([q.clip.x * scale, q.clip.y * scale, q.clip.w * scale, q.clip.h * scale]);
    rect.intersect(&clip).intersect(screen)
}

/// Cut `hole` out of `pieces`: each piece it overlaps becomes the up to four
/// pieces around it. Returns false, leaving `pieces` as they were, if that would
/// make more than [`MAX_PIECES`].
pub fn subtract(pieces: &mut Vec<Px>, hole: &Px) -> bool {
    if hole.is_empty() || !pieces.iter().any(|p| !p.intersect(hole).is_empty()) {
        return true;
    }
    let mut out = Vec::with_capacity(pieces.len() + 4);
    for p in pieces.iter() {
        let o = p.intersect(hole);
        if o.is_empty() {
            out.push(*p);
            continue;
        }
        // Above and below the hole, full width; beside it, between those.
        let parts = [
            Px { b: o.t, ..*p },
            Px { t: o.b, ..*p },
            Px { t: o.t, b: o.b, r: o.l, ..*p },
            Px { t: o.t, b: o.b, l: o.r, ..*p },
        ];
        out.extend(parts.into_iter().filter(|q| !q.is_empty()));
    }
    if out.len() > MAX_PIECES {
        return false;
    }
    *pieces = out;
    true
}

/// Occluders found so far, walking from the frontmost quad back.
///
/// They're kept largest first, and cut out in that order: a window's body before
/// the buttons in it. Cut in the order they're found (front first), a window full
/// of small buttons left its background, and the backdrop, in too many pieces to
/// cut the window's own body out of them.
#[derive(Default)]
pub struct Cover {
    holes: Vec<Px>,
}

impl Cover {
    /// What of `extent` these occluders leave showing.
    pub fn visible(&self, extent: Px) -> Vec<Px> {
        let mut pieces = if extent.is_empty() { Vec::new() } else { vec![extent] };
        for hole in &self.holes {
            if pieces.is_empty() {
                break;
            }
            // Past the limit this hole is left uncut, but smaller ones may still fit.
            subtract(&mut pieces, hole);
        }
        pieces
    }

    /// Add quad `q`'s opaque part as an occluder of everything drawn before it.
    pub fn add(&mut self, q: &QuadItem, scale: f32, screen: &Px) {
        for hole in opaque(q, scale, screen).into_iter().flatten() {
            let at = self.holes.partition_point(|h| h.area() >= hole.area());
            self.holes.insert(at, hole);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Rect, Rgba};

    const SCREEN: Px = Px { l: 0.0, t: 0.0, r: 1000.0, b: 1000.0 };

    fn quad(x: f32, y: f32, w: f32, h: f32) -> QuadItem {
        QuadItem {
            rect: Rect { x, y, w, h },
            color: Rgba([10, 20, 30, 255]),
            border_color: Rgba([0, 0, 0, 0]),
            border_width: 0.0,
            radius: 0.0,
            clip: Rect { x: -1e4, y: -1e4, w: 2e4, h: 2e4 },
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }

    /// An ellipse (CSS's `border-radius: 50%`) covers less than the one
    /// radius would say, clamped to half its height: a stadium, whose flat
    /// bottom would hide what shows below the ellipse's curve.
    #[test]
    fn exact_corners_cover_only_what_they_fill() {
        let screen = Px { l: 0.0, t: 0.0, r: 1000.0, b: 1000.0 };
        let ellipse = QuadItem {
            radius: 83.0,
            corners: Some(crate::scene::Radii::new([[83.0, 53.0]; 4])),
            ..quad(16.0, 264.0, 166.0, 106.0)
        };
        let parts: Vec<Px> = opaque(&ellipse, 1.0, &screen).into_iter().flatten().collect();
        // Beside its bottom, under the curve: not covered.
        let at =
            |parts: &[Px], x: f32, y: f32| parts.iter().any(|p| p.l <= x && x < p.r && p.t <= y && y < p.b);
        assert!(!at(&parts, 70.0, 368.0));
        // Corners of their own: in from each side as far as its deepest.
        let differing = QuadItem {
            radius: 30.0,
            corners: Some(crate::scene::Radii::new([[30.0, 10.0], [0.0, 0.0], [5.0, 20.0], [0.0, 0.0]])),
            ..quad(0.0, 0.0, 100.0, 100.0)
        };
        let [a, b] = opaque(&differing, 1.0, &screen);
        assert_eq!(a, Some(Px { l: 0.0, t: 10.0, r: 100.0, b: 80.0 }));
        assert_eq!(b, Some(Px { l: 30.0, t: 0.0, r: 95.0, b: 100.0 }));
    }

    fn area(pieces: &[Px]) -> f64 {
        pieces.iter().map(Px::area).sum()
    }

    #[test]
    fn a_square_opaque_quad_hides_its_whole_pixels() {
        let [a, b] = opaque(&quad(10.0, 20.0, 100.0, 50.0), 1.0, &SCREEN);
        assert_eq!(a, Some(Px { l: 10.0, t: 20.0, r: 110.0, b: 70.0 }));
        assert_eq!(b, None);
        // Off the pixel grid, only the pixels it covers whole.
        let [a, _] = opaque(&quad(10.5, 20.25, 100.0, 50.0), 1.0, &SCREEN);
        assert_eq!(a, Some(Px { l: 11.0, t: 21.0, r: 110.0, b: 70.0 }));
        // At 2x, in physical pixels.
        let [a, _] = opaque(&quad(10.0, 20.0, 100.0, 50.0), 2.0, &SCREEN);
        assert_eq!(a, Some(Px { l: 20.0, t: 40.0, r: 220.0, b: 140.0 }));
    }

    #[test]
    fn translucent_quads_hide_nothing() {
        let mut q = quad(0.0, 0.0, 100.0, 100.0);
        q.color = Rgba([0, 0, 0, 254]);
        assert_eq!(opaque(&q, 1.0, &SCREEN), [None, None]);
    }

    #[test]
    fn a_shadow_hides_nothing_however_solid_its_colour() {
        let mut q = quad(0.0, 0.0, 400.0, 300.0);
        q.color = Rgba([0, 0, 0, 255]);
        q.blur = 24.0;
        assert_eq!(opaque(&q, 1.0, &SCREEN), [None, None]);
        // It still draws (on all of its rect), so it's damage and needs drawing.
        assert!(!extent(&q, 1.0, &SCREEN).is_empty());
    }

    #[test]
    fn a_rounded_quad_hides_a_cross_clear_of_its_corners() {
        let mut q = quad(0.0, 0.0, 100.0, 60.0);
        q.radius = 8.0;
        let [a, b] = opaque(&q, 1.0, &SCREEN);
        assert_eq!(a, Some(Px { l: 0.0, t: 8.0, r: 100.0, b: 52.0 }));
        assert_eq!(b, Some(Px { l: 8.0, t: 0.0, r: 92.0, b: 60.0 }));
        // A corner pixel is in neither.
        let corner = Px { l: 0.0, t: 0.0, r: 1.0, b: 1.0 };
        assert!([a, b].iter().flatten().all(|p| p.intersect(&corner).is_empty()));
    }

    #[test]
    fn a_translucent_border_is_left_out_but_an_opaque_one_hides_too() {
        let mut q = quad(0.0, 0.0, 100.0, 60.0);
        q.border_width = 2.0;
        q.border_color = Rgba([0, 0, 0, 128]);
        assert_eq!(opaque(&q, 1.0, &SCREEN)[0], Some(Px { l: 2.0, t: 2.0, r: 98.0, b: 58.0 }));
        q.border_color = Rgba([0, 0, 0, 255]);
        assert_eq!(opaque(&q, 1.0, &SCREEN)[0], Some(Px { l: 0.0, t: 0.0, r: 100.0, b: 60.0 }));
    }

    #[test]
    fn a_border_gradient_with_a_translucent_stop_is_left_out() {
        use crate::scene::{BorderGradient, BorderMode, Gradient};
        let mut q = quad(0.0, 0.0, 100.0, 60.0);
        q.border_width = 2.0;
        // Its border_color is transparent, but the gradient is what's drawn.
        let border = |colors: &[Rgba]| BorderGradient {
            gradient: Gradient::new(colors, None, 90.0).unwrap(),
            mode: BorderMode::Layered,
        };
        q.border_gradient = Some(border(&[Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255])]));
        assert_eq!(opaque(&q, 1.0, &SCREEN)[0], Some(Px { l: 0.0, t: 0.0, r: 100.0, b: 60.0 }));
        q.border_gradient = Some(border(&[Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 254])]));
        assert_eq!(opaque(&q, 1.0, &SCREEN)[0], Some(Px { l: 2.0, t: 2.0, r: 98.0, b: 58.0 }));
    }

    #[test]
    fn only_what_shows_through_the_clip_hides() {
        let mut q = quad(0.0, 0.0, 100.0, 100.0);
        q.clip = Rect { x: 20.0, y: 30.0, w: 10.5, h: 10.0 };
        assert_eq!(opaque(&q, 1.0, &SCREEN)[0], Some(Px { l: 20.0, t: 30.0, r: 30.0, b: 40.0 }));
    }

    #[test]
    fn a_hole_in_the_middle_leaves_four_pieces_that_tile_the_rest() {
        let mut pieces = vec![Px { l: 0.0, t: 0.0, r: 100.0, b: 100.0 }];
        assert!(subtract(&mut pieces, &Px { l: 20.0, t: 30.0, r: 60.0, b: 70.0 }));
        assert_eq!(pieces.len(), 4);
        assert_eq!(area(&pieces), 100.0 * 100.0 - 40.0 * 40.0);
        for (i, a) in pieces.iter().enumerate() {
            for b in &pieces[i + 1..] {
                assert!(a.intersect(b).is_empty(), "{a:?} overlaps {b:?}");
            }
        }
        // Covered whole: nothing left.
        assert!(subtract(&mut pieces, &Px { l: -5.0, t: -5.0, r: 105.0, b: 105.0 }));
        assert!(pieces.is_empty());
    }

    #[test]
    fn too_many_pieces_leaves_the_quad_as_it_was() {
        let mut pieces = vec![Px { l: 0.0, t: 0.0, r: 1000.0, b: 10.0 }];
        let mut x = 0.0;
        while subtract(&mut pieces, &Px { l: x + 1.0, t: 2.0, r: x + 2.0, b: 8.0 }) {
            x += 3.0;
            assert!(pieces.len() <= MAX_PIECES);
        }
        assert!(pieces.len() <= MAX_PIECES && pieces.len() > MAX_PIECES - 4);
    }

    #[test]
    fn a_window_full_of_buttons_still_hides_the_backdrop_under_it() {
        // Twenty rounded buttons in a window: drawn in front of it, so found first.
        let window = quad(100.0, 100.0, 400.0, 600.0);
        let mut cover = Cover::default();
        for i in 0..20 {
            let mut button = quad(120.0, 110.0 + i as f32 * 28.0, 200.0, 24.0);
            button.radius = 4.0;
            cover.add(&button, 1.0, &SCREEN);
        }
        // The window's own background shows between the buttons, cut up as far as
        // the limit allows.
        let shown = cover.visible(extent(&window, 1.0, &SCREEN));
        assert!(shown.len() <= MAX_PIECES);
        assert!(area(&shown) < extent(&window, 1.0, &SCREEN).area());
        // And the backdrop doesn't show under the window at all.
        cover.add(&window, 1.0, &SCREEN);
        let backdrop = cover.visible(SCREEN);
        assert_eq!(area(&backdrop), SCREEN.area() - 400.0 * 600.0);
    }

    #[test]
    fn a_window_hides_what_is_under_it_but_not_its_own_rounded_corners() {
        // A window over the backdrop, a pane inside it.
        let mut window = quad(100.0, 100.0, 400.0, 300.0);
        window.radius = 10.0;
        let pane = quad(110.0, 140.0, 380.0, 250.0);
        let mut cover = Cover::default();
        cover.add(&pane, 1.0, &SCREEN);
        // The window shows only around the pane.
        let shown = cover.visible(extent(&window, 1.0, &SCREEN));
        assert_eq!(area(&shown), 402.0 * 302.0 - 380.0 * 250.0);
        cover.add(&window, 1.0, &SCREEN);
        // The backdrop, under both, shows everywhere but the window's cross.
        let backdrop = cover.visible(SCREEN);
        let hidden = SCREEN.area() - area(&backdrop);
        assert_eq!(hidden, 400.0 * 300.0 - 4.0 * 10.0 * 10.0);
    }
}
