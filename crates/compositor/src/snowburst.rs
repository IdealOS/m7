//! Snow knocked off a window (epic #285): clumps that fly off with the window's
//! jolt, pop up a little, then fall, shrinking and fading, with a few sparkles
//! twinkling among them.
//!
//! The simulation is on the CPU and seeded, so the same jolt does the same
//! thing every time (and tests can say what). A burst is a few hundred clumps at
//! most, alive about a second; its layer is drawn only while any are.

use crate::scene::{QuadItem, Rect, Rgba};
use crate::snowcap::Shed;

/// Downwards, logical pixels a second squared.
const GRAVITY: f32 = 1100.0;
/// Air drag: the share of a clump's speed lost each second.
const DRAG: f32 = 1.6;
/// The share of the window's velocity a clump leaves with.
const CARRY: f32 = 0.55;
/// How fast clumps pop up, logical pixels a second: from and to.
const POP: (f32, f32) = (60.0, 170.0);
/// How fast they spread sideways either way, logical pixels a second.
const SPREAD: f32 = 70.0;
/// Square logical pixels of settled snow a clump of radius 1 holds: a shed piece
/// makes as many clumps as its snow fills, up to [`MOST_PER_PIECE`].
const CLUMP_AREA: f32 = 6.0;
const MOST_PER_PIECE: usize = 3;
/// A clump's radius, logical pixels: from and to.
const RADIUS: (f32, f32) = (1.6, 4.2);
/// How long a clump lasts, seconds: from and to.
const LIFE: (f32, f32) = (0.6, 1.2);
/// One sparkle for about this many clumps.
const CLUMPS_PER_SPARKLE: usize = 4;
/// The most alive at once: past it, new ones aren't made.
pub const MOST: usize = 600;

const SNOW: [u8; 3] = [255, 255, 255];
const SPARKLE: [u8; 3] = [214, 236, 255];
/// A clump's outline, as a cap's (so it shows on light windows).
const SHADE: [u8; 3] = [168, 186, 212];

/// A clump of snow, or a sparkle.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Clump {
    pos: [f32; 2],
    vel: [f32; 2],
    radius: f32,
    age: f32,
    life: f32,
    /// A sparkle twinkles rather than fading evenly.
    sparkle: bool,
    /// Where in its twinkle it starts.
    phase: f32,
}

/// The snow flying off windows.
#[derive(Debug, Clone)]
pub struct Burst {
    clumps: Vec<Clump>,
    seed: u32,
}

impl Default for Burst {
    fn default() -> Self {
        Burst { clumps: Vec::new(), seed: 0x9e37_79b9 }
    }
}

impl Burst {
    /// Whether nothing is flying.
    pub fn is_empty(&self) -> bool {
        self.clumps.is_empty()
    }

    /// How many clumps and sparkles are flying.
    pub fn len(&self) -> usize {
        self.clumps.len()
    }

    /// Send `shed` snow flying off a window whose top left is `origin` (the
    /// pieces' `x` are from its left edge, off its top), going at `velocity`
    /// logical pixels a second.
    pub fn knock(&mut self, shed: &[Shed], origin: [f32; 2], velocity: [f32; 2]) {
        let mut made = 0;
        for piece in shed {
            let n = ((piece.area / (CLUMP_AREA * RADIUS.1)).ceil() as usize).clamp(1, MOST_PER_PIECE);
            for _ in 0..n {
                if self.clumps.len() >= MOST {
                    return;
                }
                let radius = self.between(RADIUS).min((piece.area / n as f32 / CLUMP_AREA).max(RADIUS.0));
                let up = self.between(POP);
                let side = self.between((-SPREAD, SPREAD));
                let jitter = self.between((-2.0, 2.0));
                let life = self.between(LIFE);
                self.clumps.push(Clump {
                    pos: [origin[0] + piece.x + jitter, origin[1] - radius],
                    vel: [velocity[0] * CARRY + side, velocity[1] * CARRY - up],
                    radius,
                    age: 0.0,
                    life,
                    sparkle: false,
                    phase: 0.0,
                });
                made += 1;
                if made % CLUMPS_PER_SPARKLE == 0 && self.clumps.len() < MOST {
                    let up = self.between(POP);
                    let side = self.between((-SPREAD * 1.5, SPREAD * 1.5));
                    let life = self.between(LIFE) * 0.8;
                    let phase = self.between((0.0, std::f32::consts::TAU));
                    self.clumps.push(Clump {
                        pos: [origin[0] + piece.x, origin[1] - 2.0],
                        vel: [velocity[0] * CARRY + side, velocity[1] * CARRY - up * 1.2],
                        radius: 1.2,
                        age: 0.0,
                        life,
                        sparkle: true,
                        phase,
                    });
                }
            }
        }
    }

    /// Move everything on `dt` seconds, and forget what's done.
    pub fn step(&mut self, dt: f32) {
        let slow = (-DRAG * dt).exp();
        for c in &mut self.clumps {
            c.vel[1] += GRAVITY * dt * if c.sparkle { 0.5 } else { 1.0 };
            c.vel = [c.vel[0] * slow, c.vel[1] * slow];
            c.pos = [c.pos[0] + c.vel[0] * dt, c.pos[1] + c.vel[1] * dt];
            c.age += dt;
        }
        self.clumps.retain(|c| c.age < c.life);
    }

    /// Add to `out` a round quad for each clump and sparkle, shrinking and
    /// fading as it ages; a sparkle twinkles.
    pub fn quads(&self, out: &mut Vec<QuadItem>) {
        for c in &self.clumps {
            let left = 1.0 - c.age / c.life;
            let (rgb, alpha, radius) = if c.sparkle {
                let twinkle = 0.5 + 0.5 * (c.phase + c.age * 30.0).sin();
                (SPARKLE, left * twinkle, c.radius * (0.6 + 0.6 * twinkle))
            } else {
                // Full for a while, then fading; shrinking all along.
                (SNOW, (left * 2.0).min(1.0), c.radius * (0.4 + 0.6 * left))
            };
            // Short of opaque: occlusion culling leaves them out (as caps).
            let a = (alpha * 254.0).round().clamp(0.0, 254.0) as u8;
            if a == 0 {
                continue;
            }
            let rect = Rect { x: c.pos[0] - radius, y: c.pos[1] - radius, w: 2.0 * radius, h: 2.0 * radius };
            let (border_color, border_width) = if c.sparkle {
                (Rgba::TRANSPARENT, 0.0)
            } else {
                (Rgba([SHADE[0], SHADE[1], SHADE[2], a]), 1.0)
            };
            out.push(QuadItem {
                rect,
                color: Rgba([rgb[0], rgb[1], rgb[2], a]),
                border_color,
                border_width,
                radius,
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

    /// A number from `lo` to `hi`, from the seeded generator (xorshift).
    fn between(&mut self, (lo, hi): (f32, f32)) -> f32 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        lo + (hi - lo) * ((x >> 8) as f32 / 16_777_216.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(n: usize, area: f32) -> Vec<Shed> {
        (0..n).map(|i| Shed { x: i as f32 * 4.0, area }).collect()
    }

    #[test]
    fn the_same_jolt_does_the_same_thing() {
        let (mut a, mut b) = (Burst::default(), Burst::default());
        a.knock(&pieces(10, 20.0), [100.0, 50.0], [300.0, 0.0]);
        b.knock(&pieces(10, 20.0), [100.0, 50.0], [300.0, 0.0]);
        a.step(0.1);
        b.step(0.1);
        let (mut qa, mut qb) = (Vec::new(), Vec::new());
        a.quads(&mut qa);
        b.quads(&mut qb);
        assert!(!qa.is_empty());
        assert_eq!(qa, qb);
    }

    #[test]
    fn a_burst_starts_at_the_windows_top_and_is_all_gone_in_time() {
        let mut burst = Burst::default();
        burst.knock(&pieces(20, 20.0), [100.0, 50.0], [0.0, 0.0]);
        assert!(
            burst.clumps.iter().all(|c| c.pos[1] <= 50.0 && c.pos[0] >= 97.0 && c.pos[0] <= 100.0 + 80.0)
        );
        assert!(burst.clumps.iter().any(|c| c.sparkle));
        for _ in 0..10 {
            burst.step(0.1);
        }
        assert!(!burst.is_empty(), "some still flying after a second");
        burst.step(0.3);
        assert!(burst.is_empty());
    }

    #[test]
    fn clumps_pop_up_then_fall() {
        let mut burst = Burst::default();
        burst.knock(&pieces(10, 20.0), [0.0, 100.0], [0.0, 0.0]);
        assert!(burst.clumps.iter().all(|c| c.vel[1] < 0.0));
        burst.step(0.3);
        assert!(burst.clumps.iter().filter(|c| !c.sparkle).all(|c| c.vel[1] > 0.0));
    }

    #[test]
    fn clumps_carry_the_windows_velocity() {
        let mut right = Burst::default();
        right.knock(&pieces(30, 20.0), [0.0, 100.0], [1000.0, 0.0]);
        let mut left = Burst::default();
        left.knock(&pieces(30, 20.0), [0.0, 100.0], [-1000.0, 0.0]);
        let mean = |b: &Burst| b.clumps.iter().map(|c| c.vel[0]).sum::<f32>() / b.len() as f32;
        assert!(mean(&right) > 400.0, "{}", mean(&right));
        assert!(mean(&left) < -400.0, "{}", mean(&left));
    }

    #[test]
    fn more_snow_makes_more_clumps_but_no_more_than_most() {
        let mut thin = Burst::default();
        thin.knock(&pieces(10, 2.0), [0.0, 0.0], [0.0, 0.0]);
        let mut deep = Burst::default();
        deep.knock(&pieces(10, 60.0), [0.0, 0.0], [0.0, 0.0]);
        assert!(deep.len() > thin.len());
        let mut huge = Burst::default();
        huge.knock(&pieces(1000, 60.0), [0.0, 0.0], [0.0, 0.0]);
        assert_eq!(huge.len(), MOST);
        huge.knock(&pieces(10, 60.0), [0.0, 0.0], [0.0, 0.0]);
        assert_eq!(huge.len(), MOST);
    }

    #[test]
    fn clumps_shrink_and_fade_and_are_never_opaque() {
        let mut burst = Burst::default();
        burst.knock(&pieces(10, 20.0), [0.0, 0.0], [0.0, 0.0]);
        let mut early = Vec::new();
        burst.quads(&mut early);
        burst.step(0.5);
        let mut late = Vec::new();
        burst.quads(&mut late);
        let snow = |q: &&QuadItem| q.color.0[..3] == SNOW;
        let size = |qs: &[QuadItem]| {
            qs.iter().filter(snow).map(|q| q.rect.w).sum::<f32>() / qs.iter().filter(snow).count() as f32
        };
        let alpha = |qs: &[QuadItem]| {
            qs.iter().filter(snow).map(|q| q.color.0[3] as f32).sum::<f32>()
                / qs.iter().filter(snow).count() as f32
        };
        assert!(size(&late) < size(&early));
        assert!(alpha(&late) < alpha(&early));
        assert!(early.iter().chain(&late).all(|q| q.color.0[3] < 255));
    }
}
