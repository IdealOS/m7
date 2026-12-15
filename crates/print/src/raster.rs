//! PWG raster (PWG 5102.4): `RaS2`, then for each page a 1796-byte header, big-endian,
//! and its rows, compressed. A row is preceded by how many more rows are the same;
//! within it, a byte below 128 says how many more times the next pixel repeats, and
//! one above 128 that 257 less it pixels follow as they are.

use std::io::{self, Write};

/// What starts a PWG raster file.
pub const SYNC: &[u8; 4] = b"RaS2";
/// A page header's length.
pub const HEADER: usize = 1796;
/// The most rows one repeat count covers, and the most pixels one run does.
const MAX_ROWS: usize = 256;
const MAX_RUN: usize = 128;

/// What a page's header says.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    /// One grey byte a pixel (`sgray_8`) instead of three of sRGB (`srgb_8`).
    pub gray: bool,
    /// The paper's PWG name ("na_letter_8.5x11in") and size, in points.
    pub media: String,
    pub points: (u32, u32),
    pub duplex: bool,
    /// The back is read by turning the sheet over its short edge.
    pub tumble: bool,
    /// The rows of this page run right to left, or bottom to top: what the
    /// printer asks for on the back of a sheet.
    pub mirror_x: bool,
    pub mirror_y: bool,
    /// How many pages the job has.
    pub pages: u32,
}

impl Page {
    fn pixel(&self) -> usize {
        if self.gray { 1 } else { 3 }
    }

    /// The header's bytes. Fields not set here are zero, which means the printer's
    /// own choice.
    pub fn header(&self) -> Vec<u8> {
        let mut h = vec![0; HEADER];
        let mut text = |at: usize, s: &str| {
            let s = &s.as_bytes()[..s.len().min(63)];
            h[at..at + s.len()].copy_from_slice(s);
        };
        text(0, "PwgRaster");
        text(1732, &self.media);
        let bytes = self.pixel() as u32;
        let feed = |mirrored: bool| if mirrored { u32::MAX } else { 1 }; // -1 or 1
        let words = [
            (272, u32::from(self.duplex)),
            (276, self.dpi),
            (280, self.dpi),
            (340, 1), // copies: the job's attributes say how many
            (352, self.points.0),
            (356, self.points.1),
            (368, u32::from(self.tumble)),
            (372, self.width),
            (376, self.height),
            (384, 8),         // bits a colour
            (388, bytes * 8), // and a pixel
            (392, self.width * bytes),
            (400, if self.gray { 18 } else { 19 }), // sGray, sRGB
            (420, bytes),
            (452, self.pages),
            (456, feed(self.mirror_x)),
            (460, feed(self.mirror_y)),
            // The image's box: the whole sheet.
            (472, self.width),
            (476, self.height),
        ];
        for (at, value) in words {
            h[at..at + 4].copy_from_slice(&value.to_be_bytes());
        }
        h
    }
}

/// Writes a raster, a row at a time.
pub struct Raster<W: Write> {
    out: W,
    /// The page begun: its pixels' size, its rows' length and how many are to come.
    pixel: usize,
    row_bytes: usize,
    left: u32,
    /// The row last given, and how many times.
    last: Vec<u8>,
    same: usize,
    packed: Vec<u8>,
}

impl<W: Write> Raster<W> {
    pub fn new(mut out: W) -> io::Result<Raster<W>> {
        out.write_all(SYNC)?;
        Ok(Raster { out, pixel: 1, row_bytes: 0, left: 0, last: Vec::new(), same: 0, packed: Vec::new() })
    }

    /// Start a page; every row of the one before must have been given.
    pub fn page(&mut self, page: &Page) -> io::Result<()> {
        self.check_ended()?;
        (self.pixel, self.left) = (page.pixel(), page.height);
        self.row_bytes = page.width as usize * self.pixel;
        self.out.write_all(&page.header())
    }

    /// The page's next row.
    pub fn row(&mut self, row: &[u8]) -> io::Result<()> {
        if self.left == 0 || row.len() != self.row_bytes {
            return Err(io::Error::other("a row that isn't the page's"));
        }
        self.left -= 1;
        if self.same > 0 && self.same < MAX_ROWS && self.last == row {
            self.same += 1;
        } else {
            self.write_last()?;
            self.last.clear();
            self.last.extend_from_slice(row);
            self.same = 1;
        }
        if self.left == 0 { self.write_last() } else { Ok(()) }
    }

    /// The raster is complete: what it was written to.
    pub fn finish(self) -> io::Result<W> {
        self.check_ended()?;
        Ok(self.out)
    }

    fn check_ended(&self) -> io::Result<()> {
        if self.left > 0 { Err(io::Error::other("a page is missing rows")) } else { Ok(()) }
    }

    fn write_last(&mut self) -> io::Result<()> {
        if self.same == 0 {
            return Ok(());
        }
        self.packed.clear();
        self.packed.push((self.same - 1) as u8);
        pack(&self.last, self.pixel, &mut self.packed);
        self.same = 0;
        self.out.write_all(&self.packed)
    }
}

/// Compress `row`, whose pixels are `size` bytes, onto `out`.
fn pack(row: &[u8], size: usize, out: &mut Vec<u8>) {
    let count = row.len() / size;
    let pixel = |i: usize| &row[i * size..(i + 1) * size];
    let mut at = 0;
    while at < count {
        let limit = count.min(at + MAX_RUN);
        let mut end = at + 1;
        while end < limit && pixel(end) == pixel(at) {
            end += 1;
        }
        if end - at == 1 {
            // Pixels as they are, up to where two the same begin a run.
            while end < limit && (end + 1 == count || pixel(end) != pixel(end + 1)) {
                end += 1;
            }
        }
        let n = end - at;
        if n > 1 && pixel(at) != pixel(at + 1) {
            out.push((257 - n) as u8);
            out.extend_from_slice(&row[at * size..end * size]);
        } else {
            out.push((n - 1) as u8);
            out.extend_from_slice(pixel(at));
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(width: u32, height: u32, gray: bool) -> Page {
        Page {
            width,
            height,
            dpi: 600,
            gray,
            media: "na_letter_8.5x11in".into(),
            points: (612, 792),
            duplex: false,
            tumble: false,
            mirror_x: false,
            mirror_y: false,
            pages: 1,
        }
    }

    fn packed(row: &[u8], size: usize) -> Vec<u8> {
        let mut out = Vec::new();
        pack(row, size, &mut out);
        out
    }

    /// Read a page's rows back, as a printer would: the rows, and what's left.
    fn unpack(mut data: &[u8], row_bytes: usize, size: usize, height: usize) -> (Vec<Vec<u8>>, &[u8]) {
        let mut rows = Vec::new();
        while rows.len() < height {
            let times = data[0] as usize + 1;
            data = &data[1..];
            let mut row = Vec::new();
            while row.len() < row_bytes {
                let n = data[0] as usize;
                assert_ne!(n, 128, "reserved");
                let (take, repeat) = if n < 128 { (1, n + 1) } else { (257 - n, 1) };
                for _ in 0..repeat {
                    row.extend_from_slice(&data[1..1 + take * size]);
                }
                data = &data[1 + take * size..];
            }
            assert_eq!(row.len(), row_bytes, "runs end with their row");
            rows.extend(std::iter::repeat_n(row, times));
        }
        assert_eq!(rows.len(), height);
        (rows, data)
    }

    #[test]
    fn rows_pack_as_the_standard_says() {
        assert_eq!(packed(&[9; 5], 1), [4, 9]);
        assert_eq!(packed(&[1, 2, 3], 1), [254, 1, 2, 3]);
        assert_eq!(packed(&[7], 1), [0, 7], "one pixel is a run of one");
        assert_eq!(packed(&[1, 2, 2, 2], 1), [0, 1, 2, 2]);
        assert_eq!(packed(&[255, 0, 0, 255, 0, 0, 0, 0, 255], 3), [1, 255, 0, 0, 0, 0, 0, 255]);
        assert_eq!(packed(&[5; 200], 1), [127, 5, 71, 5], "at most 128 to a run");
    }

    #[test]
    fn any_rows_come_back_as_they_were() {
        let mut seed = 5u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % below
        };
        for (gray, colours) in [(true, 2), (true, 250), (false, 2), (false, 250)] {
            let p = page(301, 600, gray);
            let mut rows: Vec<Vec<u8>> = Vec::new();
            for y in 0..600 {
                // Plenty of rows the same, more than one count covers.
                let again = (100..400).contains(&y) || random(3) == 0;
                let row = match rows.last() {
                    Some(last) if again => last.clone(),
                    _ => (0..301 * p.pixel()).map(|_| random(colours) as u8).collect(),
                };
                rows.push(row);
            }
            let mut r = Raster::new(Vec::new()).unwrap();
            for _ in 0..2 {
                r.page(&p).unwrap();
                rows.iter().for_each(|row| r.row(row).unwrap());
            }
            let out = r.finish().unwrap();
            assert_eq!(&out[..4], SYNC);
            let (first, rest) = unpack(&out[4 + HEADER..], 301 * p.pixel(), p.pixel(), 600);
            assert!(first == rows);
            assert_eq!(rest[..HEADER], p.header());
            let (second, rest) = unpack(&rest[HEADER..], 301 * p.pixel(), p.pixel(), 600);
            assert!(second == rows && rest.is_empty());
        }
    }

    #[test]
    fn a_header_says_what_the_page_is() {
        let h = Page { duplex: true, mirror_x: true, pages: 3, ..page(5100, 6600, false) }.header();
        let word = |at: usize| u32::from_be_bytes(h[at..at + 4].try_into().unwrap());
        assert_eq!(h.len(), 1796);
        assert!(h.starts_with(b"PwgRaster\0"));
        assert!(h[1732..].starts_with(b"na_letter_8.5x11in\0"));
        assert_eq!((word(272), word(368)), (1, 0), "two-sided, long edge");
        assert_eq!((word(276), word(280)), (600, 600));
        assert_eq!((word(352), word(356)), (612, 792));
        assert_eq!((word(372), word(376), word(392)), (5100, 6600, 15300));
        assert_eq!((word(384), word(388), word(400), word(420)), (8, 24, 19, 3));
        assert_eq!((word(452), word(456), word(460)), (3, u32::MAX, 1));
    }

    #[test]
    fn rows_must_be_the_pages() {
        let mut r = Raster::new(Vec::new()).unwrap();
        assert!(r.row(&[0; 4]).is_err(), "no page yet");
        r.page(&page(4, 2, true)).unwrap();
        assert!(r.row(&[0; 5]).is_err(), "too long");
        r.row(&[0; 4]).unwrap();
        assert!(r.page(&page(4, 2, true)).is_err(), "a row is missing");
        r.row(&[0; 4]).unwrap();
        assert!(r.row(&[0; 4]).is_err(), "one too many");
        assert!(r.finish().is_ok());
    }
}
