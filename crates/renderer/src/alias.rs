//! Where to draw a partial frame through aliases of the scanout buffer.
//!
//! V3D (the Pi 4's GPU) loads and stores every tile a render pass covers, and wgpu
//! makes a pass cover its whole attachment, so a scissored repaint of a 3440x1440
//! screen moves ~40 MB however small the damage: ~11.7 ms. Importing just the
//! damaged rectangle of the scanout dma-buf as a render target of its own (an
//! alias: same memory, a byte offset, the buffer's pitch) makes the pass cover only
//! that rectangle's tiles: ~0.5 ms for 64x64 (docs/pi4-draw-bench.md).
//!
//! v3dv refuses an import whose offset isn't a multiple of 64 bytes, so each
//! rectangle's left edge moves left to a multiple of 16 pixels. The alias is then
//! redrawn whole, cleared first, which costs less than loading it.

use crate::scene::Rect;

/// Bytes a pixel takes in the scanout buffers.
pub const BYTES_PER_PIXEL: u32 = 4;
/// v3dv imports a dma-buf at an offset only if the offset is a multiple of this.
pub const OFFSET_ALIGN: u32 = 64;
/// Damage over this fraction of the screen is drawn as a whole frame, which clears
/// and draws in one pass (as [`crate::damage`] decides before rounding).
pub const FULL_FRACTION: u64 = 60;

/// The most aliases of one set of buffers kept for reuse, however small those are.
const KEEP: u64 = 32;
/// How much GPU memory the aliases kept of the screen's buffers, and of a canvas's
/// on its plane, may count for (see [`keep`]).
pub const SCREEN_CLAIM: u64 = 240 << 20;
pub const CANVAS_CLAIM: u64 = 64 << 20;

/// How many aliases to keep of buffers of `bytes` each, to count for at most
/// `claim` (but one at least).
///
/// An alias takes no memory of its own, but v3dv counts every import of a buffer
/// as all of that buffer, however little of it the alias covers, and refuses any
/// allocation once the count reaches its heap: half the RAM, 965 MB on a 2 GB Pi.
/// 32 aliases of a 3440x1440 screen counted for 634 MB, and a canvas's 32 more for
/// 274 MB, so with the textures on top it answered "out of memory" with most of
/// the memory free (#97). Importing one again takes about 0.1 ms.
pub fn keep(bytes: u64, claim: u64) -> usize {
    (claim / bytes.max(1)).clamp(1, KEEP) as usize
}

/// A rectangle in physical pixels: x, y, width, height.
pub type PxRect = [u32; 4];

/// Whether rows of `pitch` bytes all start on an importable offset, so any
/// rectangle can be aliased once its x is aligned.
pub fn pitch_ok(pitch: u32) -> bool {
    pitch > 0 && pitch.is_multiple_of(OFFSET_ALIGN)
}

/// `r` widened leftwards so its first pixel is at a multiple of 16 pixels (64
/// bytes), its right edge where it was.
pub fn align([x, y, w, h]: PxRect) -> PxRect {
    let step = OFFSET_ALIGN / BYTES_PER_PIXEL;
    let ax = x / step * step;
    [ax, y, w + (x - ax), h]
}

/// The byte offset of `r`'s first pixel in a buffer of `pitch`.
pub fn offset([x, y, _, _]: PxRect, pitch: u32) -> u64 {
    u64::from(y) * u64::from(pitch) + u64::from(x) * u64::from(BYTES_PER_PIXEL)
}

/// The aliases to draw a partial frame with damage `scissors` (physical pixels,
/// within a target of `size`): each aligned, and any that then overlap merged, as
/// two aliases of the same memory mustn't be drawn in one submission. `None` when
/// they cover so much of the screen that a whole frame is cheaper.
pub fn plan(scissors: &[PxRect], (w, h): (u32, u32)) -> Option<Vec<PxRect>> {
    let mut rects: Vec<PxRect> = scissors
        .iter()
        .filter(|r| r[2] > 0 && r[3] > 0)
        .map(|&r| align(clamp(r, (w, h))))
        .filter(|r| r[2] > 0 && r[3] > 0)
        .collect();
    'again: loop {
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                if overlap(rects[i], rects[j]) {
                    // A union of aligned rectangles starts aligned too.
                    rects[i] = union(rects[i], rects[j]);
                    rects.swap_remove(j);
                    continue 'again;
                }
            }
        }
        break;
    }
    let area: u64 = rects.iter().map(|r| u64::from(r[2]) * u64::from(r[3])).sum();
    (area * 100 <= FULL_FRACTION * u64::from(w) * u64::from(h)).then_some(rects)
}

/// `r` as a logical rectangle at `scale`: one that covers it, for culling layers.
pub fn logical([x, y, w, h]: PxRect, scale: f32) -> Rect {
    Rect { x: x as f32 / scale, y: y as f32 / scale, w: w as f32 / scale, h: h as f32 / scale }
}

fn clamp([x, y, rw, rh]: PxRect, (w, h): (u32, u32)) -> PxRect {
    let (x, y) = (x.min(w), y.min(h));
    [x, y, rw.min(w - x), rh.min(h - y)]
}

fn overlap(a: PxRect, b: PxRect) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn union(a: PxRect, b: PxRect) -> PxRect {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (3440, 1440);
    const PITCH: u32 = 3440 * 4;

    #[test]
    fn the_aliases_kept_leave_most_of_a_2_gb_pis_gpu_memory() {
        let bytes = |w: u64, h: u64| w * h * u64::from(BYTES_PER_PIXEL);
        let heap = 1_885_148 * 1024 / 2;
        // The screen, and Type Lab's canvas on its plane; a 4K screen and the
        // biggest canvas.
        for (screen, canvas) in
            [(bytes(3440, 1440), bytes(1856, 1152)), (bytes(3840, 2160), bytes(6400, 4096))]
        {
            let claimed =
                keep(screen, SCREEN_CLAIM) as u64 * screen + keep(canvas, CANVAS_CLAIM) as u64 * canvas;
            assert!(claimed < heap * 2 / 5, "{claimed} of {heap}");
        }
        // Enough for a few rectangles changing over and over in each of three
        // buffers; a small screen keeps as many as is any use.
        assert_eq!(keep(bytes(3440, 1440), SCREEN_CLAIM), 12);
        assert_eq!(keep(bytes(1280, 720), SCREEN_CLAIM), 32);
        assert_eq!(keep(bytes(6400, 4096), CANVAS_CLAIM), 1);
    }

    #[test]
    fn x_rounds_down_to_16_and_the_right_edge_stays() {
        assert_eq!(align([0, 5, 10, 10]), [0, 5, 10, 10]);
        assert_eq!(align([16, 5, 10, 10]), [16, 5, 10, 10]);
        assert_eq!(align([13, 7, 100, 50]), [0, 7, 113, 50]);
        assert_eq!(align([47, 0, 1, 1]), [32, 0, 16, 1]);
        assert_eq!(align([3439, 0, 1, 1]), [3424, 0, 16, 1]);
    }

    #[test]
    fn aligned_rectangles_start_on_a_64_byte_offset() {
        assert!(pitch_ok(PITCH));
        for x in [0, 1, 13, 15, 16, 17, 100, 1000, 3439] {
            for y in [0, 1, 7, 1439] {
                let r = align([x, y, 1, 1]);
                assert_eq!(offset(r, PITCH) % u64::from(OFFSET_ALIGN), 0, "({x}, {y}) -> {r:?}");
                assert!(r[0] <= x && r[0] + r[2] == x + 1);
            }
        }
    }

    #[test]
    fn offsets_match_the_bench() {
        // docs/pi4-draw-bench.md, alias-check.
        assert_eq!(offset([64, 64, 128, 64], PITCH), 880_896);
        assert_eq!(offset([16, 8, 100, 50], PITCH), 110_144);
        assert_eq!(offset([13, 7, 100, 50], PITCH), 96_372);
    }

    #[test]
    fn a_pitch_that_is_not_a_multiple_of_64_cannot_alias() {
        assert!(!pitch_ok(1366 * 4));
        assert!(!pitch_ok(0));
        assert!(pitch_ok(1920 * 4));
    }

    #[test]
    fn small_damage_becomes_aligned_aliases() {
        let p = plan(&[[100, 100, 64, 64], [2000, 900, 10, 10]], SCREEN).expect("small");
        assert_eq!(p, vec![[96, 100, 68, 64], [2000, 900, 10, 10]]);
    }

    #[test]
    fn rectangles_that_overlap_once_aligned_merge() {
        // Apart before rounding, overlapping after: x 20..30 widens to 16..30.
        let p = plan(&[[10, 0, 8, 8], [20, 0, 10, 8]], SCREEN).expect("small");
        assert_eq!(p, vec![[0, 0, 30, 8]]);
        // Merging can make a rectangle overlap another; all end disjoint.
        let p = plan(&[[0, 0, 10, 10], [5, 20, 10, 10], [12, 5, 10, 20]], SCREEN).expect("small");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0], [0, 0, 22, 30]);
    }

    #[test]
    fn every_damaged_pixel_is_in_some_alias() {
        let damage = [[17, 3, 40, 9], [33, 40, 5, 5], [700, 700, 1, 1], [3430, 1430, 10, 10]];
        let p = plan(&damage, SCREEN).expect("small");
        for d in damage {
            for (x, y) in [(d[0], d[1]), (d[0] + d[2] - 1, d[1] + d[3] - 1)] {
                assert!(p.iter().any(|r| r[0] <= x && x < r[0] + r[2] && r[1] <= y && y < r[1] + r[3]));
            }
        }
        for (i, a) in p.iter().enumerate() {
            assert_eq!(a[0] % 16, 0);
            assert!(a[0] + a[2] <= SCREEN.0 && a[1] + a[3] <= SCREEN.1);
            for b in &p[i + 1..] {
                assert!(!overlap(*a, *b), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn damage_over_most_of_the_screen_is_a_whole_frame() {
        assert_eq!(plan(&[[0, 0, 3440, 1440]], SCREEN), None);
        assert_eq!(plan(&[[0, 0, 3440, 900]], SCREEN), None);
        assert!(plan(&[[0, 0, 3440, 800]], SCREEN).is_some());
    }

    #[test]
    fn nothing_to_draw_is_no_aliases() {
        assert_eq!(plan(&[], SCREEN), Some(vec![]));
        assert_eq!(plan(&[[5, 5, 0, 10]], SCREEN), Some(vec![]));
    }

    #[test]
    fn rectangles_past_the_edge_are_clipped() {
        assert_eq!(plan(&[[3430, 1430, 50, 50]], SCREEN), Some(vec![[3424, 1430, 16, 10]]));
    }
}
