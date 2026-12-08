//! A small RGB canvas and the noise the photos and album covers are drawn with.

/// A seeded random number generator (xorshift64*): the same seed gives the same
/// library every time.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// In [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// In [lo, hi).
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }

    /// In 0..n.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// A colour, each channel in [0, 1].
pub type Rgb = [f32; 3];

pub fn rgb(hex: u32) -> Rgb {
    [((hex >> 16) & 0xff) as f32 / 255.0, ((hex >> 8) & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0]
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

/// Smooth value noise in [0, 1].
pub fn noise2(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let a = hash(xi, yi, seed);
    let b = hash(xi + 1, yi, seed);
    let c = hash(xi, yi + 1, seed);
    let d = hash(xi + 1, yi + 1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

/// Fractal noise: `octaves` of [`noise2`], each twice as fine and half as strong,
/// in about [0, 1].
pub fn fbm2(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut freq, mut total) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves {
        sum += amp * noise2(x * freq, y * freq, seed.wrapping_add(o * 101));
        total += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / total
}

pub fn fbm1(x: f32, octaves: u32, seed: u32) -> f32 {
    fbm2(x, 0.5, octaves, seed)
}

/// Pixels, row by row.
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub px: Vec<Rgb>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Canvas {
        Canvas { width, height, px: vec![[0.0; 3]; width * height] }
    }

    pub fn get(&self, x: usize, y: usize) -> Rgb {
        self.px[y * self.width + x]
    }

    pub fn set(&mut self, x: usize, y: usize, c: Rgb) {
        self.px[y * self.width + x] = c;
    }

    /// Blend `c` over the pixel by `alpha`.
    pub fn blend(&mut self, x: usize, y: usize, c: Rgb, alpha: f32) {
        let i = y * self.width + x;
        self.px[i] = mix(self.px[i], c, alpha);
    }

    /// Add light: `c` times `amount`.
    pub fn add(&mut self, x: usize, y: usize, c: Rgb, amount: f32) {
        let p = &mut self.px[y * self.width + x];
        for k in 0..3 {
            p[k] += c[k] * amount;
        }
    }

    /// Run `f(x, y, pixel)` over every pixel, x and y in [0, 1).
    pub fn shade(&mut self, mut f: impl FnMut(f32, f32, &mut Rgb)) {
        let (w, h) = (self.width as f32, self.height as f32);
        for y in 0..self.height {
            for x in 0..self.width {
                let i = y * self.width + x;
                f(x as f32 / w, y as f32 / h, &mut self.px[i]);
            }
        }
    }

    /// A soft-edged disc of `c` at (`cx`, `cy`) with radius `r`, in pixels.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Rgb, alpha: f32) {
        let (x0, x1) = ((cx - r - 2.0).max(0.0) as usize, ((cx + r + 2.0) as usize).min(self.width));
        let (y0, y1) = ((cy - r - 2.0).max(0.0) as usize, ((cy + r + 2.0) as usize).min(self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0) * alpha;
                if a > 0.0 {
                    self.blend(x, y, c, a);
                }
            }
        }
    }

    /// A glow: light that falls off from (`cx`, `cy`) over `r` pixels.
    pub fn glow(&mut self, cx: f32, cy: f32, r: f32, c: Rgb, strength: f32) {
        let (w, h) = (self.width, self.height);
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / r;
                if d < 3.0 {
                    let a = (-d * d * 2.0).exp() * strength;
                    self.add(x, y, c, a);
                }
            }
        }
    }

    /// Darker corners, a little grain, and every channel back in [0, 1].
    pub fn finish(&mut self, vignette: f32, grain: f32, seed: u64) {
        let mut rng = Rng::new(seed);
        let (w, h) = (self.width as f32, self.height as f32);
        for y in 0..self.height {
            for x in 0..self.width {
                let (dx, dy) = (x as f32 / w - 0.5, y as f32 / h - 0.5);
                let v = 1.0 - vignette * (dx * dx + dy * dy) * 2.0;
                let n = (rng.f32() - 0.5) * grain;
                let p = &mut self.px[y * self.width + x];
                for k in 0..3 {
                    p[k] = (p[k] * v + n).clamp(0.0, 1.0);
                }
            }
        }
    }

    /// 8-bit RGB, with gamma left as drawn (the colours are chosen in sRGB).
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 3);
        for p in &self.px {
            for k in 0..3 {
                out.push((p[k].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
        out
    }

    pub fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
            enc.set_color(png::ColorType::Rgb);
            let mut w = enc.write_header().expect("a PNG header");
            w.write_image_data(&self.bytes()).expect("PNG pixels");
        }
        out
    }
}
