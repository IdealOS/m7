//! Affine transforms on groups: rotated, scaled and skewed parts of a scene, as
//! a slide editor or a drawing app needs.
//!
//! A group's transform comes from its props, all numbers so a `transition` can
//! move them like `x` and `y`:
//!
//! - `rotate`: degrees, clockwise (the screen's y runs down).
//! - `scale`, and `scale_x` and `scale_y` on top of it.
//! - `skew_x` and `skew_y`: degrees.
//! - `origin_x` and `origin_y`: the point it turns and scales about, as a
//!   fraction of the group's size. The middle (0.5, 0.5) unless set.
//!
//! Its children are laid out and drawn as if it had none, then mapped through
//! it, and through every transformed group above it ([`Affine::then`]). Layout
//! doesn't see transforms: a turned group takes the room it would unturned, as
//! with CSS transforms.

use serde_json::Value;

use protocol::Props;

use crate::scene::Rect;

/// A 2D affine map: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Affine {
    fn default() -> Affine {
        Affine::IDENTITY
    }
}

/// The props that make up a group's transform.
pub const PROPS: [&str; 8] =
    ["rotate", "scale", "scale_x", "scale_y", "skew_x", "skew_y", "origin_x", "origin_y"];

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(x: f32, y: f32) -> Affine {
        Affine { e: x, f: y, ..Affine::IDENTITY }
    }

    pub fn scale(sx: f32, sy: f32) -> Affine {
        Affine { a: sx, d: sy, ..Affine::IDENTITY }
    }

    /// Clockwise on screen by `degrees`.
    pub fn rotate(degrees: f32) -> Affine {
        let (s, c) = degrees.to_radians().sin_cos();
        Affine { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }

    pub fn skew(x_degrees: f32, y_degrees: f32) -> Affine {
        Affine { c: x_degrees.to_radians().tan(), b: y_degrees.to_radians().tan(), ..Affine::IDENTITY }
    }

    /// This map, then `outer`: as a child's transform composes with its parent's.
    pub fn then(&self, outer: &Affine) -> Affine {
        let o = outer;
        Affine {
            a: o.a * self.a + o.c * self.b,
            b: o.b * self.a + o.d * self.b,
            c: o.a * self.c + o.c * self.d,
            d: o.b * self.c + o.d * self.d,
            e: o.a * self.e + o.c * self.f + o.e,
            f: o.b * self.e + o.d * self.f + o.f,
        }
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// The map back, if there is one (a group scaled to nothing has none).
    pub fn inverse(&self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Affine { a, b, c, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) })
    }

    pub fn is_identity(&self) -> bool {
        *self == Affine::IDENTITY
    }

    /// Only moves things: a rectangle stays an upright rectangle the same size.
    pub fn is_translation(&self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
    }

    /// The upright box round `r` once mapped.
    pub fn bounds(&self, r: Rect) -> Rect {
        let pts = [
            self.apply(r.x, r.y),
            self.apply(r.x + r.w, r.y),
            self.apply(r.x, r.y + r.h),
            self.apply(r.x + r.w, r.y + r.h),
        ];
        let (mut l, mut t, mut rr, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in pts {
            l = l.min(x);
            t = t.min(y);
            rr = rr.max(x);
            b = b.max(y);
        }
        Rect { x: l, y: t, w: rr - l, h: b - t }
    }

    /// How much it stretches lengths, at least and at most: the 2x2 part's
    /// singular values.
    pub fn stretch(&self) -> (f32, f32) {
        let (a, b, c, d) = (self.a, self.b, self.c, self.d);
        let s = a * a + b * b + c * c + d * d;
        let det = (a * d - b * c).abs();
        let root = (s * s - 4.0 * det * det).max(0.0).sqrt();
        (((s - root) / 2.0).max(0.0).sqrt(), ((s + root) / 2.0).sqrt())
    }

    /// The same map in physical pixels, at display `scale`.
    pub fn physical(&self, scale: f32) -> Affine {
        Affine { e: self.e * scale, f: self.f * scale, ..*self }
    }

    /// A group's own transform from its props, about its rectangle `rect` (where
    /// it's drawn, before any transform): `None` if it has none.
    pub fn of(p: &Props, rect: Rect) -> Option<Affine> {
        let num = |k: &str, default: f32| p.get(k).and_then(Value::as_f64).map_or(default, |v| v as f32);
        if !PROPS[..6].iter().any(|k| p.contains_key(*k)) {
            return None;
        }
        let s = num("scale", 1.0);
        let (sx, sy) = (s * num("scale_x", 1.0), s * num("scale_y", 1.0));
        let (rot, kx, ky) = (num("rotate", 0.0), num("skew_x", 0.0), num("skew_y", 0.0));
        if rot == 0.0 && kx == 0.0 && ky == 0.0 && sx == 1.0 && sy == 1.0 {
            return None;
        }
        let (ox, oy) = (rect.x + rect.w * num("origin_x", 0.5), rect.y + rect.h * num("origin_y", 0.5));
        Some(
            Affine::translate(-ox, -oy)
                .then(&Affine::scale(sx, sy))
                .then(&Affine::skew(kx, ky))
                .then(&Affine::rotate(rot))
                .then(&Affine::translate(ox, oy)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn rotating_turns_clockwise_on_screen_about_the_middle() {
        let r = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let m = Affine::of(&props(json!({"rotate": 90})), r).unwrap();
        // The top left corner swings round to the top right of the turned box.
        assert!(near(m.apply(0.0, 0.0), (75.0, -25.0)), "{:?}", m.apply(0.0, 0.0));
        assert!(near(m.apply(50.0, 25.0), (50.0, 25.0)), "the middle stays put");
    }

    #[test]
    fn scaling_is_about_the_origin_asked_for() {
        let r = Rect { x: 10.0, y: 10.0, w: 100.0, h: 100.0 };
        let m = Affine::of(&props(json!({"scale": 2, "origin_x": 0, "origin_y": 0})), r).unwrap();
        assert!(near(m.apply(10.0, 10.0), (10.0, 10.0)));
        assert!(near(m.apply(60.0, 10.0), (110.0, 10.0)));
        let m = Affine::of(&props(json!({"scale": 2, "scale_y": 0.5})), r).unwrap();
        assert!(near(m.apply(110.0, 110.0), (160.0, 110.0)), "{:?}", m.apply(110.0, 110.0));
    }

    #[test]
    fn no_transform_props_or_ones_that_do_nothing_give_none() {
        let r = Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 };
        assert_eq!(Affine::of(&props(json!({"x": 5})), r), None);
        assert_eq!(Affine::of(&props(json!({"rotate": 0, "scale": 1})), r), None);
        assert_eq!(Affine::of(&props(json!({"origin_x": 0})), r), None);
    }

    #[test]
    fn the_inverse_undoes_it_and_composing_nests() {
        let m = Affine::rotate(30.0).then(&Affine::skew(10.0, 0.0)).then(&Affine::translate(5.0, 7.0));
        let back = m.inverse().unwrap();
        let (x, y) = m.apply(3.0, -4.0);
        assert!(near(back.apply(x, y), (3.0, -4.0)));
        // A child's map then its parent's.
        let child = Affine::translate(1.0, 0.0);
        let parent = Affine::scale(2.0, 2.0);
        assert!(near(child.then(&parent).apply(0.0, 0.0), (2.0, 0.0)));
        assert_eq!(Affine::scale(0.0, 1.0).inverse(), None);
    }

    #[test]
    fn bounds_hold_the_turned_corners() {
        let r = Rect { x: -1.0, y: -1.0, w: 2.0, h: 2.0 };
        let b = Affine::rotate(45.0).bounds(r);
        let half = 2f32.sqrt();
        assert!((b.x + half).abs() < 1e-4 && (b.w - 2.0 * half).abs() < 1e-4, "{b:?}");
    }

    #[test]
    fn stretch_is_the_least_and_most_a_length_grows() {
        let (lo, hi) = Affine::scale(2.0, 0.5).then(&Affine::rotate(33.0)).stretch();
        assert!((lo - 0.5).abs() < 1e-4 && (hi - 2.0).abs() < 1e-4, "{lo} {hi}");
    }
}
