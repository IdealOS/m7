//! Snow settled on top of a window (epic #285): a row of heights, one per
//! [`COLUMN`] of the window's width, in logical pixels so a cap keeps its look when
//! the scale changes.
//!
//! A cap is a little sandpile. Snow lands on a column and stays there if it fits:
//! no column rises more than [`REPOSE`] above a neighbour, past [`MAX_HEIGHT`], or
//! (at the ends, whose outer neighbour is the air at 0) past [`REPOSE`]. What
//! doesn't fit rolls to the lower neighbour, and off an end it falls: it's
//! returned as [`Shed`] snow, for the knocked-off particles to show. So a cap is
//! always a soft mound that tapers to its ends, never a spike or a cliff.
//!
//! Taking snow away (melting, shaking, a resize) can leave a column too high above
//! a neighbour; [`Cap::trim`]'s two sweeps cut it back, and what they cut is shed.
//!
//! [`quads`] draws a cap as rounded lumps on its window's top edge; where flakes
//! land and shaking are elsewhere.

use crate::scene::{QuadItem, Rect, Rgba};

/// Logical pixels of a window's width per column.
pub const COLUMN: f32 = 4.0;
/// The deepest a cap gets, logical pixels.
pub const MAX_HEIGHT: f32 = 11.0;
/// How much higher a column may be than its neighbour, logical pixels: with
/// [`COLUMN`], the steepest slope of a cap's sides (about 20°).
pub const REPOSE: f32 = 1.5;
/// Seconds for the deepest cap to melt away.
pub const MELT_SECONDS: f32 = 3.0;

/// Below this a column counts as bare, logical pixels.
const BARE: f32 = 1e-3;

/// Columns drawn as one lump.
const LUMP: usize = 4;
/// How far a lump reaches past its columns each side, so lumps overlap into one
/// bumpy edge, logical pixels.
const LUMP_OVERLAP: f32 = 1.0;
/// How far a lump reaches down behind its window's top: as far as its rounding
/// goes, so the window hides it and the snow sits flat, logical pixels.
const BEHIND: f32 = (LUMP as f32 * COLUMN) / 2.0 + LUMP_OVERLAP;
/// Less than this deep, a lump isn't drawn, logical pixels.
const THINNEST: f32 = 0.3;
/// Lumps are drawn up to this share less deep than their snow, each by its own
/// fixed amount, so a full cap is still uneven rather than a row of even bumps.
const VARY: f32 = 0.2;

/// Lump `g`'s share of [`VARY`], 0 to 1: fixed, and unlike its neighbours'.
fn vary(g: usize) -> f32 {
    ((g as u32).wrapping_add(1).wrapping_mul(0x9e37_79b9) >> 24) as f32 / 255.0
}
/// Snow, and the shade round each lump that makes it show on a light window. Short
/// of opaque, which no one can see: occlusion culling (`crate::occlusion`) then
/// leaves the lumps out of what hides what. A cap's many small lumps hide next to
/// nothing, and cutting every quad drawn before them by each tripled the time to
/// encode a frame.
const SNOW: Rgba = Rgba([255, 255, 255, 254]);
const SHADE: Rgba = Rgba([168, 186, 212, 254]);

/// Snow that left a cap: `area` square logical pixels from around `x`, logical
/// pixels from the window's left edge (outside 0 to the width when it fell off an
/// end).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shed {
    pub x: f32,
    pub area: f32,
}

/// The snow on one window.
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    heights: Vec<f32>,
}

impl Cap {
    /// A bare cap for a window `width` logical pixels wide.
    pub fn new(width: f32) -> Cap {
        Cap { heights: vec![0.0; columns(width)] }
    }

    /// As full a cap as a window `width` logical pixels wide holds: as deep as
    /// it goes, tapering to the ends (for benchmarks and tests).
    pub fn full(width: f32) -> Cap {
        let n = columns(width);
        let heights = (0..n).map(|i| (REPOSE * (i.min(n - 1 - i) + 1) as f32).min(MAX_HEIGHT)).collect();
        Cap { heights }
    }

    /// Each column's depth, logical pixels, from the left.
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// Whether there's no snow to draw.
    pub fn is_bare(&self) -> bool {
        self.heights.iter().all(|h| *h < BARE)
    }

    /// The snow on the cap, square logical pixels.
    pub fn area(&self) -> f32 {
        self.heights.iter().sum::<f32>() * COLUMN
    }

    /// Land `area` square logical pixels of snow at `x` logical pixels from the
    /// window's left edge (clamped to the cap). Returns what rolled off the ends:
    /// what lands is always on the cap or in the result.
    pub fn land(&mut self, x: f32, area: f32, shed: &mut Vec<Shed>) {
        let n = self.heights.len();
        let mut i = ((x / COLUMN).floor().max(0.0) as usize).min(n - 1);
        let mut left = area.max(0.0) / COLUMN;
        // Each step either settles the rest or moves it on; a guard against a
        // profile that would bounce it about (which settled caps don't have).
        for _ in 0..2 * n + 2 {
            let room = (self.limit(i) - self.heights[i]).max(0.0);
            let put = room.min(left);
            self.heights[i] += put;
            left -= put;
            if left <= 0.0 {
                return;
            }
            match self.downhill(i) {
                Some(next) => i = next,
                None => break,
            }
        }
        // Off the end it was rolling towards.
        let edge = if i < n / 2 { -COLUMN / 2.0 } else { n as f32 * COLUMN + COLUMN / 2.0 };
        shed.push(Shed { x: edge, area: left * COLUMN });
    }

    /// Melt for `seconds`: every column loses the same depth, the deepest gone in
    /// [`MELT_SECONDS`]. Melted snow is gone, not shed.
    pub fn melt(&mut self, seconds: f32) {
        let less = MAX_HEIGHT * seconds.max(0.0) / MELT_SECONDS;
        for h in &mut self.heights {
            *h = (*h - less).max(0.0);
        }
    }

    /// Knock off about `fraction` (0 to 1) of the snow, more from one side with
    /// `lean` (-1 the left end loses `2 * fraction` of its snow and the right none,
    /// 0 evenly, 1 the other way round). Adds what came off to `shed`, a piece
    /// per column.
    pub fn shed(&mut self, fraction: f32, lean: f32, shed: &mut Vec<Shed>) {
        let (fraction, lean) = (fraction.clamp(0.0, 1.0), lean.clamp(-1.0, 1.0));
        let n = self.heights.len();
        for (i, h) in self.heights.iter_mut().enumerate() {
            // -1 at the left end to 1 at the right.
            let across = if n > 1 { 2.0 * i as f32 / (n - 1) as f32 - 1.0 } else { 0.0 };
            let off = *h * (fraction * (1.0 + lean * across)).clamp(0.0, 1.0);
            *h -= off;
            push(shed, centre(i), off);
        }
        // A share that grows evenly across the cap can't steepen a side past
        // REPOSE (the tapered ends keep column i below REPOSE * (i + 1)), so this
        // only guards the rule should the share ever be worked out otherwise.
        self.trim(shed);
    }

    /// Fit the cap to a window now `width` logical pixels wide whose left edge
    /// moved `left_moved` logical pixels right (negative: left). Snow stays where
    /// it was on the screen; what's no longer over the window falls off, and the
    /// ends taper again. Adds what fell to `shed`.
    pub fn resize(&mut self, left_moved: f32, width: f32, shed: &mut Vec<Shed>) {
        let n = columns(width);
        let old = std::mem::take(&mut self.heights);
        let end = n as f32 * COLUMN;
        // The old columns no longer over the window fall where they were.
        for (i, h) in old.iter().enumerate() {
            let x = centre(i) - left_moved;
            if !(0.0..end).contains(&x) {
                push(shed, x, *h);
            }
        }
        // The new columns take the old cap's depth at their centres.
        let depth = |x: f32| {
            let at = x / COLUMN - 0.5;
            if at < -0.5 || at > old.len() as f32 - 0.5 {
                return 0.0;
            }
            let i = at.floor().clamp(0.0, (old.len() - 1) as f32) as usize;
            let j = (i + 1).min(old.len() - 1);
            let k = (at - i as f32).clamp(0.0, 1.0);
            old[i] + (old[j] - old[i]) * k
        };
        self.heights = (0..n).map(|i| depth(centre(i) + left_moved)).collect();
        self.trim(shed);
    }

    /// Cut back any column higher than its neighbours allow ([`REPOSE`], with the
    /// air at 0 beyond the ends) or than [`MAX_HEIGHT`], adding what's cut to
    /// `shed`. Two sweeps do it: after the left-to-right one no column is too far
    /// above its left neighbour, and the right-to-left one only lowers columns,
    /// which can't make that untrue.
    fn trim(&mut self, shed: &mut Vec<Shed>) {
        let mut cut = vec![0.0; self.heights.len()];
        // Each column (and what's cut from it) in the order of one sweep.
        let sweep = |columns: &mut dyn Iterator<Item = (&mut f32, &mut f32)>| {
            let mut below = 0.0;
            for (h, c) in columns {
                let most = (below + REPOSE).min(MAX_HEIGHT);
                if *h > most {
                    *c += *h - most;
                    *h = most;
                }
                below = *h;
            }
        };
        sweep(&mut self.heights.iter_mut().zip(cut.iter_mut()));
        sweep(&mut self.heights.iter_mut().zip(cut.iter_mut()).rev());
        for (i, c) in cut.into_iter().enumerate() {
            push(shed, centre(i), c);
        }
    }

    /// How deep column `i` may be: [`REPOSE`] above its lower neighbour (the air at
    /// 0 beyond an end), at most [`MAX_HEIGHT`].
    fn limit(&self, i: usize) -> f32 {
        let (l, r) = self.neighbours(i);
        (l.min(r) + REPOSE).min(MAX_HEIGHT)
    }

    /// Where snow that doesn't fit on column `i` rolls: towards the lower
    /// neighbour, or the nearer end when they're level. `None` off an end.
    fn downhill(&self, i: usize) -> Option<usize> {
        let n = self.heights.len();
        let (l, r) = self.neighbours(i);
        let left = if l != r { l < r } else { 2 * i + 1 < n };
        if left { i.checked_sub(1) } else { (i + 1 < n).then_some(i + 1) }
    }

    fn neighbours(&self, i: usize) -> (f32, f32) {
        let h = |j: Option<usize>| j.and_then(|j| self.heights.get(j)).copied().unwrap_or(0.0);
        (h(i.checked_sub(1)), h(Some(i + 1)))
    }
}

/// Add to `out` the quads that draw `cap` on a window whose frame is `frame`:
/// lumps [`LUMP`] columns wide, outlined in a shade, overlapping into one bumpy
/// edge. They're drawn under the window and reach down behind its top, so the
/// window hides their lower halves and the snow sits flat on it; at its rounded
/// corners, the snow shows round them. One quad a lump: a cap is drawn every
/// frame a window moves, and quads cost the Pi (four a lump, with square lower
/// halves and a shade under each, added 2-3 ms to a drag). Lumps whose middle is
/// past the frame's width (between a resize and the cap being fitted to it)
/// aren't drawn.
pub fn quads(cap: &Cap, frame: Rect, out: &mut Vec<QuadItem>) {
    let width = LUMP as f32 * COLUMN;
    for (g, lump) in cap.heights.chunks(LUMP).enumerate() {
        let depth = lump.iter().copied().fold(0.0, f32::max) * (1.0 - VARY * vary(g));
        let middle = (g as f32 + 0.5) * width;
        if depth < THINNEST || middle >= frame.w {
            continue;
        }
        let rect = Rect {
            x: frame.x + middle - width / 2.0 - LUMP_OVERLAP,
            y: frame.y - depth,
            w: width + 2.0 * LUMP_OVERLAP,
            h: depth + BEHIND,
        };
        out.push(QuadItem {
            rect,
            color: SNOW,
            border_color: SHADE,
            border_width: 1.0,
            radius: (rect.w / 2.0).min(rect.h / 2.0),
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        });
    }
}

/// Columns for a window `width` logical pixels wide: at least one.
fn columns(width: f32) -> usize {
    ((width.max(0.0) / COLUMN).ceil() as usize).max(1)
}

/// Column `i`'s middle, logical pixels from the left edge.
fn centre(i: usize) -> f32 {
    (i as f32 + 0.5) * COLUMN
}

/// Add `depth` logical pixels of a column at `x` to `shed`, if there's any.
fn push(shed: &mut Vec<Shed>, x: f32, depth: f32) {
    if depth > BARE {
        shed.push(Shed { x, area: depth * COLUMN });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-3;

    /// The rules every cap keeps: no column past [`MAX_HEIGHT`] or [`REPOSE`]
    /// above a neighbour, the ends no deeper than [`REPOSE`], nothing negative.
    fn assert_settled(c: &Cap) {
        let h = c.heights();
        for (i, d) in h.iter().enumerate() {
            assert!(*d >= 0.0 && *d <= MAX_HEIGHT + EPS, "column {i} is {d}");
            let (l, r) = (if i == 0 { 0.0 } else { h[i - 1] }, h.get(i + 1).copied().unwrap_or(0.0));
            assert!(*d <= l + REPOSE + EPS && *d <= r + REPOSE + EPS, "column {i} is a cliff: {h:?}");
        }
    }

    fn total(shed: &[Shed]) -> f32 {
        shed.iter().map(|s| s.area).sum()
    }

    /// Snow lands on a window 200 wide as from the sky: everywhere, a bit at a time.
    fn snow_on(c: &mut Cap, width: f32, grains: usize, shed: &mut Vec<Shed>) {
        for k in 0..grains {
            // A spread of places that isn't a pattern.
            let x = (k as f32 * 0.618_034).fract() * width;
            c.land(x, 2.0, shed);
            assert_settled(c);
        }
    }

    #[test]
    fn a_full_cap_is_settled_and_holds_no_more() {
        let mut c = Cap::full(200.0);
        assert_settled(&c);
        assert!((c.heights()[25] - MAX_HEIGHT).abs() < EPS);
        let mut shed = Vec::new();
        c.land(100.0, 5.0, &mut shed);
        assert!((total(&shed) - 5.0).abs() < EPS, "all of it rolls off");
    }

    #[test]
    fn a_cap_is_drawn_as_lumps_on_its_windows_top() {
        let frame = Rect { x: 100.0, y: 200.0, w: 240.0, h: 300.0 };
        let mut out = Vec::new();
        quads(&Cap::new(240.0), frame, &mut out);
        assert!(out.is_empty(), "a bare cap draws nothing");

        quads(&Cap::full(240.0), frame, &mut out);
        let lumps = 240 / (LUMP * COLUMN as usize);
        assert_eq!(out.len(), lumps, "one quad a lump");
        for q in &out {
            assert_eq!((q.color, q.border_color, q.border_width), (SNOW, SHADE, 1.0), "outlined snow");
            assert!(
                q.rect.x >= frame.x - LUMP_OVERLAP && q.rect.x + q.rect.w <= frame.x + frame.w + LUMP_OVERLAP
            );
            assert!(q.rect.y >= frame.y - MAX_HEIGHT - EPS, "no deeper than a cap: {:?}", q.rect);
            // Down behind the window's top as far as it's rounded, so the window
            // hides the rounding and the snow sits flat.
            assert!(q.rect.y + q.rect.h >= frame.y + q.radius - EPS, "{q:?}");
        }
        // The middle lumps are nearly as deep as the cap, unevenly; the ends taper.
        let middles = &out[2..lumps - 2];
        let depths: Vec<f32> = middles.iter().map(|q| frame.y - q.rect.y).collect();
        assert!(
            depths.iter().all(|d| (MAX_HEIGHT * (1.0 - VARY) - EPS..=MAX_HEIGHT + EPS).contains(d)),
            "{depths:?}"
        );
        assert!(depths.windows(2).any(|w| (w[0] - w[1]).abs() > 0.5), "uneven: {depths:?}");
        let shallowest = middles.iter().map(|q| q.rect.y).fold(f32::MIN, f32::max);
        assert!(out[0].rect.y > shallowest && out[lumps - 1].rect.y > shallowest);
        // Overlapping, so the lumps make one edge.
        assert!(out[1].rect.x < out[0].rect.x + out[0].rect.w);
    }

    #[test]
    fn lumps_past_a_narrowed_frame_are_not_drawn() {
        let frame = Rect { x: 0.0, y: 100.0, w: 120.0, h: 100.0 };
        let mut out = Vec::new();
        quads(&Cap::full(240.0), frame, &mut out);
        let width = LUMP as f32 * COLUMN;
        assert!(out.iter().all(|q| q.rect.x + q.rect.w / 2.0 < 120.0), "middles inside");
        assert!(out.iter().all(|q| q.rect.x + q.rect.w <= 120.0 + width / 2.0 + LUMP_OVERLAP + EPS));
        assert_eq!(out.len(), 7, "middles at 8, 24 ... 104");
    }

    #[test]
    fn a_new_cap_is_bare_and_at_least_a_column() {
        assert!(Cap::new(200.0).is_bare());
        assert_eq!(Cap::new(200.0).heights().len(), 50);
        assert_eq!(Cap::new(201.0).heights().len(), 51);
        assert_eq!(Cap::new(0.0).heights().len(), 1);
    }

    #[test]
    fn snow_in_one_place_makes_a_mound_there() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        for _ in 0..40 {
            c.land(100.0, 2.0, &mut shed);
            assert_settled(&c);
        }
        assert!(shed.is_empty(), "it all fits");
        let h = c.heights();
        let top = h.iter().cloned().fold(0.0, f32::max);
        assert_eq!(h[25], top, "highest where it lands");
        assert!(top > REPOSE, "a mound, not a film");
        assert!(h[24] <= h[25] && h[26] <= h[25] && h[20] < h[25] && h[30] < h[25], "falling away: {h:?}");
        assert_eq!((h[0], h[49]), (0.0, 0.0), "not reaching the ends");
    }

    #[test]
    fn what_lands_stays_on_the_cap_or_falls_off() {
        let mut c = Cap::new(120.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 120.0, 2000, &mut shed);
        assert!((c.area() + total(&shed) - 4000.0).abs() < 0.5, "{} + {}", c.area(), total(&shed));
    }

    #[test]
    fn a_full_cap_is_a_flat_top_with_tapered_ends_and_sheds_the_rest() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 20_000, &mut shed);
        let h = c.heights();
        assert!((h[25] - MAX_HEIGHT).abs() < EPS, "full in the middle: {h:?}");
        assert!(h[0] <= REPOSE + EPS && h[49] <= REPOSE + EPS, "tapered");
        // Full now: more snow all falls, off the ends.
        let before = c.area();
        let mut more = Vec::new();
        c.land(100.0, 10.0, &mut more);
        assert!((c.area() - before).abs() < EPS);
        assert!((total(&more) - 10.0).abs() < EPS);
        assert!(more.iter().all(|s| s.x < 0.0 || s.x > 200.0), "off an end: {more:?}");
    }

    #[test]
    fn snow_landing_past_the_edges_lands_on_the_end_columns() {
        let mut c = Cap::new(40.0);
        let mut shed = Vec::new();
        c.land(-30.0, 1.0, &mut shed);
        c.land(400.0, 1.0, &mut shed);
        assert!(shed.is_empty());
        assert!(c.heights()[0] > 0.0 && c.heights()[9] > 0.0);
    }

    #[test]
    fn a_cap_melts_away_in_its_time() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 20_000, &mut shed);
        c.melt(MELT_SECONDS / 2.0);
        assert!(!c.is_bare());
        assert_settled(&c);
        c.melt(MELT_SECONDS / 2.0 + 0.01);
        assert!(c.is_bare());
    }

    #[test]
    fn shaking_knocks_off_a_share_and_leaves_a_settled_cap() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 20_000, &mut shed);
        let full = c.area();
        let mut off = Vec::new();
        c.shed(0.4, 0.0, &mut off);
        assert_settled(&c);
        assert!((c.area() + total(&off) - full).abs() < 0.01, "nothing lost");
        let share = total(&off) / full;
        // Shaking evenly scales every column alike, so no slope steepens to trim.
        assert!((share - 0.4).abs() < 1e-3, "40%: {share}");
        assert!(off.iter().all(|s| (0.0..=200.0).contains(&s.x)), "from over the window");
        c.shed(1.0, 0.0, &mut off);
        assert!(c.is_bare(), "all of it");
    }

    #[test]
    fn leaning_knocks_more_off_one_side() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 20_000, &mut shed);
        let mut off = Vec::new();
        c.shed(0.3, 1.0, &mut off);
        assert_settled(&c);
        let side = |left: bool| off.iter().filter(|s| (s.x < 100.0) == left).map(|s| s.area).sum::<f32>();
        assert!(side(false) > 2.0 * side(true), "right {} left {}", side(false), side(true));
        let h = c.heights();
        assert!(h[10] > h[40], "the left keeps more: {h:?}");
    }

    #[test]
    fn a_lopsided_shake_never_leaves_a_cliff() {
        // On a narrow window the share knocked off changes a lot from one column
        // to the next; the cap must still keep its rules.
        for width in [8.0, 12.0, 20.0, 28.0, 44.0, 80.0] {
            for at in [0.2, 0.35, 0.5, 0.8] {
                for (fraction, lean) in [(0.2, 1.0), (0.5, 1.0), (0.5, -1.0), (0.8, 0.5), (0.3, -0.7)] {
                    let mut c = Cap::new(width);
                    let mut shed = Vec::new();
                    for _ in 0..60 {
                        c.land(width * at, 1.0, &mut shed);
                    }
                    let before = c.area();
                    let mut off = Vec::new();
                    c.shed(fraction, lean, &mut off);
                    assert_settled(&c);
                    assert!((c.area() + total(&off) - before).abs() < 0.01, "nothing lost");
                }
            }
        }
    }

    #[test]
    fn narrowing_a_window_drops_the_snow_past_its_new_edge() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 20_000, &mut shed);
        let full = c.area();
        let mut off = Vec::new();
        c.resize(0.0, 100.0, &mut off);
        assert_eq!(c.heights().len(), 25);
        assert_settled(&c);
        assert!(c.heights()[0] <= REPOSE + EPS, "the left end as it was");
        assert!((c.heights()[12] - MAX_HEIGHT).abs() < EPS, "the middle kept");
        assert!((c.area() + total(&off) - full).abs() < 1.0, "about nothing lost");
        assert!(off.iter().all(|s| s.x > 50.0), "from the right, where it was cut: {off:?}");
    }

    #[test]
    fn widening_a_window_keeps_its_snow_where_it_was() {
        let mut c = Cap::new(100.0);
        let mut shed = Vec::new();
        for _ in 0..30 {
            c.land(50.0, 2.0, &mut shed);
        }
        let before = c.heights().to_vec();
        // The left edge moved 40 left, the right 60 right.
        let mut off = Vec::new();
        c.resize(-40.0, 200.0, &mut off);
        assert!(off.is_empty());
        assert_eq!(c.heights().len(), 50);
        for (i, h) in before.iter().enumerate() {
            assert!((c.heights()[i + 10] - h).abs() < EPS, "column {i} moved");
        }
        assert!(c.heights()[..10].iter().all(|h| *h == 0.0), "new snowless room");
    }

    #[test]
    fn moving_the_left_edge_by_part_of_a_column_keeps_the_cap_settled() {
        let mut c = Cap::new(200.0);
        let mut shed = Vec::new();
        snow_on(&mut c, 200.0, 3000, &mut shed);
        let mut off = Vec::new();
        c.resize(1.5, 197.0, &mut off);
        assert_settled(&c);
        c.resize(-2.7, 230.0, &mut off);
        assert_settled(&c);
    }
}
