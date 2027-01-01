//! `--part`: a part of the screen through the camera's ISP and the encoder, from made-up
//! frames, so that it needs no display.
//!
//! Each pixel says where it is: its blue is x / 16, its green y / 8, and its red 128. So a
//! picture's middle, decoded, tells which part of the frame it's of.

use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use compositor::backend::kms::share::pipeline::{Config, ENCODER_MAX, Pipeline};
use compositor::film::{self, Area};

use crate::{Options, pct};

const HEAP: &str = "/dev/dma_heap/linux,cma";

/// `dma_heap_allocation_data`, and its ioctl.
#[repr(C)]
struct Allocation {
    len: u64,
    fd: u32,
    fd_flags: u32,
    heap_flags: u64,
}
const DMA_HEAP_IOCTL_ALLOC: u64 = 3 << 30 | (size_of::<Allocation>() as u64) << 16 | (b'H' as u64) << 8;

/// A frame of `w` by `h`, `pitch` bytes a row, in memory the video hardware can read.
fn frame(heap: &File, (w, h): (u32, u32), pitch: u32) -> Result<OwnedFd, String> {
    let len = pitch as usize * h as usize;
    let mut a = Allocation {
        len: len as u64,
        fd: 0,
        fd_flags: (libc::O_RDWR | libc::O_CLOEXEC) as u32,
        heap_flags: 0,
    };
    // SAFETY: the ioctl this argument is for, which outlives the call.
    if unsafe { libc::ioctl(heap.as_raw_fd(), DMA_HEAP_IOCTL_ALLOC as _, &raw mut a) } != 0 {
        return Err(format!("{HEAP}: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: a new descriptor, which nothing else has.
    let fd = unsafe { OwnedFd::from_raw_fd(a.fd as i32) };
    let (prot, flags) = (libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED);
    // SAFETY: mapping all of a buffer just made.
    let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, flags, fd.as_raw_fd(), 0) };
    if ptr == libc::MAP_FAILED {
        return Err(format!("mapping a frame: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: `ptr` maps `len` bytes until the munmap below.
    let bytes = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    for (y, row) in bytes.chunks_exact_mut(pitch as usize).enumerate() {
        for (x, px) in row.chunks_exact_mut(4).take(w as usize).enumerate() {
            px.copy_from_slice(&[(x / 16) as u8, (y / 8) as u8, 128, 255]);
        }
    }
    // SAFETY: unmapping what mmap returned.
    unsafe { libc::munmap(ptr, len) };
    Ok(fd)
}

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    let screen = o.mode.unwrap_or((1920, 1080));
    let pitch = (screen.0 * 4).next_multiple_of(64);
    let heap = File::open(HEAP).map_err(|e| format!("{HEAP}: {e}"))?;
    let frames = (0..3).map(|_| frame(&heap, screen, pitch)).collect::<Result<Vec<_>, _>>()?;
    // A window of an awkward size, or --stream's.
    let (w, h) = o.stream.unwrap_or((642, 486));
    let first = film::first(Area { x: 40, y: 30, w, h }, screen);
    let size = (first.w, first.h);
    let stream = film::fit(size, ENCODER_MAX);
    let config = Config {
        source: screen,
        pitch,
        stream,
        fps: o.fps,
        bitrate: (o.bitrate_mbps * 1e6) as u32,
        keyframe_every: o.fps,
        force_isp: false,
        part: Some(first),
    };
    let setup = Instant::now();
    let mut pipe = Pipeline::new(&config, frames)?;
    let mut out = vec![format!(
        "{} -> {}: {}x{} of {}x{}, set up in {:.0} ms",
        pipe.isp_card.as_deref().unwrap_or("no ISP"),
        pipe.encoder_card,
        stream.0,
        stream.1,
        screen.0,
        screen.1,
        setup.elapsed().as_secs_f64() * 1000.0
    )];
    out.extend(pipe.warnings.iter().map(|w| format!("Encoder refused: {w}")));
    let (mut coded, mut isp, mut latency, mut dropped) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let mut parts = Vec::new();
    let began = Instant::now();
    let count = o.frames.min(120) as u32;
    for n in 0..count {
        // Across and down the screen; then in one place, growing to half as large again.
        let half = count / 2;
        let at = |span: u32| span * n.min(half) / half;
        let more = 100 + 50 * n.saturating_sub(half) / half;
        let (pw, ph) = (size.0 * more / 100, size.1 * more / 100);
        let part = Area {
            x: at(screen.0.saturating_sub(pw)) / 2,
            y: at(screen.1.saturating_sub(ph)) / 2,
            w: pw,
            h: ph,
        };
        let part = film::framed(part, size, screen);
        pipe.show(part)?;
        if pipe.submit(n as usize % 3, u64::from(n))? {
            parts.push(format!("{n} {} {}", part.x + part.w / 2, part.y + part.h / 2));
        } else {
            dropped += 1;
        }
        let next = began + Duration::from_secs(1) * (n + 1) / o.fps;
        while let Some(left) = next.checked_duration_since(Instant::now()) {
            // Waiting as the desktop does: in poll, for the devices it's told of.
            let mut fds = pipe.poll_fds();
            let ms = left.as_millis() as i32 + 1;
            // SAFETY: `fds` is a live array of pollfds of the length given.
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
            if let Some(f) = fds.iter().find(|f| f.revents & libc::POLLERR != 0) {
                return Err(format!("poll: an error on descriptor {}", f.fd));
            }
            for p in pipe.pump(Duration::ZERO)? {
                isp.push(p.isp);
                latency.push(p.latency);
                coded.extend(p.data);
            }
        }
    }
    for p in pipe.drain(Duration::from_millis(500))? {
        latency.push(p.latency);
        coded.extend(p.data);
    }
    out.push(format!(
        "{} pictures, {dropped} dropped; ISP {:.1} ms (p99 {:.1}), to a packet {:.1} ms (p99 {:.1})",
        latency.len(),
        pct(&isp, 0.5),
        pct(&isp, 0.99),
        pct(&latency, 0.5),
        pct(&latency, 0.99)
    ));
    if let Some(path) = &o.out {
        std::fs::write(path, coded).map_err(|e| format!("{path}: {e}"))?;
        std::fs::write(format!("{path}.parts"), parts.join("\n")).map_err(|e| format!("{path}: {e}"))?;
        out.push(format!("Stream written to {path}; each picture's middle, to {path}.parts"));
    }
    Ok(out)
}
