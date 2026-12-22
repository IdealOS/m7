//! `decode-probe FILE.h265`: the HEVC decoder (#487) as `videod` would use it, onto an
//! overlay plane at the clip's rate, or as fast as it goes (`--null`). `--crc` writes
//! each picture's checksum, as shown, in the form of ffmpeg's `framecrc`, so that the
//! pixels can be compared with ffmpeg's own decoder's.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use compositor::backend::kms::display::Display;
use drm::control::{Device as _, framebuffer, plane};
use v4l2::columns::Layout;
use v4l2::hevc_decoder::HevcDecoder;

use crate::run::{cma, cpu_time, wait};
use crate::{Options, fit, ms, pct};

/// Buffers for the caller, besides the decoder's: one on screen, one being latched, and
/// some decoded ahead.
const EXTRA: u32 = 4;

struct Screen {
    display: Display,
    plane: plane::Handle,
    fbs: Vec<framebuffer::Handle>,
    dest: (i32, i32, u32, u32),
    src: (u32, u32, u32, u32),
}

impl Screen {
    fn open(o: &Options, l: &Layout, fds: &[OwnedFd]) -> Result<Screen, String> {
        let mut display = Display::open_mode(o.card.as_deref(), 2, o.mode)?;
        display.fill_buffer(display.back_index(), 0xff20_2020)?;
        display.flip()?;
        let format = if l.ten { "P030" } else { "NV12" };
        let planes = display.planes()?;
        let found = planes
            .iter()
            .find(|p| p.kind == "overlay" && p.this_display && p.formats.iter().any(|f| f == format));
        let id = found.ok_or("no overlay plane reads it")?.id;
        let (x, y, w, h) = l.visible;
        let (mw, mh) = display.mode_size();
        let area = o.window.unwrap_or((mw, mh));
        let mut fbs = Vec::new();
        for fd in fds {
            let (card, _) = display.card();
            let handle = card.prime_fd_to_buffer(fd.as_fd()).map_err(|e| format!("import: {e}"))?;
            fbs.push(crate::hevc::framebuffer(card, l, handle)?);
        }
        Ok(Screen {
            display,
            plane: plane::Handle::from(NonZeroU32::new(id).ok_or("plane 0")?),
            fbs,
            dest: fit((w, h), (0, 0, area.0, area.1)),
            src: (x << 16, y << 16, w << 16, h << 16),
        })
    }

    /// Returns once it's on the screen.
    fn show(&self, index: u32) -> Result<(), String> {
        let (card, crtc) = self.display.card();
        card.set_plane(self.plane, crtc, Some(self.fbs[index as usize]), 0, self.dest, self.src)
            .map_err(|e| format!("set the plane: {e}"))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let (card, crtc) = self.display.card();
        let _ = card.set_plane(self.plane, crtc, None, 0, (0, 0, 0, 0), (0, 0, 0, 0));
        for fb in &self.fbs {
            let _ = card.destroy_framebuffer(*fb);
        }
    }
}

/// Adler-32 from 0, as ffmpeg's framecrc has it.
fn checksum(l: &Layout, frame: &[u8]) -> Result<(u32, usize), String> {
    let (mut a, mut b, mut len) = (0u32, 0u32, 0);
    let mut add = |byte: u8| {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
        len += 1;
    };
    for v in l.planes(frame)? {
        let [low, high] = v.to_le_bytes();
        add(low);
        if l.ten {
            add(high);
        }
    }
    Ok((b << 16 | a, len))
}

pub fn run(o: &Options, file: &str) -> Result<Vec<String>, String> {
    let data = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let one = hevc::nal::pictures(&data);
    let mut stream = hevc::Sequence::new();
    for unit in one.first().ok_or("no H.265 start codes in it")? {
        stream.parameters(&data[unit.clone()]).map_err(|e| e.to_string())?;
    }
    let units: Vec<_> = std::iter::repeat_n(one.iter(), o.repeat).flatten().collect();
    let before = cma();
    let mut dec = HevcDecoder::open(stream)?;
    let l = dec.layout();
    let count = dec.min_buffers() + EXTRA;
    let fds = dec.start_capture(count)?;
    let mut out = vec![format!(
        "**decode-probe** {file}: {}x{} {}-bit, {} pictures ({:.1} MB); {} of {count} buffers of {:.1} MB; CMA {before}, then {}",
        l.visible.2,
        l.visible.3,
        if l.ten { 10 } else { 8 },
        units.len(),
        data.len() as f64 / 1e6,
        fds.len(),
        f64::from(l.bytes) / 1e6,
        cma()
    )];
    let screen = if o.null { None } else { Some(Screen::open(o, &l, &fds)?) };
    let period = Duration::from_secs_f64(1.0 / o.fps);
    let mut crcs = String::new();
    let (mut next, mut decoded, mut shown, mut dropped) = (0, 0u32, 0u32, 0u32);
    let mut ready = VecDeque::new();
    let mut on_screen = None;
    let mut due = None;
    let mut late: Vec<Duration> = Vec::new();
    let started = Instant::now();
    let cpu_start = cpu_time();
    let mut progress = Instant::now();
    loop {
        while next < units.len() && dec.feed(&data, units[next], next as u64)? {
            next += 1;
            progress = Instant::now();
        }
        if next == units.len() {
            dec.stop();
        }
        while let Some(f) = dec.frame()? {
            if o.crc.is_some() {
                let (crc, len) = checksum(&l, dec.map(f.index)?.bytes(l.bytes as usize))?;
                let _ = writeln!(crcs, "0, {decoded}, {decoded}, 1, {len}, 0x{crc:08x}");
            }
            decoded += 1;
            progress = Instant::now();
            if screen.is_some() { ready.push_back(f.index) } else { dec.requeue(f.index)? }
        }
        if dec.finished() && ready.is_empty() {
            break;
        }
        if let (Some(s), Some(&index)) = (&screen, ready.front()) {
            let now = Instant::now();
            // Start with a few in hand, as a player would.
            if due.is_none() && ready.len() < 3 && !dec.finished() && progress.elapsed().as_millis() < 200 {
                wait(dec.fd(), next < units.len(), Duration::from_millis(2));
                continue;
            }
            let at = *due.get_or_insert(now);
            if now >= at + period && ready.len() > 1 {
                ready.pop_front();
                dec.requeue(index)?;
                dropped += 1;
                due = Some(at + period);
                continue;
            }
            if now + Duration::from_millis(4) >= at {
                ready.pop_front();
                late.push(now.saturating_duration_since(at));
                s.show(index)?;
                if let Some(old) = on_screen.replace(index) {
                    dec.requeue(old)?;
                }
                shown += 1;
                due = Some(at + period);
                progress = Instant::now();
                continue;
            }
        }
        if progress.elapsed() > Duration::from_secs(5) {
            return Err(format!("no progress for 5 s: {next} of {} in, {decoded} out", units.len()));
        }
        wait(dec.fd(), next < units.len(), Duration::from_millis(3));
    }
    let took = started.elapsed();
    let (user, sys) = cpu_time();
    let cpu = user + sys - cpu_start.0 - cpu_start.1;
    out.push(format!(
        "- {decoded} decoded, {shown} shown, {dropped} dropped; {} lost{}, {} with a reference missing",
        dec.errors,
        dec.last_error.as_ref().map_or(String::new(), |e| format!(" ({e})")),
        dec.patched
    ));
    let rate = f64::from(decoded) / took.as_secs_f64();
    out.push(format!(
        "- {:.2} s: {rate:.1} a second; CPU {:.2} ms a picture ({:.1}% of a core)",
        took.as_secs_f64(),
        ms(cpu) / f64::from(decoded.max(1)),
        100.0 * cpu.as_secs_f64() / took.as_secs_f64()
    ));
    if !late.is_empty() {
        out.push(format!("- late: p50 {:.1} ms, p99 {:.1}", pct(&late, 0.5), pct(&late, 0.99)));
    }
    if let Some(path) = &o.crc {
        std::fs::write(path, crcs).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(out)
}
