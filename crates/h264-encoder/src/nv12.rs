//! Putting a picture in memory into an encoder's own NV12 buffer.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::Frame;

/// How an NV12 buffer is laid out: `stride` bytes a row for both planes, and the chroma
/// after `rows` rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub stride: usize,
    pub rows: usize,
}

/// Copy the `w` by `h` picture in `frame` into `out`.
pub fn fill(out: &mut [u8], to: Layout, (w, h): (usize, usize), frame: &Frame) -> Result<(), String> {
    if to.stride < w || to.rows < h || out.len() < to.stride * (to.rows + h / 2) {
        return Err(format!("a {w}x{h} frame doesn't fit the encoder's buffer ({to:?}, {})", out.len()));
    }
    let (luma, chroma) = out.split_at_mut(to.stride * to.rows);
    fill_planes((luma, to.stride), (chroma, to.stride), (w, h), frame)
}

/// The same into two planes, each with the bytes from one of its rows to the next.
pub fn fill_planes(
    (luma, luma_stride): (&mut [u8], usize),
    (chroma, chroma_stride): (&mut [u8], usize),
    (w, h): (usize, usize),
    frame: &Frame,
) -> Result<(), String> {
    let fits = |plane: &[u8], stride: usize, rows: usize| stride >= w && plane.len() >= stride * rows;
    if !fits(luma, luma_stride, h) || !fits(chroma, chroma_stride, h / 2) {
        return Err(format!("a {w}x{h} frame doesn't fit the encoder's buffer"));
    }
    match *frame {
        Frame::Nv12 { y, y_stride, uv, uv_stride } => {
            for (to, from) in luma.chunks_mut(luma_stride).zip(rows(y, y_stride, w, h, "luma")?) {
                to[..w].copy_from_slice(from);
            }
            for (to, from) in chroma.chunks_mut(chroma_stride).zip(rows(uv, uv_stride, w, h / 2, "chroma")?) {
                to[..w].copy_from_slice(from);
            }
        }
        Frame::Planar { y, y_stride, u, v, uv_stride } => {
            for (to, from) in luma.chunks_mut(luma_stride).zip(rows(y, y_stride, w, h, "luma")?) {
                to[..w].copy_from_slice(from);
            }
            let u = rows(u, uv_stride, w / 2, h / 2, "U")?;
            let v = rows(v, uv_stride, w / 2, h / 2, "V")?;
            for ((to, u), v) in chroma.chunks_mut(chroma_stride).zip(u).zip(v) {
                for ((to, u), v) in to.as_chunks_mut::<2>().0.iter_mut().zip(u).zip(v) {
                    *to = [*u, *v];
                }
            }
        }
        Frame::DmaBuf { .. } => return Err("a dma-buf isn't copied".into()),
    }
    Ok(())
}

/// The first `count` rows of `plane`, `w` bytes of each. The last needn't be padded.
fn rows<'a>(
    plane: &'a [u8],
    stride: usize,
    w: usize,
    count: usize,
    what: &str,
) -> Result<impl Iterator<Item = &'a [u8]>, String> {
    if stride < w || plane.len() < stride * (count - 1) + w {
        return Err(format!("the {what} plane is too short: {} bytes, {stride} a row", plane.len()));
    }
    Ok(plane.chunks(stride).take(count).map(move |r| &r[..w]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4 by 2 picture with rows of 6 bytes, into a buffer with rows of 8 and 3 of them.
    const TO: Layout = Layout { stride: 8, rows: 3 };
    const Y: [u8; 10] = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8];

    fn expected() -> Vec<u8> {
        let mut out = vec![9; 32];
        out[..4].copy_from_slice(&[1, 2, 3, 4]);
        out[8..12].copy_from_slice(&[5, 6, 7, 8]);
        out[24..28].copy_from_slice(&[10, 20, 11, 21]);
        out
    }

    #[test]
    fn rows_are_put_where_the_encoder_has_them() {
        let mut out = vec![9; 32];
        let frame = Frame::Nv12 { y: &Y, y_stride: 6, uv: &[10, 20, 11, 21], uv_stride: 6 };
        fill(&mut out, TO, (4, 2), &frame).unwrap();
        assert_eq!(out, expected());
    }

    #[test]
    fn separate_chroma_planes_are_put_in_turn() {
        let mut out = vec![9; 32];
        let frame = Frame::Planar { y: &Y, y_stride: 6, u: &[10, 11], v: &[20, 21], uv_stride: 3 };
        fill(&mut out, TO, (4, 2), &frame).unwrap();
        assert_eq!(out, expected());
    }

    #[test]
    fn a_plane_thats_too_short_is_refused() {
        let mut out = vec![0; 32];
        let short = Frame::Nv12 { y: &Y[..9], y_stride: 6, uv: &[0; 4], uv_stride: 4 };
        fill(&mut out, TO, (4, 2), &short).unwrap_err();
        let narrow = Frame::Nv12 { y: &Y, y_stride: 3, uv: &[0; 4], uv_stride: 4 };
        fill(&mut out, TO, (4, 2), &narrow).unwrap_err();
        let fine = Frame::Nv12 { y: &Y, y_stride: 6, uv: &[0; 4], uv_stride: 4 };
        fill(&mut out[..27], TO, (4, 2), &fine).unwrap_err();
    }
}
