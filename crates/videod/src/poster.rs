//! A video's poster frame, for importd: one picture decoded a little way in,
//! made small and encoded as a JPEG.
//!
//! The decoder writes NV12 into its own buffers; one is mapped and read once,
//! box-filtered down to at most [`POSTER_SIZE`] on its long side and turned into
//! RGB by the matrix and range the decoder says the stream is in.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use protocol::surface::{Colour, Matrix};
use protocol::video::POSTER_SIZE;

use crate::source::{Layout, MakeSource, Polled};
use crate::stream::{Demux, Mapped};

/// How long decoding a poster may take before it's given up on.
const WAIT: Duration = Duration::from_secs(5);
/// How far in the poster is: a tenth of the way, but no more than this.
const AT_MOST: f64 = 10.0;
const QUALITY: u8 = 80;

/// The frame a poster is taken at: a tenth in, no later than [`AT_MOST`] s,
/// so a fade from black is past. (A seek lands on the keyframe before.)
pub fn frame_for(frames: u32, frame_rate: f64) -> u32 {
    (frames / 10).min((AT_MOST * frame_rate) as u32)
}

/// Decode `demux`'s frame `at` (or the keyframe before) with a source `make`
/// makes: the poster, as a JPEG.
pub fn poster(make: &MakeSource, demux: Box<dyn Demux>, at: u32) -> Result<Vec<u8>, String> {
    let mut source = make(demux)?;
    let deadline = Instant::now() + WAIT;
    let mut ready: Option<(Layout, Vec<OwnedFd>)> = None;
    while Instant::now() < deadline {
        match source.poll(Duration::from_millis(20))? {
            Polled::Ready { layout, buffers } => {
                if at > 0 {
                    source.seek(at)?;
                }
                ready = Some((layout, buffers));
            }
            Polled::Frame { index } => {
                let (layout, buffers) = ready.as_ref().ok_or("a frame before the decoder was ready")?;
                let fd = buffers.get(index as usize).ok_or("a frame in no buffer")?;
                let rgb = frame_rgb(layout, fd)?;
                return encode(&rgb);
            }
            Polled::Ended => return Err("it has no pictures".into()),
            Polled::Idle => {}
        }
    }
    Err("decoding a poster frame took too long".into())
}

/// An RGB picture, 3 bytes a pixel.
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Buffer `fd`'s frame, small, as RGB.
fn frame_rgb(layout: &Layout, fd: &OwnedFd) -> Result<Rgb, String> {
    let len = layout.chroma_offset as usize + layout.stride as usize * layout.height.div_ceil(2) as usize;
    let map = Mapped::map(fd, len)?;
    sync(fd, true);
    let rgb = nv12_small(&map, layout);
    sync(fd, false);
    Ok(rgb)
}

/// Tell the kernel the CPU starts (or ends) reading a dma-buf the decoder wrote,
/// so caches agree. A plain file (a test's buffer) has no such call: no matter.
fn sync(fd: &OwnedFd, start: bool) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // DMA_BUF_IOCTL_SYNC: _IOW('b', 0, struct dma_buf_sync { __u64 flags; }).
        const DMA_BUF_IOCTL_SYNC: libc::c_ulong = 0x4008_6200;
        const READ: u64 = 1;
        const END: u64 = 4;
        let flags: u64 = READ | if start { 0 } else { END };
        // SAFETY: the ioctl reads one u64 from a valid pointer; a descriptor that
        // isn't a dma-buf just fails.
        unsafe { libc::ioctl(fd.as_raw_fd(), DMA_BUF_IOCTL_SYNC, &flags) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (fd, start);
}

/// The size a `w` x `h` picture is made to fit in [`POSTER_SIZE`].
pub fn fitted(w: u32, h: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    if long <= POSTER_SIZE {
        return (w.max(1), h.max(1));
    }
    let scale = |n: u32| {
        ((u64::from(n) * u64::from(POSTER_SIZE) + u64::from(long) / 2) / u64::from(long)).max(1) as u32
    };
    (scale(w), scale(h))
}

/// An NV12 frame in `src`, laid out as `layout` says, box-filtered down to
/// [`fitted`] and turned into RGB.
pub fn nv12_small(src: &[u8], layout: &Layout) -> Rgb {
    let (w, h) = (layout.width.max(1), layout.height.max(1));
    let (ow, oh) = fitted(w, h);
    let (stride, chroma) = (layout.stride as usize, layout.chroma_offset as usize);
    let at = |i: usize| src.get(i).copied().unwrap_or(128);
    let mut data = Vec::with_capacity((ow * oh * 3) as usize);
    for oy in 0..oh {
        let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1));
        for ox in 0..ow {
            let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1));
            let (mut sum, mut n) = (0u32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += u32::from(at(y as usize * stride + x as usize));
                    n += 1;
                }
            }
            let luma = (sum / n) as u8;
            // Chroma from the middle of the box: it's half size each way already.
            let (cx, cy) = ((x0 + x1) / 4, (y0 + y1) / 4);
            let c = chroma + cy as usize * stride + 2 * cx as usize;
            data.extend(rgb(luma, at(c), at(c + 1), layout.colour));
        }
    }
    Rgb { width: ow, height: oh, data }
}

/// One pixel's Y'CbCr as R'G'B'.
fn rgb(y: u8, cb: u8, cr: u8, colour: Colour) -> [u8; 3] {
    let (y, cb, cr) = (f32::from(y), f32::from(cb) - 128.0, f32::from(cr) - 128.0);
    let (y, cb, cr) = if colour.full_range {
        (y, cb, cr)
    } else {
        ((y - 16.0) * 255.0 / 219.0, cb * 255.0 / 224.0, cr * 255.0 / 224.0)
    };
    let (r, g, b) = match colour.matrix {
        Matrix::Bt709 => (y + 1.5748 * cr, y - 0.1873 * cb - 0.4681 * cr, y + 1.8556 * cb),
        Matrix::Bt601 => (y + 1.402 * cr, y - 0.344_136 * cb - 0.714_136 * cr, y + 1.772 * cb),
    };
    let px = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [px(r), px(g), px(b)]
}

fn encode(img: &Rgb) -> Result<Vec<u8>, String> {
    let (Ok(w), Ok(h)) = (u16::try_from(img.width), u16::try_from(img.height)) else {
        return Err("too big for a JPEG".into());
    };
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, QUALITY)
        .encode(&img.data, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("encoding the poster: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::stream;
    use crate::source::fake;

    #[test]
    fn it_fits_the_long_side_and_is_taken_a_tenth_in() {
        assert_eq!(fitted(1920, 1080), (640, 360));
        assert_eq!(fitted(1080, 1920), (360, 640));
        assert_eq!(fitted(64, 32), (64, 32), "small ones as they are");
        assert_eq!(frame_for(300, 30.0), 30);
        assert_eq!(frame_for(36_000, 30.0), 300, "no later than 10 s");
    }

    #[test]
    fn nv12_turns_into_rgb_by_its_matrix_and_range() {
        // 4x2: left half white, right half a limited-range red (BT.709).
        let layout = Layout {
            width: 4,
            height: 2,
            stride: 4,
            chroma_offset: 8,
            colour: Colour { matrix: Matrix::Bt709, full_range: false },
        };
        let mut f = vec![235, 235, 63, 63, 235, 235, 63, 63];
        f.extend([128, 128, 102, 240]);
        let img = nv12_small(&f, &layout);
        assert_eq!((img.width, img.height), (4, 2));
        assert_eq!(&img.data[..3], &[255, 255, 255], "white");
        let red = &img.data[6..9];
        assert!(red[0] > 240 && red[1] < 20 && red[2] < 20, "red: {red:?}");
    }

    #[test]
    fn a_poster_is_a_jpeg_of_a_frame_a_little_way_in() {
        let jpeg = poster(&fake::make(4), stream(30, 10, 30.0), 15).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8]) && jpeg.ends_with(&[0xff, 0xd9]), "a JPEG");
        let none: MakeSource = std::sync::Arc::new(|_| Err("no decoder here".into()));
        assert_eq!(poster(&none, stream(3, 3, 30.0), 0).unwrap_err(), "no decoder here");
    }
}
