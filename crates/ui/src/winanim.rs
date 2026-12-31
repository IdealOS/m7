//! How whole windows animate (see [`crate::scene::Effect`]): fading and growing in
//! when one opens, fading and shrinking away when one closes, shrinking into its
//! entry in the top bar when it's minimized and growing back out when it's
//! restored, and zooming to its new size when it's maximized or put back. With
//! reduce motion on, each is a short crossfade instead, with no scaling or
//! movement: movement is what causes discomfort, and a fade still says something
//! opened, closed or changed size.
//!
//! Minimizing can instead pour the window into its entry, as macOS's genie effect
//! does (the `appearance.minimize_effect` setting, see [`MinimizeEffect`]): its
//! buffer is drawn as a grid of quads whose corners [`genie`] moves, in the
//! composite's vertex shader (`vs_genie` in composite.wgsl, which does the same
//! sums).
//!
//! On a display with planes, a window opening or closing goes on one (see
//! [`WindowAnim::plane`] and [`crate::overlay::take_window`]): it's drawn once, and
//! the display fades and scales it. The others stay on the GPU (#380). Minimizing
//! and restoring move under the top bar, where the window drops off its plane and
//! has to be drawn again partway, which made them less smooth on the Pi. Zooming
//! has two pictures of the window over each other, of which a plane could take only
//! the top one, and ends against the top bar too.
//!
//! To see them frame by frame (a screenshot mid-animation), set
//! `IDEALOS_SLOW_ANIMATIONS` to how many times slower they should run, as macOS's
//! slow motion does.

use std::sync::OnceLock;
use std::time::Duration;

use crate::anim::{Ease, WINDOW_CLOSE, WINDOW_FADE, WINDOW_GENIE, WINDOW_MINIMIZE, WINDOW_OPEN, WINDOW_ZOOM};
use crate::scene::{Genie, Rect, Toward, WindowAnim};

/// How a window minimizes into its entry in the top bar, and grows back out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinimizeEffect {
    /// Shrinks into it, fading.
    #[default]
    Scale,
    /// Narrows toward it and pours in (macOS's genie).
    Genie,
}

impl MinimizeEffect {
    /// The `appearance.minimize_effect` setting's value: `"genie"`, or anything
    /// else (no setting too) for [`MinimizeEffect::Scale`].
    pub fn from_setting(value: Option<&serde_json::Value>) -> MinimizeEffect {
        match value.and_then(serde_json::Value::as_str) {
            Some("genie") => MinimizeEffect::Genie,
            _ => MinimizeEffect::Scale,
        }
    }
}

/// How big a window starts when it opens, and ends when it closes.
pub const OPEN_SCALE: f32 = 0.95;

/// `d`, slowed down by `IDEALOS_SLOW_ANIMATIONS` (1 to 100 times), if it's set.
fn slowed(d: Duration) -> Duration {
    static FACTOR: OnceLock<f32> = OnceLock::new();
    let factor = FACTOR.get_or_init(|| {
        std::env::var("IDEALOS_SLOW_ANIMATIONS")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|f| f.is_finite())
            .map_or(1.0, |f| f.clamp(1.0, 100.0))
    });
    d.mul_f32(*factor)
}

/// A crossfade, from opacity `from` to `to`, on the GPU.
fn fade(from: f32, to: f32) -> WindowAnim {
    WindowAnim {
        opacity: (from, to),
        morph: (0.0, 0.0),
        toward: Toward::Scale(1.0),
        duration: slowed(WINDOW_FADE),
        ease: Ease::Out,
        plane: false,
    }
}

/// A window opening (once its app's first frame is in).
pub fn open(reduce_motion: bool) -> WindowAnim {
    if reduce_motion {
        return WindowAnim { plane: true, ..fade(0.0, 1.0) };
    }
    WindowAnim {
        opacity: (0.0, 1.0),
        morph: (1.0, 0.0),
        toward: Toward::Scale(OPEN_SCALE),
        duration: slowed(WINDOW_OPEN),
        ease: Ease::Out,
        plane: true,
    }
}

/// A closed window's ghost going away.
pub fn close(reduce_motion: bool) -> WindowAnim {
    if reduce_motion {
        return WindowAnim { plane: true, ..fade(1.0, 0.0) };
    }
    WindowAnim {
        opacity: (1.0, 0.0),
        morph: (0.0, 1.0),
        toward: Toward::Scale(OPEN_SCALE),
        duration: slowed(WINDOW_CLOSE),
        ease: Ease::Out,
        plane: true,
    }
}

/// A minimized window's ghost shrinking (or, with [`MinimizeEffect::Genie`],
/// pouring) into its `entry`; without one, shrinking to nothing where it is.
pub fn minimize(reduce_motion: bool, how: MinimizeEffect, entry: Option<Rect>) -> WindowAnim {
    if reduce_motion {
        return fade(1.0, 0.0);
    }
    if let (MinimizeEffect::Genie, Some(entry)) = (how, entry) {
        // Opaque throughout: it fades only as it lands (see `genie_opacity`).
        return WindowAnim {
            opacity: (1.0, 1.0),
            morph: (0.0, 1.0),
            toward: Toward::Genie(entry),
            duration: slowed(WINDOW_GENIE),
            // Its phases ease themselves (see `genie`): easing time too would
            // crowd it all into the middle.
            ease: Ease::Linear,
            plane: false,
        };
    }
    WindowAnim {
        opacity: (1.0, 0.0),
        morph: (0.0, 1.0),
        toward: entry.map_or(Toward::Scale(0.0), Toward::Rect),
        duration: slowed(WINDOW_MINIMIZE),
        ease: Ease::InOut,
        plane: false,
    }
}

/// A restored window growing (or pouring) back out of its `entry`: minimizing
/// played backwards.
pub fn restore(reduce_motion: bool, how: MinimizeEffect, entry: Option<Rect>) -> WindowAnim {
    if reduce_motion {
        return fade(0.0, 1.0);
    }
    let out = minimize(false, how, entry);
    WindowAnim { opacity: (out.opacity.1, out.opacity.0), morph: (1.0, 0.0), ..out }
}

/// How much of the genie's way the window narrows over (it's narrowest by then),
/// and where it starts sliding into the entry: the two overlap, so it never stops.
const GENIE_SQUEEZE: (f32, f32) = (0.0, 0.45);
const GENIE_SLIDE: (f32, f32) = (0.2, 1.0);
/// How far behind the rows nearest the entry the farthest row slides in, as a
/// share of the slide: the near edge leads, and the rest pours in after it.
const GENIE_LAG: f32 = 0.6;

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// Where the genie effect draws point (`x`, `y`) of a window whose frame is
/// `frame`, `g.t` of the way into its entry `g.into` (logical pixels, though the
/// sums work in any one unit). At 0 every point stays put; at 1 the frame fills
/// the entry. On the way, the window's edge nearest the entry narrows toward the
/// entry's width while the far edge keeps the window's, the sides curving between
/// (a smoothstep of how far each row is from the entry), and the rows then slide
/// into the entry, the nearest first. Points outside the frame (its shadow) go
/// along with the edge they're beside. composite.wgsl's `genie` does the same.
pub fn genie(frame: Rect, g: Genie, (x, y): (f32, f32)) -> (f32, f32) {
    let (f, d) = (frame, g.into);
    let squeeze = smoothstep(GENIE_SQUEEZE.0, GENIE_SQUEEZE.1, g.t);
    let slide = smoothstep(GENIE_SLIDE.0, GENIE_SLIDE.1, g.t);
    // The entry is above the window (the top bar's) or below it.
    let down = d.y + d.h / 2.0 > f.y + f.h / 2.0;
    let vy = (y - f.y) / f.h.max(1e-3);
    // 0 at the edge nearest the entry, 1 at the far one.
    let v = if down { 1.0 - vy } else { vy };
    let s = (slide * (1.0 + GENIE_LAG) - GENIE_LAG * v).clamp(0.0, 1.0);
    let y = mix(y, d.y + vy * d.h, s);
    // How far the row now is from the entry: 0 at the entry's edge nearest the
    // window, 1 at where the window's far edge started.
    let (near, far) = if down { (d.y, f.y) } else { (d.y + d.h, f.y + f.h) };
    let span = far - near;
    let span = if span.abs() < 1.0 { if down { -1.0 } else { 1.0 } } else { span };
    let k = smoothstep(0.0, 1.0, (y - near) / span);
    let left = mix(f.x, mix(d.x, f.x, k), squeeze);
    let right = mix(f.x + f.w, mix(d.x + d.w, f.x + f.w, k), squeeze);
    let u = (x - f.x) / f.w.max(1e-3);
    (mix(left, right, u), y)
}

/// How many quads a side the genie's grid has: enough for smooth sides on a
/// 1080p window, few enough that the Pi's GPU doesn't notice (1,536 vertices).
pub const GENIE_GRID: u32 = 16;

/// The box around rectangle `r` of a window (frame `frame`) bent by the genie
/// effect: exact for the grid the composite draws `r` as, since a row's points
/// lie between its ends and a column's ys depend on the row alone, so the grid's
/// edges reach as far as any of it.
pub fn genie_bounds(frame: Rect, g: Genie, r: Rect) -> Rect {
    let n = GENIE_GRID;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut take = |p: (f32, f32)| {
        let (x, y) = genie(frame, g, p);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    };
    for i in 0..=n {
        let k = i as f32 / n as f32;
        take((r.x + r.w * k, r.y));
        take((r.x + r.w * k, r.y + r.h));
        take((r.x, r.y + r.h * k));
        take((r.x + r.w, r.y + r.h * k));
    }
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

/// How opaque a window is `t` of the way into its entry by the genie: whole until
/// it's nearly in, then fading as it lands.
pub fn genie_opacity(t: f32) -> f32 {
    1.0 - smoothstep(0.8, 1.0, t)
}

/// A window maximized or put back, from frame `from` to `to` on screen: its
/// snapshot from before (see [`crate::scene::Scene::snapshot`]), drawn above it,
/// grows or shrinks from `from` to `to` while fading out, and the window, laid
/// out at its new size, is drawn from `from` to `to` alike underneath, so the
/// old look crossfades into the new as both move. Returns the snapshot's
/// animation, then the window's, if it has one: with reduce motion the
/// snapshot just fades out where it was, over the window in its new place.
pub fn zoom(reduce_motion: bool, from: Rect, to: Rect) -> (WindowAnim, Option<WindowAnim>) {
    if reduce_motion {
        return (fade(1.0, 0.0), None);
    }
    let snapshot = WindowAnim {
        opacity: (1.0, 0.0),
        morph: (0.0, 1.0),
        toward: Toward::Rect(to),
        duration: slowed(WINDOW_ZOOM),
        ease: Ease::InOut,
        plane: false,
    };
    let window =
        WindowAnim { opacity: (1.0, 1.0), morph: (1.0, 0.0), toward: Toward::Rect(from), ..snapshot };
    (snapshot, Some(window))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #380: planes made minimizing less smooth, and helped opening and closing.
    #[test]
    fn only_opening_and_closing_go_on_a_display_plane() {
        let rect = Rect { x: 10.0, y: 3.0, w: 120.0, h: 24.0 };
        for reduce in [false, true] {
            assert!(open(reduce).plane && close(reduce).plane, "reduce motion {reduce}");
            for how in [MinimizeEffect::Scale, MinimizeEffect::Genie] {
                for entry in [None, Some(rect)] {
                    assert!(!minimize(reduce, how, entry).plane, "{how:?} {entry:?} {reduce}");
                    assert!(!restore(reduce, how, entry).plane, "{how:?} {entry:?} {reduce}");
                }
            }
            let (snapshot, window) = zoom(reduce, rect, Rect { w: 400.0, ..rect });
            assert!(!snapshot.plane && !window.is_some_and(|w| w.plane), "reduce motion {reduce}");
        }
    }

    #[test]
    fn reduce_motion_makes_every_window_animation_a_short_fade_in_place() {
        let rect = Rect { x: 10.0, y: 3.0, w: 120.0, h: 24.0 };
        let entry = Some(rect);
        let genie = MinimizeEffect::Genie;
        for a in [open(true), close(true), minimize(true, genie, entry), restore(true, genie, entry)] {
            assert_eq!(a.morph, (0.0, 0.0), "no movement or scaling");
            assert_eq!(a.duration, WINDOW_FADE);
            assert_ne!(a.opacity.0, a.opacity.1, "but a fade");
        }
        let (snapshot, window) = zoom(true, rect, Rect { w: 400.0, ..rect });
        assert_eq!((snapshot.morph, snapshot.duration, window), ((0.0, 0.0), WINDOW_FADE, None));
        assert_eq!(open(false).opacity, (0.0, 1.0));
        assert_eq!(close(false).opacity, (1.0, 0.0));
        assert_eq!(restore(false, MinimizeEffect::Scale, entry).toward, Toward::Rect(rect));
    }

    const FRAME: Rect = Rect { x: 100.0, y: 200.0, w: 400.0, h: 300.0 };
    const ENTRY: Rect = Rect { x: 600.0, y: 3.0, w: 120.0, h: 24.0 };

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    #[test]
    fn the_genie_starts_as_the_window_and_ends_as_its_entry() {
        let corners = |r: Rect| [(r.x, r.y), (r.x + r.w, r.y), (r.x, r.y + r.h), (r.x + r.w, r.y + r.h)];
        for (a, b) in corners(FRAME).into_iter().zip(corners(FRAME)) {
            assert!(near(genie(FRAME, Genie { into: ENTRY, t: 0.0 }, a), b));
        }
        for (a, b) in corners(FRAME).into_iter().zip(corners(ENTRY)) {
            assert!(near(genie(FRAME, Genie { into: ENTRY, t: 1.0 }, a), b), "{a:?} into {b:?}");
        }
        // An entry below the window (a dock's) works alike.
        let below = Rect { y: 700.0, ..ENTRY };
        for (a, b) in corners(FRAME).into_iter().zip(corners(below)) {
            assert!(near(genie(FRAME, Genie { into: below, t: 1.0 }, a), b));
        }
    }

    #[test]
    fn halfway_the_genies_near_edge_is_narrow_and_its_far_edge_wide() {
        let g = Genie { into: ENTRY, t: 0.5 };
        let width = |y: f32| genie(FRAME, g, (FRAME.x + FRAME.w, y)).0 - genie(FRAME, g, (FRAME.x, y)).0;
        let (top, bottom) = (width(FRAME.y), width(FRAME.y + FRAME.h));
        assert!(top < FRAME.w * 0.5, "the edge nearest the top bar narrows: {top}");
        assert!(bottom > top * 1.5, "the far edge stays wider: {bottom} vs {top}");
        // Rows lead in order: the top has moved up further than the bottom.
        let up = |y: f32| y - genie(FRAME, g, (FRAME.x, y)).1;
        assert!(up(FRAME.y) > 0.0 && up(FRAME.y) >= up(FRAME.y + FRAME.h) * 0.9);
        // And it heads for the entry: the top edge's middle is right of where it was.
        let mid = genie(FRAME, g, (FRAME.x + FRAME.w / 2.0, FRAME.y)).0;
        assert!(mid > FRAME.x + FRAME.w / 2.0, "{mid}");
    }

    #[test]
    fn the_genies_bounds_hold_every_point_of_its_grid() {
        let r = FRAME.expand(12.0);
        for t in [0.0, 0.2, 0.45, 0.7, 1.0] {
            let g = Genie { into: ENTRY, t };
            let b = genie_bounds(FRAME, g, r).expand(1e-3);
            for i in 0..=GENIE_GRID {
                for j in 0..=GENIE_GRID {
                    let (kx, ky) = (i as f32 / GENIE_GRID as f32, j as f32 / GENIE_GRID as f32);
                    let (x, y) = genie(FRAME, g, (r.x + r.w * kx, r.y + r.h * ky));
                    assert!(x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h, "t {t}: {x},{y} {b:?}");
                }
            }
        }
        assert_eq!(genie_bounds(FRAME, Genie { into: ENTRY, t: 0.0 }, FRAME), FRAME);
    }

    #[test]
    fn genie_minimizes_and_restores_backwards_and_falls_back_without_an_entry() {
        let entry = Some(ENTRY);
        let out = minimize(false, MinimizeEffect::Genie, entry);
        assert_eq!((out.toward, out.morph, out.opacity), (Toward::Genie(ENTRY), (0.0, 1.0), (1.0, 1.0)));
        let back = restore(false, MinimizeEffect::Genie, entry);
        assert_eq!((back.toward, back.morph), (Toward::Genie(ENTRY), (1.0, 0.0)));
        assert_eq!(back.duration, out.duration);
        // No entry to pour into: it shrinks where it is, as Scale does.
        assert_eq!(
            minimize(false, MinimizeEffect::Genie, None),
            minimize(false, MinimizeEffect::Scale, None)
        );
        assert_eq!(genie_opacity(0.0), 1.0);
        assert_eq!(genie_opacity(0.5), 1.0);
        assert_eq!(genie_opacity(1.0), 0.0);
        assert_eq!(MinimizeEffect::from_setting(Some(&serde_json::json!("genie"))), MinimizeEffect::Genie);
        assert_eq!(MinimizeEffect::from_setting(Some(&serde_json::json!("scale"))), MinimizeEffect::Scale);
        assert_eq!(MinimizeEffect::from_setting(None), MinimizeEffect::Scale);
    }
}
