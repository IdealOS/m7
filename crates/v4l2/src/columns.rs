//! The Pi 4's HEVC decoder's frames: columns 128 bytes wide, one after another, each its
//! rows of luma and then its rows of chroma (Cb and Cr in turn).

/// A column's width in bytes.
pub const COLUMN: u32 = 128;

/// How frames are laid out in their buffers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// The coded size.
    pub width: u32,
    pub height: u32,
    /// The part of it to show.
    /// left, top, width and height.
    pub visible: (u32, u32, u32, u32),
    /// Three 10-bit samples to a little-endian 32-bit word, rather than 8-bit samples.
    pub ten: bool,
    pub columns: u32,
    /// Rows from the start of one column to the next.
    pub column_rows: u32,
    /// Rows of luma in a column (padding included), after which its chroma starts.
    pub luma_rows: u32,
    /// Bytes in a buffer.
    pub bytes: u32,
}

impl Layout {
    /// Samples across a column.
    pub fn across(&self) -> u32 {
        if self.ten { COLUMN / 4 * 3 } else { COLUMN }
    }

    /// Where row `row` of column `column` starts, counting luma's rows (or chroma's).
    pub fn at(&self, column: u32, row: u32, chroma: bool) -> usize {
        let row = if chroma { self.luma_rows + row } else { row };
        (column * self.column_rows + row) as usize * COLUMN as usize
    }

    /// The visible picture as planes one after another: Y, then Cb and Cr at half the
    /// size, a sample to each value. An error if `frame` is too short.
    pub fn planes(&self, frame: &[u8]) -> Result<Vec<u16>, String> {
        let (left, top, width, height) = self.visible;
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let mut out = Vec::with_capacity((width * height + 2 * cw * ch) as usize);
        // A row at a time, as the frame is slow to read.
        let mut row = Vec::new();
        for y in 0..height {
            self.row(frame, top + y, false, &mut row)?;
            out.extend(row.iter().skip(left as usize).take(width as usize));
        }
        let mut cr = Vec::with_capacity((cw * ch) as usize);
        for y in 0..ch {
            self.row(frame, top / 2 + y, true, &mut row)?;
            for pair in row.as_chunks::<2>().0.iter().skip(left as usize / 2).take(cw as usize) {
                out.push(pair[0]);
                cr.push(pair[1]);
            }
        }
        out.append(&mut cr);
        Ok(out)
    }

    /// A whole row's samples.
    fn row(&self, frame: &[u8], y: u32, chroma: bool, out: &mut Vec<u16>) -> Result<(), String> {
        out.clear();
        for column in 0..self.width.div_ceil(self.across()) {
            let at = self.at(column, y, chroma);
            let bytes = frame.get(at..at + COLUMN as usize).ok_or("the frame is too short")?;
            if self.ten {
                for word in bytes.as_chunks::<4>().0 {
                    let w = u32::from_le_bytes(*word);
                    out.extend([0, 10, 20].map(|by| (w >> by & 0x3ff) as u16));
                }
            } else {
                out.extend(bytes.iter().map(|&b| u16::from(b)));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame whose luma is x + 3y and chroma 2x + y and 2x + y + 1, wrapped to its depth.
    fn frame(ten: bool) -> (Layout, Vec<u8>) {
        let mut l = Layout {
            width: 208,
            height: 16,
            visible: (2, 4, 200, 10),
            ten,
            columns: 0,
            column_rows: 28,
            luma_rows: 16,
            bytes: 0,
        };
        l.columns = l.width.div_ceil(l.across());
        l.bytes = l.columns * l.column_rows * COLUMN;
        let mask = if ten { 0x3ff } else { 0xff };
        let mut out = vec![0; l.bytes as usize];
        for c in 0..l.columns {
            for (chroma, rows) in [(false, 16), (true, 8)] {
                for y in 0..rows {
                    let sample = |i: u32| {
                        let x = c * l.across() + i;
                        (if chroma { (x & !1) + y + (x & 1) } else { x + 3 * y }) & mask
                    };
                    let at = l.at(c, y, chroma);
                    let row = &mut out[at..at + 128];
                    if ten {
                        for (i, w) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let i = i as u32 * 3;
                            *w = (sample(i) | sample(i + 1) << 10 | sample(i + 2) << 20).to_le_bytes();
                        }
                    } else {
                        (0..128).for_each(|i| row[i as usize] = sample(i) as u8);
                    }
                }
            }
        }
        (l, out)
    }

    #[test]
    fn a_frames_planes() {
        for ten in [false, true] {
            let (l, bytes) = frame(ten);
            let p = l.planes(&bytes).unwrap();
            let mask = if ten { 0x3ff } else { 0xff };
            assert_eq!(p.len(), 200 * 10 + 2 * 100 * 5);
            assert_eq!((p[0], p[199], p[200 * 9]), (2 + 12, (201 + 12) & mask, 2 + 39));
            let (cb, cr) = p[2000..].split_at(500);
            assert_eq!((cb[0], cb[99], cb[400]), (2 + 2, (200 + 2) & mask, 2 + 6));
            assert_eq!((cr[0], cr[99]), (5, (200 + 3) & mask));
            assert!(l.planes(&bytes[..bytes.len() - 128 * 20]).is_err());
        }
    }
}
