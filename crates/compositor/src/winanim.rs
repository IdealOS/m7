//! How whole windows animate (see [`crate::scene::Effect`]): fading and growing in
//! when one opens, fading and shrinking away when one closes, shrinking into its
//! entry in the top bar when it's minimized and growing back out when it's
//! restored. With reduce motion on, each is a short crossfade instead, with no
//! scaling or movement: movement is what causes discomfort, and a fade still says
//! something opened or closed.
//!
//! To see them frame by frame (a screenshot mid-animation), set
//! `IDEALOS_SLOW_ANIMATIONS` to how many times slower they should run, as macOS's
//! slow motion does.

use std::sync::OnceLock;
use std::time::Duration;

use crate::anim::{Ease, WINDOW_CLOSE, WINDOW_FADE, WINDOW_MINIMIZE, WINDOW_OPEN};
use crate::scene::{Rect, Toward, WindowAnim};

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

/// A crossfade, from opacity `from` to `to`.
fn fade(from: f32, to: f32) -> WindowAnim {
    WindowAnim {
        opacity: (from, to),
        morph: (0.0, 0.0),
        toward: Toward::Scale(1.0),
        duration: slowed(WINDOW_FADE),
        ease: Ease::Out,
    }
}

/// A window opening (once its app's first frame is in).
pub fn open(reduce_motion: bool) -> WindowAnim {
    if reduce_motion {
        return fade(0.0, 1.0);
    }
    WindowAnim {
        opacity: (0.0, 1.0),
        morph: (1.0, 0.0),
        toward: Toward::Scale(OPEN_SCALE),
        duration: slowed(WINDOW_OPEN),
        ease: Ease::Out,
    }
}

/// A closed window's ghost going away.
pub fn close(reduce_motion: bool) -> WindowAnim {
    if reduce_motion {
        return fade(1.0, 0.0);
    }
    WindowAnim {
        opacity: (1.0, 0.0),
        morph: (0.0, 1.0),
        toward: Toward::Scale(OPEN_SCALE),
        duration: slowed(WINDOW_CLOSE),
        ease: Ease::Out,
    }
}

/// A minimized window's ghost shrinking into its `entry` (or, without one, to
/// nothing where it is).
pub fn minimize(reduce_motion: bool, entry: Option<Rect>) -> WindowAnim {
    if reduce_motion {
        return fade(1.0, 0.0);
    }
    WindowAnim {
        opacity: (1.0, 0.0),
        morph: (0.0, 1.0),
        toward: entry.map_or(Toward::Scale(0.0), Toward::Rect),
        duration: slowed(WINDOW_MINIMIZE),
        ease: Ease::InOut,
    }
}

/// A restored window growing back out of its `entry`.
pub fn restore(reduce_motion: bool, entry: Option<Rect>) -> WindowAnim {
    if reduce_motion {
        return fade(0.0, 1.0);
    }
    WindowAnim { opacity: (0.0, 1.0), morph: (1.0, 0.0), ..minimize(false, entry) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduce_motion_makes_every_window_animation_a_short_fade_in_place() {
        let rect = Rect { x: 10.0, y: 3.0, w: 120.0, h: 24.0 };
        let entry = Some(rect);
        for a in [open(true), close(true), minimize(true, entry), restore(true, entry)] {
            assert_eq!(a.morph, (0.0, 0.0), "no movement or scaling");
            assert_eq!(a.duration, WINDOW_FADE);
            assert_ne!(a.opacity.0, a.opacity.1, "but a fade");
        }
        assert_eq!(open(false).opacity, (0.0, 1.0));
        assert_eq!(close(false).opacity, (1.0, 0.0));
        assert_eq!(restore(false, entry).toward, Toward::Rect(rect));
    }
}
