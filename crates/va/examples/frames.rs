//! Decode a raw H.264 or H.265 file (Annex B) with this machine's graphics, and print each frame's
//! checksum in the order they're shown, as ffmpeg does. Nothing goes on the display, so
//! it runs beside the session.
//!
//! `frames FILE` prints an Adler-32 a line, of the frame as NV12 (or P010), to compare with
//!
//! ```text
//! ffmpeg -i FILE -fps_mode passthrough -pix_fmt nv12 -f framecrc - | grep -v '^#' | sed 's/.*, *//'
//! ```
//!
//! or `-pix_fmt p010le` for 10-bit video. A name ending in `.h265` or `.hevc` is H.265.
//!
//! `frames --time FILE` only decodes, and says how long it took.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("it decodes with a Linux PC's graphics");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let time = args.first().is_some_and(|a| a == "--time");
    if time {
        args.remove(0);
    }
    let [path] = args.as_slice() else {
        eprintln!("usage: frames [--time] FILE.h264|FILE.h265");
        std::process::exit(2);
    };
    if let Err(e) = linux::run(path, time) {
        eprintln!("frames: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ops::Range;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    use va::decoder::{Decoder, Layout};
    use va::fill::Codec;

    pub fn run(path: &str, time: bool) -> Result<(), String> {
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        if path.ends_with(".h265") || path.ends_with(".hevc") {
            decode::<hevc::Sequence>(&data, &hevc::nal::pictures(&data), time)
        } else {
            let units: Vec<_> = v4l2::annexb::access_units(&data)
                .into_iter()
                .map(|u| {
                    let inside = hevc::nal::in_stream(&data[u.clone()]);
                    inside.into_iter().map(|n| n.start + u.start..n.end + u.start).collect()
                })
                .collect();
            decode::<h264::Sequence>(&data, &units, time)
        }
    }

    /// `units` are each picture's NAL units in `data`.
    fn decode<C: Codec>(data: &[u8], units: &[Vec<Range<usize>>], time: bool) -> Result<(), String> {
        let mut stream = C::new();
        for unit in units.first().ok_or("no pictures in it")? {
            stream.parameters(&data[unit.clone()])?;
        }
        let mut dec = Decoder::open(stream)?;
        eprintln!("{}", dec.vendor());
        let (layout, fds) = dec.start(dec.min_buffers() + 2)?;
        eprintln!("{layout:?}, {} buffers", fds.len());
        let began = Instant::now();
        let (mut fed, mut shown) = (0, 0);
        while !dec.finished() {
            while let Some(unit) = units.get(fed) {
                if !dec.feed(data, unit, fed as u64)? {
                    break;
                }
                fed += 1;
            }
            if fed == units.len() {
                dec.stop();
            }
            match dec.frame() {
                Some(f) => {
                    shown += 1;
                    if !time {
                        println!("0x{:08x}", checksum(&fds[f.index as usize], &layout)?);
                    }
                    dec.requeue(f.index);
                }
                None => {
                    dec.wait(Duration::from_millis(100));
                }
            }
        }
        let took = began.elapsed().as_secs_f64();
        let (errors, why) = (dec.errors, dec.last_error.as_deref().unwrap_or("none"));
        eprintln!("{shown} frames in {took:.2} s, {:.0} a second", f64::from(shown) / took);
        eprintln!("{errors} lost ({why}), {} with a reference missing", dec.patched);
        Ok(())
    }

    /// Adler-32, starting from 0 as ffmpeg's framecrc does.
    fn checksum(fd: &OwnedFd, l: &Layout) -> Result<u32, String> {
        let (left, top, width, height) = l.visible;
        let rows = if l.tiled { (top + height).div_ceil(2).next_multiple_of(32) } else { (top + height) / 2 };
        let len = (l.chroma_offset + l.stride * rows) as usize;
        // SAFETY: the driver's own buffer, at least as long as its layout says.
        let p = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0)
        };
        if p == libc::MAP_FAILED {
            return Err(format!("reading a frame: {}", std::io::Error::last_os_error()));
        }
        // DMA_BUF_IOCTL_SYNC, to start reading and to end it.
        let sync = |flags: u64| unsafe { libc::ioctl(fd.as_raw_fd(), 0x4008_6200, &flags) };
        sync(1);
        // SAFETY: mapped above, that long, until it's unmapped below.
        let copy = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }.to_vec();
        sync(1 | 4);
        // SAFETY: mapped above, and not used again.
        unsafe { libc::munmap(p, len) };
        let stride = l.stride as usize;
        let bytes = if l.ten { 2 } else { 1 };
        let (mut a, mut b) = (0u32, 0u32);
        for (start, top, height) in [(0, top, height), (l.chroma_offset, top / 2, height / 2)] {
            for y in top..top + height {
                for x in left * bytes..(left + width) * bytes {
                    let (x, y) = (x as usize, y as usize);
                    let at = if l.tiled { va::tiles::at(stride, x, y) } else { y * stride + x };
                    a = (a + u32::from(copy[start as usize + at])) % 65521;
                    b = (b + a) % 65521;
                }
            }
        }
        Ok(b << 16 | a)
    }
}
