//! Reading and comparing pictures.

#![allow(dead_code)]

use std::path::Path;

/// A picture: 8-bit RGBA, not premultiplied.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    pub fn of(pixmap: &simplehtml_paint::tiny_skia::Pixmap) -> Picture {
        let pixels = pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        Picture { width: pixmap.width(), height: pixmap.height(), pixels }
    }

    pub fn read(path: &Path) -> Option<Picture> {
        let file = std::fs::File::open(path).ok()?;
        let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let px = &buf[..info.buffer_size()];
        let pixels = match info.color_type {
            png::ColorType::Rgba => px.to_vec(),
            png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
            _ => return None,
        };
        Some(Picture { width: info.width, height: info.height, pixels })
    }

    pub fn save(&self, path: &Path) {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&self.pixels).unwrap();
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        self.pixels[i..i + 4].try_into().unwrap()
    }

    /// Whether the pixel at `x`, `y` differs from a neighbour by `edge` or
    /// more in a channel.
    fn at_edge(&self, x: u32, y: u32, edge: u8) -> bool {
        let p = self.pixel(x, y);
        [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| {
            let (nx, ny) = (x as i32 + dx, y as i32 + dy);
            if nx < 0 || ny < 0 || nx >= self.width as i32 || ny >= self.height as i32 {
                return false;
            }
            let q = self.pixel(nx as u32, ny as u32);
            p.iter().zip(q).any(|(a, b)| a.abs_diff(b) >= edge)
        })
    }
}

/// How two pictures differ: the pixels off by more than `tolerance` in a
/// channel and at no edge (a change of `edge` or more beside them) in either,
/// with a picture of them (red where they differ, `expected` faded
/// elsewhere). None for pictures of different sizes.
pub fn differences(
    expected: &Picture,
    actual: &Picture,
    tolerance: u8,
    edge: u8,
) -> Option<(usize, Picture)> {
    if (expected.width, expected.height) != (actual.width, actual.height) {
        return None;
    }
    let mut bad = 0;
    let mut pixels = Vec::with_capacity(expected.pixels.len());
    for y in 0..expected.height {
        for x in 0..expected.width {
            let (e, a) = (expected.pixel(x, y), actual.pixel(x, y));
            let off = e.iter().zip(a).any(|(p, q)| p.abs_diff(q) > tolerance);
            if off && !expected.at_edge(x, y, edge) && !actual.at_edge(x, y, edge) {
                bad += 1;
                pixels.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                pixels.extend(e[..3].iter().map(|&c| 255 - (255 - c) / 4));
                pixels.push(255);
            }
        }
    }
    Some((bad, Picture { width: expected.width, height: expected.height, pixels }))
}
