//! The compute benchmarks, shared by the guest and the host (for the native
//! number). `js/compute.js` is the same code in JavaScript.

/// Blurs `passes` times a `w` by `h` grey picture with a 5x5 box; a checksum.
pub fn blur(w: usize, h: usize, passes: usize) -> u32 {
    let mut src: Vec<u8> = (0..w * h).map(|i| ((i * 31) ^ (i >> 7)) as u8).collect();
    let mut dst = vec![0u8; w * h];
    for _ in 0..passes {
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                let mut sum = 0u32;
                for dy in 0..5 {
                    let row = (y + dy - 2) * w + x - 2;
                    for dx in 0..5 {
                        sum += u32::from(src[row + dx]);
                    }
                }
                dst[y * w + x] = (sum / 25) as u8;
            }
        }
        std::mem::swap(&mut src, &mut dst);
    }
    src.iter().fold(0u32, |a, &v| a.wrapping_mul(31).wrapping_add(u32::from(v)))
}

/// Iterations in all over a `w` by `h` Mandelbrot picture, `max` at most each.
pub fn mandelbrot(w: usize, h: usize, max: u32) -> u32 {
    let mut total = 0u32;
    for py in 0..h {
        for px in 0..w {
            let cx = px as f64 / w as f64 * 3.5 - 2.5;
            let cy = py as f64 / h as f64 * 2.0 - 1.0;
            let (mut x, mut y, mut n) = (0.0f64, 0.0f64, 0u32);
            while n < max && x * x + y * y <= 4.0 {
                let t = x * x - y * y + cx;
                y = 2.0 * x * y + cy;
                x = t;
                n += 1;
            }
            total = total.wrapping_add(n);
        }
    }
    total
}
