//! How hard the Pi 4's display controller works to show a set of planes, and whether
//! that's too much (#1312).
//!
//! The controller (HVS) reads every plane again for each line it sends to the monitor,
//! while the monitor waits. A picture shown smaller costs more, not less: at a third of
//! its height, three of its lines are read for one on screen. A controller that falls
//! behind has nothing to send, and the whole monitor can go black.
//!
//! The kernel doesn't stop that. vc4 works out a load, but on the Pi 4 refuses nothing
//! for it, so a test commit passes; and it asks for a clock by the size planes have on
//! screen, not by what's read of them. So it's worked out here, by vc4's own rules: 4
//! pixels a clock copied and 2 scaled, 60% of the sum for one monitor, and a clock held
//! at about the mode's. What differs is that the source's lines count.
//!
//! It's an estimate: nobody has measured where the controller gives up. `--plane-limit`
//! moves the limit, for finding out with someone watching the monitor.

/// The clock the firmware doesn't go below, whatever the driver asks: the Pi 4's
/// default `core_freq_min`.
const FLOOR_HZ: f64 = 200e6;
/// The share of the sum vc4 counts for one monitor (`vc4_core_clock_atomic_check`).
const ONE_MONITOR: f64 = 0.6;
/// How much of the clock a plane may take to come on. One that's on may take it all, so
/// a video being resized near the limit doesn't go back and forth.
const TO_START: f64 = 0.9;

/// A display mode's timing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub clock_hz: f64,
    /// Pixels in a line, shown and in all.
    pub width: u32,
    pub total: u32,
}

impl Timing {
    /// The controller clock vc4 keeps for this mode, whatever the planes: the lower of
    /// what it asks for the two HDMI ports.
    fn held(&self) -> f64 {
        let shown = self.clock_hz * f64::from(self.width) / f64::from(self.total.max(1)) + 8e6;
        shown.max(self.clock_hz * 0.9).min(self.clock_hz).max(FLOOR_HZ)
    }

    fn lines_a_second(&self) -> f64 {
        self.clock_hz / f64::from(self.total.max(1))
    }
}

/// A picture on a plane: the part of it shown, and its size on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub src: (u32, u32),
    pub dest: (u32, u32),
    /// Luma, and chroma of half its size each way, which is always scaled.
    pub video: bool,
}

impl Shown {
    /// An RGB picture.
    pub fn rgb(src: (u32, u32), dest: (u32, u32)) -> Shown {
        Shown { src, dest, video: false }
    }

    /// Clocks for each line on screen that crosses it.
    fn clocks_a_line(&self) -> f64 {
        let part = |(w, h): (f64, f64), scaled: bool| {
            let (dw, dh) = (f64::from(self.dest.0), f64::from(self.dest.1.max(1)));
            if scaled { (w * (h / dh).max(1.0)).max(dw) / 2.0 } else { w / 4.0 }
        };
        let (w, h) = (f64::from(self.src.0), f64::from(self.src.1));
        if self.video {
            part((w, h), true) + part((w / 2.0, h / 2.0), true)
        } else {
            part((w, h), self.src != self.dest)
        }
    }
}

/// What a set of planes takes of the controller's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Load {
    pub needs_hz: f64,
    pub limit_hz: f64,
}

impl Load {
    /// `planes`, as if one line crossed them all. `limit_hz`: instead of the clock vc4
    /// keeps.
    pub fn of(timing: Timing, planes: &[Shown], limit_hz: Option<f64>) -> Load {
        let clocks: f64 = planes.iter().map(Shown::clocks_a_line).sum();
        Load {
            needs_hz: clocks * timing.lines_a_second() * ONE_MONITOR,
            limit_hz: limit_hz.unwrap_or_else(|| timing.held()),
        }
    }

    /// Whether the controller keeps up. `on`: the plane asked about is showing already.
    pub fn fits(&self, on: bool) -> bool {
        self.needs_hz <= self.limit_hz * if on { 1.0 } else { TO_START }
    }
}

impl std::fmt::Display for Load {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.0} MHz of the display's {:.0}", self.needs_hz / 1e6, self.limit_hz / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Pi's monitor: 3440x1440 at 60 Hz.
    const WIDE: Timing = Timing { clock_hz: 319.75e6, width: 3440, total: 3600 };
    const HD: Timing = Timing { clock_hz: 148.5e6, width: 1920, total: 2200 };
    const UHD: Timing = Timing { clock_hz: 594e6, width: 3840, total: 4400 };

    /// A video over the desktop: the background and the frame, each the screen's size.
    fn video(t: Timing, screen: (u32, u32), src: (u32, u32), dest: (u32, u32)) -> Load {
        let desktop = Shown::rgb(screen, screen);
        Load::of(t, &[desktop, desktop, Shown { src, dest, video: true }], None)
    }

    #[test]
    fn a_4k_film_in_a_window_is_too_much() {
        // The film that turned the monitor black (#1312).
        let film = video(WIDE, (3440, 1440), (3840, 1714), (1100, 491));
        assert!(!film.fits(false) && !film.fits(true), "{film}");
        assert!((500e6..600e6).contains(&film.needs_hz), "{film}");
        // The clips tested before it were shrunk as much.
        assert!(!video(WIDE, (3440, 1440), (3840, 2160), (1100, 619)).fits(true));
        // It's as bad on a smaller monitor, where the clock is lower too.
        assert!(!video(HD, (1920, 1080), (3840, 2160), (1100, 619)).fits(true));
    }

    #[test]
    fn a_4k_film_as_big_as_the_screen_is_near_the_limit() {
        let film = video(WIDE, (3440, 1440), (3840, 1714), (3213, 1434));
        assert!(film.fits(true) && !film.fits(false), "{film}");
    }

    #[test]
    fn a_1080p_video_fits_in_a_window_and_full_screen() {
        for (t, screen, full) in [
            (WIDE, (3440, 1440), (2560, 1440)),
            (HD, (1920, 1080), (1920, 1080)),
            (UHD, (3840, 2160), (3840, 2160)),
        ] {
            for dest in [(1100, 619), full] {
                let load = video(t, screen, (1920, 1080), dest);
                assert!(load.fits(false), "{dest:?} on {screen:?}: {load}");
            }
        }
        assert!(video(WIDE, (3440, 1440), (1920, 856), (1100, 491)).fits(false));
    }

    #[test]
    fn a_1080p_video_shrunk_far_is_too_much() {
        let small = video(WIDE, (3440, 1440), (1920, 1080), (480, 270));
        assert!(!small.fits(true), "{small}");
    }

    #[test]
    fn smaller_on_screen_is_more_work() {
        let needs = |h: u32| video(WIDE, (3440, 1440), (1920, 1080), (h * 16 / 9, h)).needs_hz;
        assert!(needs(300) > needs(400) && needs(400) > needs(600));
    }

    #[test]
    fn a_window_and_a_canvas_fit_over_the_desktop() {
        for (t, screen) in [(WIDE, (3440, 1440)), (HD, (1920, 1080)), (UHD, (3840, 2160))] {
            let desktop = Shown::rgb(screen, screen);
            // A window as big as the screen, shrunk to nine tenths as it opens.
            let opening = Shown::rgb(screen, (screen.0 * 9 / 10, screen.1 * 9 / 10));
            for planes in [vec![desktop, desktop, opening], vec![desktop, desktop, desktop, desktop]] {
                let load = Load::of(t, &planes, None);
                assert!(load.fits(false), "{planes:?}: {load}");
            }
        }
    }

    #[test]
    fn a_plane_near_the_limit_stays_as_it_is() {
        // Resized a little at a time, up and down, it changes once each way.
        let near = |needs| Load { needs_hz: needs, limit_hz: 300e6 };
        let (mut on, mut changes) = (true, 0);
        for needs in [280e6, 295e6, 305e6, 295e6, 305e6, 280e6, 265e6, 280e6, 295e6] {
            let now = near(needs).fits(on);
            changes += u32::from(now != on);
            on = now;
        }
        assert_eq!((on, changes), (true, 2));
    }

    #[test]
    fn a_limit_given_is_the_one_used() {
        let film = Shown { src: (3840, 1714), dest: (1100, 491), video: true };
        assert!(Load::of(WIDE, &[film], Some(1e9)).fits(false));
        assert_eq!(Load::of(WIDE, &[film], Some(1e9)).limit_hz, 1e9);
    }
}
