//! Drawing a view a little at a time, so that the app keeps up with the pointer
//! however long the whole picture takes.

use std::time::{Duration, Instant};

use crate::fractal::{Palette, View, escape};

/// How long a rough picture should take at most, to keep up with the pointer.
const QUICK: Duration = Duration::from_millis(25);

/// RGBA pixels, rows top first.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    /// How many pixels of the whole picture each stands for, each way.
    cell: u32,
    pub rgba: Vec<u8>,
}

/// How rough a rough picture is: it has one pixel for this many each way. More where
/// that's too slow, less where there's time.
pub struct Roughness(u32);

impl Roughness {
    pub fn new() -> Roughness {
        Roughness(4)
    }

    /// The next one's, after one that took `time`. (Half as many each way is a
    /// quarter of the work.)
    fn after(&mut self, time: Duration) {
        if time > QUICK {
            self.0 = (self.0 * 2).min(16);
        } else if time < QUICK / 5 {
            self.0 = (self.0 / 2).max(4);
        }
    }

    /// `view` in few pixels, for a `w` × `h` picture.
    pub fn draw(&mut self, view: View, w: u32, h: u32, colours: &Palette) -> Pixels {
        let began = Instant::now();
        let pixels = rough(view, w, h, self.0, colours);
        self.after(began.elapsed());
        pixels
    }
}

fn rough(view: View, w: u32, h: u32, cell: u32, colours: &Palette) -> Pixels {
    let (width, height) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            // The middle of the pixels it stands for.
            let middle = |v: u32| f64::from(v * cell) + f64::from(cell) / 2.0;
            let (cx, cy) = view.point(middle(x), middle(y), w, h);
            rgba.extend(colours.colour(escape(cx, cy, view.steps())));
        }
    }
    Pixels { width, height, cell, rgba }
}

/// A picture being drawn, over a rough one of the same view.
pub struct Picture {
    view: View,
    pub pixels: Pixels,
    /// Rows drawn.
    done: u32,
    /// Time spent on them.
    pub spent: Duration,
}

impl Picture {
    pub fn over(rough: &Pixels, view: View, width: u32, height: u32) -> Picture {
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let at = (y / rough.cell * rough.width + x / rough.cell) as usize * 4;
                rgba.extend(&rough.rgba[at..at + 4]);
            }
        }
        let pixels = Pixels { width, height, cell: 1, rgba };
        Picture { view, pixels, done: 0, spent: Duration::ZERO }
    }

    /// Draw more of it, for about `time`: whether it's finished.
    pub fn more(&mut self, time: Duration, colours: &Palette) -> bool {
        let began = Instant::now();
        let Pixels { width, height, rgba, .. } = &mut self.pixels;
        let steps = self.view.steps();
        while self.done < *height {
            let row = self.done as usize * *width as usize * 4;
            for (x, pixel) in (0..*width).zip(rgba[row..].chunks_exact_mut(4)) {
                let middle = |v: u32| f64::from(v) + 0.5;
                let (cx, cy) = self.view.point(middle(x), middle(self.done), *width, *height);
                pixel.copy_from_slice(&colours.colour(escape(cx, cy, steps)));
            }
            self.done += 1;
            // After a row, so that every turn gets somewhere.
            if began.elapsed() >= time {
                break;
            }
        }
        self.spent += began.elapsed();
        self.done == *height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fractal::WHOLE;

    #[test]
    fn slow_pictures_are_rougher() {
        let mut r = Roughness::new();
        for (ms, cell) in [(1, 4), (30, 8), (10, 8), (100, 16), (100, 16), (1, 8), (1, 4)] {
            r.after(Duration::from_millis(ms));
            assert_eq!(r.0, cell, "after {ms} ms");
        }
        // Any size over any roughness: every pixel comes from somewhere.
        for (w, h) in [(1, 1), (17, 3), (3, 17), (33, 64)] {
            for cell in [4, 8, 16] {
                let few = rough(WHOLE, w, h, cell, &Palette::new());
                assert_eq!(Picture::over(&few, WHOLE, w, h).pixels.rgba.len(), (w * h * 4) as usize);
            }
        }
    }

    #[test]
    fn a_picture_is_the_same_however_its_divided() {
        let colours = Palette::new();
        let (w, h) = (90, 61);
        let rough = rough(WHOLE, w, h, 4, &colours);
        assert_eq!((rough.width, rough.height, rough.rgba.len()), (23, 16, 23 * 16 * 4));
        let mut one = Picture::over(&rough, WHOLE, w, h);
        assert_eq!(one.pixels.rgba.len(), 90 * 61 * 4);
        assert_eq!(one.pixels.rgba[..4], rough.rgba[..4], "rough until it's drawn");
        assert!(one.more(Duration::from_secs(60), &colours));
        let mut bits = Picture::over(&rough, WHOLE, w, h);
        let mut turns = 1;
        while !bits.more(Duration::from_nanos(1), &colours) {
            turns += 1;
        }
        assert!(turns > 1);
        assert!(one.pixels.rgba == bits.pixels.rgba);
        // The set is black, and its middle is in the picture.
        let middle = (30 * 90 + 45) * 4;
        assert_eq!(one.pixels.rgba[middle..middle + 4], [0, 0, 0, 255]);
    }
}
