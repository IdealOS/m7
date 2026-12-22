//! A picture of a view, and the rows of it that each job works out.

use std::time::Duration;

use crate::fractal::{Palette, View, escape};

/// How long a rough picture should take at most, to keep up with the pointer and
/// leave the compositor time to show it, 60 times a second.
const QUICK: Duration = Duration::from_millis(12);

/// How rough a rough picture is: each of its pixels stands for this many of the
/// screen's, each way. More where that's too slow, fewer where there's time.
pub struct Roughness(u32);

impl Roughness {
    pub fn new() -> Roughness {
        Roughness(4)
    }

    pub fn cell(&self) -> u32 {
        self.0
    }

    /// Set the next one's, after one that took `time`. (Half as many pixels each way
    /// are a quarter of the work.)
    pub fn after(&mut self, time: Duration) {
        if time > QUICK {
            self.0 = (self.0 * 2).min(16);
        } else if time < QUICK / 5 {
            self.0 = (self.0 / 2).max(4);
        }
    }
}

/// A picture of `view`, being worked out.
#[derive(Default)]
pub struct Picture {
    view: View,
    /// The size of the whole, in the screen's pixels.
    full: (u32, u32),
    /// How many of those each pixel stands for, each way.
    cell: u32,
    pub width: u32,
    pub height: u32,
    /// RGBA, top row first.
    pub rgba: Vec<u8>,
}

impl Picture {
    /// `view` in few pixels, for a `w` × `h` picture.
    pub fn rough(view: View, w: u32, h: u32, cell: u32) -> Picture {
        let (width, height) = (w.div_ceil(cell), h.div_ceil(cell));
        let rgba = vec![0; width as usize * height as usize * 4];
        Picture { view, full: (w, h), cell, width, height, rgba }
    }

    pub fn is_rough(&self) -> bool {
        self.cell > 1
    }

    pub fn is_of(&self, view: View, w: u32, h: u32) -> bool {
        self.view == view && self.full == (w, h)
    }

    /// The same with every pixel, which are as this one has them until they're drawn.
    pub fn in_full(&self) -> Picture {
        let (width, height) = self.full;
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let at = (y / self.cell * self.width + x / self.cell) as usize * 4;
                rgba.extend(&self.rgba[at..at + 4]);
            }
        }
        Picture { view: self.view, full: self.full, cell: 1, width, height, rgba }
    }

    /// All of it, `rows` at a time.
    pub fn in_rows(&self, rows: u32) -> Vec<Rows> {
        let (view, full, cell) = (self.view, self.full, self.cell);
        let rows_from = |from: u32| Rows { view, full, cell, from, to: (from + rows).min(self.height) };
        (0..self.height).step_by(rows.max(1) as usize).map(rows_from).collect()
    }

    /// Put in `rows`, now that they've been drawn.
    pub fn put(&mut self, rows: &Rows, pixels: &[u8]) {
        let at = rows.from as usize * self.width as usize * 4;
        self.rgba[at..at + pixels.len()].copy_from_slice(pixels);
    }
}

/// Some rows of a [`Picture`], to be drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rows {
    view: View,
    full: (u32, u32),
    cell: u32,
    from: u32,
    to: u32,
}

impl Rows {
    /// As a job's input.
    pub fn write(&self) -> Vec<u8> {
        let View { x, y, tall } = self.view;
        let floats = [x, y, tall].into_iter().flat_map(f64::to_le_bytes);
        let whole = [self.full.0, self.full.1, self.cell, self.from, self.to];
        floats.chain(whole.into_iter().flat_map(u32::to_le_bytes)).collect()
    }

    pub fn read(mut job: &[u8]) -> Rows {
        fn next<const N: usize>(job: &mut &[u8]) -> [u8; N] {
            let (first, rest) = job.split_first_chunk().expect("a whole job");
            *job = rest;
            *first
        }
        let mut float = || f64::from_le_bytes(next(&mut job));
        let view = View { x: float(), y: float(), tall: float() };
        let mut whole = || u32::from_le_bytes(next(&mut job));
        Rows { view, full: (whole(), whole()), cell: whole(), from: whole(), to: whole() }
    }

    /// Their pixels.
    pub fn draw(&self) -> Vec<u8> {
        thread_local! {
            static COLOURS: Palette = Palette::new();
        }
        let ((w, h), steps) = (self.full, self.view.steps());
        // The middle of the pixels each stands for.
        let middle = |v: u32| (f64::from(v) + 0.5) * f64::from(self.cell);
        COLOURS.with(|colours| {
            let pixel = |x, y| {
                let (cx, cy) = self.view.point(middle(x), middle(y), w, h);
                colours.colour(escape(cx, cy, steps))
            };
            (self.from..self.to)
                .flat_map(|y| (0..w.div_ceil(self.cell)).flat_map(move |x| pixel(x, y)))
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fractal::WHOLE;

    #[test]
    fn slow_pictures_are_rougher() {
        let mut r = Roughness::new();
        for (ms, cell) in [(1, 4), (15, 8), (5, 8), (100, 16), (100, 16), (1, 8), (1, 4)] {
            r.after(Duration::from_millis(ms));
            assert_eq!(r.cell(), cell, "after {ms} ms");
        }
    }

    /// `picture`, worked out `rows` at a time, the last first.
    fn drawn(mut picture: Picture, rows: u32) -> Picture {
        for rows in picture.in_rows(rows).iter().rev() {
            let pixels = Rows::read(&rows.write()).draw();
            picture.put(rows, &pixels);
        }
        picture
    }

    #[test]
    fn a_picture_is_the_same_however_its_divided() {
        let rough = drawn(Picture::rough(WHOLE, 90, 61, 4), 5);
        assert_eq!((rough.width, rough.height, rough.rgba.len()), (23, 16, 23 * 16 * 4));
        assert_eq!(rough.in_full().rgba[..4], rough.rgba[..4], "rough until it's drawn");
        let one = drawn(rough.in_full(), 61);
        assert!(one.rgba == drawn(rough.in_full(), 4).rgba);
        assert!(one.rgba == drawn(rough.in_full(), 1).rgba);
        assert!(one.is_of(WHOLE, 90, 61) && !one.is_rough());
        // The set is black, and its middle is in the picture.
        let middle = (30 * 90 + 45) * 4;
        assert_eq!(one.rgba[middle..middle + 4], [0, 0, 0, 255]);
    }

    /// Any size over any roughness: every pixel is drawn.
    #[test]
    fn every_pixel_is_drawn() {
        for (w, h) in [(1, 1), (17, 3), (3, 17), (33, 64)] {
            for cell in [4, 8, 16] {
                let rough = drawn(Picture::rough(WHOLE, w, h, cell), 3);
                let full = drawn(rough.in_full(), 4);
                assert_eq!(full.rgba.len(), (w * h * 4) as usize);
                assert!(rough.rgba.iter().chain(&full.rgba).skip(3).step_by(4).all(|a| *a == 255));
            }
        }
    }
}
