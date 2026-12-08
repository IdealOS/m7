//! Landscape photos, painted from noise: skies, ridges, water, dunes and trees.
//! Each is a JPEG with an EXIF date, so Photos sorts them into a year of trips.

use std::path::Path;

use crate::raster::{Canvas, Rgb, Rng, fbm1, fbm2, mix, rgb, smoothstep};

const WIDTH: usize = 1600;
const HEIGHT: usize = 1067;

/// What a picture shows.
#[derive(Clone, Copy)]
enum Kind {
    Mountains { time: Time, lake: bool, fog: bool },
    Aurora,
    Dunes { dusk: bool },
    Ocean { blue_hour: bool },
    Forest { autumn: bool },
}

#[derive(Clone, Copy, PartialEq)]
enum Time {
    Dawn,
    Noon,
    Sunset,
    Night,
}

struct Photo {
    folder: &'static str,
    title: &'static str,
    /// As EXIF writes it.
    taken: &'static str,
    kind: Kind,
}

const PHOTOS: &[Photo] = &[
    Photo {
        folder: "Mountains",
        title: "Alpine Dawn",
        taken: "2026:03:14 06:42:10",
        kind: Kind::Mountains { time: Time::Dawn, lake: false, fog: false },
    },
    Photo {
        folder: "Mountains",
        title: "Midday Ridge",
        taken: "2026:03:14 12:15:44",
        kind: Kind::Mountains { time: Time::Noon, lake: false, fog: false },
    },
    Photo {
        folder: "Mountains",
        title: "Lake at Sunset",
        taken: "2026:03:15 18:58:02",
        kind: Kind::Mountains { time: Time::Sunset, lake: true, fog: false },
    },
    Photo {
        folder: "Mountains",
        title: "Starry Peaks",
        taken: "2026:03:15 22:31:37",
        kind: Kind::Mountains { time: Time::Night, lake: false, fog: false },
    },
    Photo {
        folder: "Mountains",
        title: "Morning Fog",
        taken: "2026:05:02 07:05:19",
        kind: Kind::Mountains { time: Time::Dawn, lake: false, fog: true },
    },
    Photo { folder: "Mountains", title: "Northern Lights", taken: "2026:10:09 23:48:51", kind: Kind::Aurora },
    Photo {
        folder: "Desert",
        title: "Golden Dunes",
        taken: "2026:06:21 16:40:08",
        kind: Kind::Dunes { dusk: false },
    },
    Photo {
        folder: "Desert",
        title: "Desert Dusk",
        taken: "2026:06:21 20:12:33",
        kind: Kind::Dunes { dusk: true },
    },
    Photo {
        folder: "Coast",
        title: "Ocean Horizon",
        taken: "2026:08:03 19:51:26",
        kind: Kind::Ocean { blue_hour: false },
    },
    Photo {
        folder: "Coast",
        title: "Blue Hour",
        taken: "2026:08:03 21:02:14",
        kind: Kind::Ocean { blue_hour: true },
    },
    Photo {
        folder: "Forest",
        title: "Pine Forest",
        taken: "2026:09:12 08:20:45",
        kind: Kind::Forest { autumn: false },
    },
    Photo {
        folder: "Forest",
        title: "Autumn Hills",
        taken: "2026:10:24 15:33:09",
        kind: Kind::Forest { autumn: true },
    },
];

/// Write every photo under `dir` (`Photos`), in a folder per trip.
pub fn write(dir: &Path) -> std::io::Result<usize> {
    for (i, p) in PHOTOS.iter().enumerate() {
        let canvas = paint(p.kind, 1000 + i as u64);
        let folder = dir.join(p.folder);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(format!("{}.jpg", p.title)), jpeg(&canvas, p.taken))?;
    }
    Ok(PHOTOS.len())
}

fn paint(kind: Kind, seed: u64) -> Canvas {
    let mut c = Canvas::new(WIDTH, HEIGHT);
    let s = seed as u32;
    let h = HEIGHT as f32;
    match kind {
        Kind::Mountains { time, lake, fog } => {
            let (top, horizon, far, near, sun) = match time {
                Time::Dawn => {
                    (rgb(0x3b4a7a), rgb(0xf6b48f), rgb(0x8c8fb8), rgb(0x2a2c4a), Some(rgb(0xffe2b0)))
                }
                Time::Noon => (rgb(0x3d7cc9), rgb(0xbfdcf2), rgb(0x8fa9c4), rgb(0x2f4a3a), None),
                Time::Sunset => {
                    (rgb(0x2b2357), rgb(0xff8a4c), rgb(0x8a5a7a), rgb(0x1e1730), Some(rgb(0xffc06a)))
                }
                Time::Night => (rgb(0x050914), rgb(0x1b2a4a), rgb(0x2a3552), rgb(0x0a0e18), None),
            };
            let horizon_y = if lake { 0.62 } else { 0.72 };
            sky(&mut c, top, horizon, horizon_y);
            if time == Time::Night {
                stars(&mut c, 900, horizon_y, seed);
                c.disc(1180.0, 210.0, 34.0, rgb(0xf4f1e4), 1.0);
                c.glow(1180.0, 210.0, 110.0, rgb(0x6a7fa8), 0.25);
            }
            if let Some(sun) = sun {
                let (x, y) =
                    if time == Time::Dawn { (420.0, h * 0.30) } else { (980.0, h * (horizon_y - 0.30)) };
                c.glow(x, y, 260.0, sun, 0.45);
                c.disc(x, y, 38.0, mix(sun, [1.0; 3], 0.6), 1.0);
            }
            if time == Time::Noon {
                clouds(&mut c, [1.0; 3], 0.55, 0.45, s, 0.85);
            }
            let fog_color = mix(horizon, [1.0; 3], 0.3);
            let layers = 4;
            for l in 0..layers {
                let t = l as f32 / (layers - 1) as f32;
                let base = (horizon_y - 0.14 + t * 0.26) * h;
                let amp = (0.32 - t * 0.2) * h;
                let color = mix(far, near, t.powf(0.8));
                ridge(&mut c, base, amp, 2.5 + l as f32, s + l, color, if lake { horizon_y * h } else { h });
                if fog {
                    haze(&mut c, base + amp * 0.2, fog_color, 0.55 - t * 0.35);
                }
            }
            if lake {
                water(&mut c, horizon_y * h, mix(top, near, 0.5), s);
            }
        }
        Kind::Aurora => {
            sky(&mut c, rgb(0x02060f), rgb(0x0d2233), 0.62);
            stars(&mut c, 700, 0.62, seed);
            aurora(&mut c, s);
            for l in 0..3 {
                let t = l as f32 / 2.0;
                let color = mix(rgb(0x14243a), rgb(0x03070c), t);
                ridge(
                    &mut c,
                    (0.44 + t * 0.1) * h,
                    (0.14 - t * 0.04) * h,
                    3.0 + l as f32,
                    s + l,
                    color,
                    0.62 * h,
                );
            }
            water(&mut c, 0.62 * h, rgb(0x061018), s);
        }
        Kind::Dunes { dusk } => {
            let (top, horizon, light, shadow) = if dusk {
                (rgb(0x2a2050), rgb(0xf08a6a), rgb(0xc77a6a), rgb(0x3a2440))
            } else {
                (rgb(0x5aa0d8), rgb(0xf3dcb8), rgb(0xf2b46a), rgb(0x9a5a2a))
            };
            sky(&mut c, top, horizon, 0.55);
            if dusk {
                stars(&mut c, 120, 0.35, seed);
                c.glow(800.0, 0.55 * h, 400.0, rgb(0xff9a6a), 0.35);
            } else {
                c.glow(1250.0, 0.2 * h, 200.0, rgb(0xfff2c8), 0.55);
                c.disc(1250.0, 0.2 * h, 30.0, [1.0, 0.98, 0.9], 1.0);
            }
            for l in 0..5 {
                let t = l as f32 / 4.0;
                dune(
                    &mut c,
                    (0.56 + t * 0.26) * h,
                    (0.10 + t * 0.08) * h,
                    s + l,
                    mix(mix(light, horizon, 0.5), light, t),
                    mix(mix(shadow, horizon, 0.5), shadow, t),
                );
            }
        }
        Kind::Ocean { blue_hour } => {
            let (top, horizon, sea) = if blue_hour {
                (rgb(0x0e1a3a), rgb(0x4a6aa0), rgb(0x0c1a33))
            } else {
                (rgb(0x3a3a7a), rgb(0xffb070), rgb(0x1a2a4a))
            };
            let hy = 0.58;
            sky(&mut c, top, horizon, hy);
            if blue_hour {
                stars(&mut c, 200, 0.4, seed);
                clouds(&mut c, rgb(0x6a7ab0), 0.6, 0.5, s, 0.5);
            } else {
                clouds(&mut c, rgb(0xff9a7a), 0.62, 0.52, s, 0.7);
                c.glow(800.0, hy * h, 300.0, rgb(0xffa060), 0.5);
                c.disc(800.0, hy * h - 6.0, 46.0, rgb(0xfff0c0), 1.0);
            }
            water(&mut c, hy * h, sea, s);
            // A headland on the left.
            ridge_span(
                &mut c,
                0.0,
                0.32,
                hy * h - 70.0,
                60.0,
                6.0,
                s + 9,
                mix(sea, rgb(0x000000), 0.5),
                hy * h + 4.0,
            );
        }
        Kind::Forest { autumn } => {
            let (top, horizon) =
                if autumn { (rgb(0x6a9ad0), rgb(0xf0d8b0)) } else { (rgb(0x9ab8d0), rgb(0xe8eef0)) };
            sky(&mut c, top, horizon, 0.6);
            clouds(&mut c, [1.0; 3], 0.6, 0.4, s, 0.6);
            let palette: [Rgb; 4] = if autumn {
                [rgb(0xb88a6a), rgb(0xc06a2a), rgb(0x9a3a1a), rgb(0x4a2010)]
            } else {
                [rgb(0x9aaab0), rgb(0x5a7a6a), rgb(0x2f4f3a), rgb(0x12241a)]
            };
            for (l, color) in palette.iter().enumerate() {
                let t = l as f32 / 3.0;
                let base = (0.42 + t * 0.16) * h;
                let heights =
                    ridge(&mut c, base, (0.12 - t * 0.04) * h, 2.0 + l as f32, s + l as u32, *color, h);
                if l > 0 {
                    trees(
                        &mut c,
                        &heights,
                        14.0 + t * 26.0,
                        (40.0 + t * 90.0) * if autumn { 0.8 } else { 1.0 },
                        *color,
                        autumn,
                        seed + l as u64,
                    );
                }
                if !autumn && l < 3 {
                    haze(&mut c, base + 40.0, rgb(0xe8eef0), 0.35 - t * 0.1);
                }
            }
        }
    }
    c.finish(0.35, 0.025, seed);
    c
}

fn sky(c: &mut Canvas, top: Rgb, horizon: Rgb, horizon_y: f32) {
    c.shade(|_, y, p| *p = mix(top, horizon, (y / horizon_y).powf(1.6)));
}

fn stars(c: &mut Canvas, n: usize, below: f32, seed: u64) {
    let mut rng = Rng::new(seed ^ 0x5747);
    for _ in 0..n {
        let x = rng.range(0.0, c.width as f32);
        let y = rng.range(0.0, below * c.height as f32).powf(1.0) * rng.f32().sqrt();
        let b = rng.f32().powi(3);
        c.disc(x, y, 0.6 + b * 1.4, [0.9, 0.92, 1.0], 0.4 + b * 0.6);
    }
}

fn clouds(c: &mut Canvas, color: Rgb, coverage: f32, below: f32, seed: u32, alpha: f32) {
    c.shade(|x, y, p| {
        if y > below {
            return;
        }
        let n = fbm2(x * 4.0, y * 12.0, 5, seed ^ 0xc10d);
        let a = smoothstep(coverage, coverage + 0.2, n) * (1.0 - y / below).sqrt() * alpha;
        *p = mix(*p, color, a);
    });
}

fn aurora(c: &mut Canvas, seed: u32) {
    let green = rgb(0x3affa0);
    let violet = rgb(0x9a5aff);
    c.shade(|x, y, p| {
        let band = 0.22 + 0.12 * (x * 5.0 + fbm1(x * 3.0, 3, seed) * 4.0).sin() * 0.6;
        let d = (y - band) / 0.18;
        if d > -1.5 && d < 2.5 {
            let streaks = 0.5 + 0.5 * fbm2(x * 60.0, y * 2.0, 2, seed ^ 0xa0);
            let a = (-(d * d)).exp() * streaks * 0.7;
            let color = mix(green, violet, smoothstep(-0.2, -1.2, d));
            for k in 0..3 {
                p[k] += color[k] * a;
            }
        }
    });
}

/// A range of hills whose top is at `base - amp * noise`, filled with `color`
/// down to `floor`. Returns each column's top.
fn ridge(c: &mut Canvas, base: f32, amp: f32, freq: f32, seed: u32, color: Rgb, floor: f32) -> Vec<f32> {
    ridge_span(c, 0.0, 1.0, base, amp, freq, seed, color, floor)
}

#[allow(clippy::too_many_arguments)]
fn ridge_span(
    c: &mut Canvas,
    from: f32,
    to: f32,
    base: f32,
    amp: f32,
    freq: f32,
    seed: u32,
    color: Rgb,
    floor: f32,
) -> Vec<f32> {
    let w = c.width as f32;
    let mut tops = vec![f32::MAX; c.width];
    for x in (from * w) as usize..((to * w) as usize).min(c.width) {
        let u = x as f32 / w;
        // Sharper peaks: fold the noise.
        let n = fbm1(u * freq, 6, seed);
        let peak = 1.0 - (n * 2.0 - 1.0).abs();
        let mut top = base - amp * (0.4 * n + 0.6 * peak);
        if to < 1.0 || from > 0.0 {
            let edge = smoothstep(to * w, (to - 0.12) * w, x as f32).min(smoothstep(
                from * w - 1.0,
                (from + 0.05) * w,
                x as f32,
            ));
            top = floor - (floor - top) * edge;
        }
        tops[x] = top;
        let y0 = top.max(0.0) as usize;
        for y in y0..(floor as usize).min(c.height) {
            let a = (y as f32 + 1.0 - top).clamp(0.0, 1.0);
            let depth = ((y as f32 - top) / 300.0).min(1.0);
            c.blend(x, y, mix(color, [color[0] * 0.75, color[1] * 0.75, color[2] * 0.8], depth), a);
        }
    }
    tops
}

/// Fog: `color` over everything below `from`, thinning downwards.
fn haze(c: &mut Canvas, from: f32, color: Rgb, alpha: f32) {
    for y in (from.max(0.0) as usize)..c.height {
        let a = alpha * (1.0 - ((y as f32 - from) / 220.0).min(1.0));
        for x in 0..c.width {
            c.blend(x, y, color, a);
        }
    }
}

/// The scene above `horizon` mirrored below it, rippled and tinted with `tint`.
fn water(c: &mut Canvas, horizon: f32, tint: Rgb, seed: u32) {
    let hy = horizon as usize;
    for y in hy..c.height {
        let depth = (y - hy) as f32 / (c.height - hy) as f32;
        let src_y = (2.0 * horizon - y as f32).clamp(0.0, horizon - 1.0);
        for x in 0..c.width {
            let ripple =
                (fbm2(x as f32 * 0.004, y as f32 * 0.08, 3, seed ^ 0x3a7e) - 0.5) * (6.0 + depth * 40.0);
            let sx = (x as f32 + ripple).clamp(0.0, c.width as f32 - 1.0) as usize;
            let reflected = c.get(sx, src_y as usize);
            let p = mix(reflected, tint, 0.3 + depth * 0.45);
            c.set(x, y, p);
        }
    }
}

/// A dune: a smooth ridge lit from the left, darker on the faces turned away.
fn dune(c: &mut Canvas, base: f32, amp: f32, seed: u32, light: Rgb, shadow: Rgb) {
    let w = c.width;
    let top = |x: usize| base - amp * fbm1(x as f32 / w as f32 * 2.2, 3, seed);
    for x in 0..w {
        let t = top(x);
        let slope = top((x + 1).min(w - 1)) - top(x.saturating_sub(1));
        let lit = smoothstep(1.2, -1.2, slope);
        for y in (t.max(0.0) as usize)..c.height {
            let a = (y as f32 + 1.0 - t).clamp(0.0, 1.0);
            let ripple = 0.025
                * (((y as f32 - t) * 0.09 + x as f32 * 0.02 + fbm1(x as f32 * 0.004, 2, seed) * 12.0).sin());
            let mut color = mix(shadow, light, lit * (1.0 - ((y as f32 - t) / 600.0).min(0.6)) + ripple);
            if y as f32 - t < 2.5 && lit > 0.5 {
                color = mix(color, [1.0, 0.95, 0.85], 0.25);
            }
            c.blend(x, y, color, a);
        }
    }
}

/// Trees standing on `tops`: pines, or round autumn crowns.
fn trees(c: &mut Canvas, tops: &[f32], spacing: f32, height: f32, color: Rgb, round: bool, seed: u64) {
    let mut rng = Rng::new(seed ^ 0x7ee5);
    let mut x = rng.range(0.0, spacing);
    while (x as usize) < tops.len() {
        let ground = tops[x as usize] + 4.0;
        let th = height * rng.range(0.6, 1.2);
        let shade = rng.range(0.7, 1.15);
        let col = [color[0] * shade, color[1] * shade, color[2] * shade];
        if round {
            let r = th * 0.3;
            c.disc(x, ground - th * 0.55, r, col, 1.0);
            c.disc(x - r * 0.5, ground - th * 0.45, r * 0.8, col, 1.0);
            c.disc(x + r * 0.5, ground - th * 0.45, r * 0.8, col, 1.0);
        } else {
            let half = th * 0.22;
            for y in ((ground - th).max(0.0) as usize)..(ground as usize).min(c.height) {
                let f = (y as f32 - (ground - th)) / th;
                let hw = half * f;
                for xx in ((x - hw).max(0.0) as usize)..((x + hw) as usize).min(c.width) {
                    let edge = (hw - (xx as f32 - x).abs()).clamp(0.0, 1.0);
                    c.blend(xx, y, col, edge);
                }
            }
        }
        x += spacing * rng.range(0.6, 1.4);
    }
}

/// The canvas as a JPEG whose EXIF says when it was "taken".
fn jpeg(c: &Canvas, taken: &str) -> Vec<u8> {
    let mut plain = Vec::new();
    jpeg_encoder::Encoder::new(&mut plain, 86)
        .encode(&c.bytes(), c.width as u16, c.height as u16, jpeg_encoder::ColorType::Rgb)
        .expect("a JPEG");
    let tiff = exif_block(taken);
    // An APP1 segment holding "Exif\0\0" and the TIFF block, right after SOI.
    let mut out = plain[..2].to_vec();
    out.extend([0xff, 0xe1]);
    out.extend(((tiff.len() + 8) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(&tiff);
    out.extend(&plain[2..]);
    out
}

fn exif_block(taken: &str) -> Vec<u8> {
    use exif::experimental::Writer;
    use exif::{Field, In, Tag, Value};
    let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
    let fields = [
        Field { tag: Tag::Software, ifd_num: In::PRIMARY, value: ascii("idealos demo-content") },
        Field { tag: Tag::Make, ifd_num: In::PRIMARY, value: ascii("Ideal OS") },
        Field { tag: Tag::Model, ifd_num: In::PRIMARY, value: ascii("Demo Painter") },
        Field { tag: Tag::DateTimeOriginal, ifd_num: In::PRIMARY, value: ascii(taken) },
    ];
    let mut w = Writer::new();
    for f in &fields {
        w.push_field(f);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    w.write(&mut out, false).expect("EXIF writes");
    out.into_inner()
}

#[cfg(test)]
pub fn sample_jpeg() -> Vec<u8> {
    let mut c = Canvas::new(64, 48);
    c.shade(|x, y, p| *p = [x, y, 0.5]);
    jpeg(&c, "2026:03:14 06:42:10")
}
