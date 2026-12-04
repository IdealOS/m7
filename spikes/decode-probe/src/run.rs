//! The decode loop: access units into the decoder, frames out onto an overlay plane at
//! the clip's rate, and the report.
//!
//! The plane is moved with legacy SETPLANE, which on an atomic driver (vc4) returns
//! once the new frame is latched at vblank. So when it returns, the frame shown before
//! is off the screen and its buffer goes back to the decoder. The decoder works on its
//! own meanwhile: the input and output queues are topped up before every wait.

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU32;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use compositor::backend::kms::display::{Card, Display};
use compositor::backend::kms::share::v4l2::{
    self, BUF_TYPE_VIDEO_CAPTURE as CAPTURE, DeviceEvent, PixFormat,
};
use drm::buffer::{DrmFourcc, DrmModifier, Handle as GemHandle, PlanarBuffer};
use drm::control::{Device as _, FbCmd2Flags, crtc, dumbbuffer::DumbBuffer, framebuffer, plane};

use crate::decoder::{DECODER_CARD, Decoder, Geometry};
use crate::{Options, Yuv, annexb, fit, ms, pct, yuv_layout};

/// CAPTURE buffers beyond the decoder's minimum: one on screen, one being latched,
/// and two decoded ahead.
const EXTRA_BUFFERS: u32 = 4;
/// Show a frame this much before it is due: SETPLANE waits for the next vblank.
const SHOW_EARLY: Duration = Duration::from_millis(4);
/// No progress for this long means the decoder has stalled.
const STALL: Duration = Duration::from_secs(5);

fn v4l2_fourcc(f: Yuv) -> u32 {
    match f {
        Yuv::Nv12 => v4l2::PIX_FMT_NV12,
        Yuv::Yu12 => v4l2::PIX_FMT_YUV420,
    }
}

fn drm_fourcc(f: Yuv) -> DrmFourcc {
    match f {
        Yuv::Nv12 => DrmFourcc::Nv12,
        Yuv::Yu12 => DrmFourcc::Yuv420,
    }
}

/// One decoded frame as DRM sees it: planes in one buffer, linear.
struct YuvBuffer {
    size: (u32, u32),
    format: DrmFourcc,
    pitches: [u32; 4],
    offsets: [u32; 4],
    handle: GemHandle,
    planes: usize,
}

impl PlanarBuffer for YuvBuffer {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> DrmFourcc {
        self.format
    }
    fn modifier(&self) -> Option<DrmModifier> {
        None
    }
    fn pitches(&self) -> [u32; 4] {
        self.pitches
    }
    fn handles(&self) -> [Option<GemHandle>; 4] {
        let mut h = [None; 4];
        h[..self.planes].fill(Some(self.handle));
        h
    }
    fn offsets(&self) -> [u32; 4] {
        self.offsets
    }
}

/// The user and system CPU time this process has used.
fn cpu_time() -> (Duration, Duration) {
    // SAFETY: a zeroed rusage for getrusage to fill.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    (tv(u.ru_utime), tv(u.ru_stime))
}

/// CMA (contiguous memory, which the codec and the display allocate from), free of total.
fn cma() -> String {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let field = |name: &str| {
        info.lines().find_map(|l| l.strip_prefix(name)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
    };
    match (field("CmaFree:"), field("CmaTotal:")) {
        (Some(free), Some(total)) => format!("{} MB free of {} MB", free / 1024, total / 1024),
        _ => "not reported".into(),
    }
}

/// The display side: the overlay plane and a framebuffer per CAPTURE buffer.
struct Screen {
    display: Display,
    plane: plane::Handle,
    plane_id: u32,
    /// Where the video goes on screen, and the part of each frame to show (16.16).
    dest: (i32, i32, u32, u32),
    src: (u32, u32, u32, u32),
    fbs: Vec<framebuffer::Handle>,
    dumb: Vec<DumbBuffer>,
}

impl Screen {
    fn open(o: &Options) -> Result<Screen, String> {
        let mut display = Display::open_mode(o.card.as_deref(), 2, o.mode)?;
        // A plain dark primary plane under the video.
        display.fill_buffer(display.back_index(), 0xff20_2020)?;
        display.flip()?;
        let want = v4l2::fourcc_name(v4l2_fourcc(o.format));
        let planes = display.planes()?;
        let overlay = planes
            .iter()
            .find(|p| p.kind == "overlay" && p.this_display && p.formats.contains(&want))
            .ok_or_else(|| format!("no overlay plane on this display reads {want}"))?;
        let plane_id = overlay.id;
        let plane = plane::Handle::from(NonZeroU32::new(plane_id).ok_or("plane 0")?);
        Ok(Screen {
            display,
            plane,
            plane_id,
            dest: (0, 0, 0, 0),
            src: (0, 0, 0, 0),
            fbs: Vec::new(),
            dumb: Vec::new(),
        })
    }

    fn card(&self) -> (&Card, crtc::Handle) {
        self.display.card()
    }

    /// A framebuffer for one frame in the buffer `handle`, laid out as `f`.
    fn add_frame(
        &mut self,
        o: &Options,
        g: &Geometry,
        f: &PixFormat,
        handle: GemHandle,
    ) -> Result<(), String> {
        let (pitches, offsets) = yuv_layout(o.format, f.bytesperline, f.height);
        let v = g.visible;
        let buf = YuvBuffer {
            size: (v.left as u32 + v.width, v.top as u32 + v.height),
            format: drm_fourcc(o.format),
            pitches,
            offsets,
            handle,
            planes: if o.format == Yuv::Nv12 { 2 } else { 3 },
        };
        let (card, _) = self.card();
        let fb = card.add_planar_framebuffer(&buf, FbCmd2Flags::empty()).map_err(|e| {
            format!("add a {} framebuffer of a decoded frame: {e}", v4l2::fourcc_name(f.pixelformat))
        })?;
        self.fbs.push(fb);
        Ok(())
    }

    /// Put frame `index` on the plane. Returns once it is latched (at vblank).
    fn show(&self, index: u32) -> Result<(), String> {
        let (card, crtc) = self.card();
        card.set_plane(self.plane, crtc, Some(self.fbs[index as usize]), 0, self.dest, self.src)
            .map_err(|e| format!("set the overlay plane: {e}"))
    }

    fn clear(&mut self) {
        let (card, crtc) = self.display.card();
        let _ = card.set_plane(self.plane, crtc, None, 0, (0, 0, 0, 0), (0, 0, 0, 0));
        for fb in self.fbs.drain(..) {
            let _ = card.destroy_framebuffer(fb);
        }
        for b in self.dumb.drain(..) {
            let _ = card.destroy_dumb_buffer(b);
        }
    }
}

/// What the source change set up, for the report.
struct Setup {
    geometry: Geometry,
    format: PixFormat,
    buffers: usize,
    memory: &'static str,
    cma: String,
    /// The codec's buffers exported, decoding only (for `--gpu`).
    fds: Vec<std::os::fd::OwnedFd>,
}

/// After the source change: pick the raw format, start the raw side, and import each
/// frame buffer into DRM.
fn setup(o: &Options, dec: &mut Decoder, screen: Option<&mut Screen>) -> Result<Setup, String> {
    let geometry = dec.geometry()?;
    let fourcc = v4l2_fourcc(o.format);
    let format = dec.set_capture_format(&geometry, fourcc)?;
    let count = geometry.min_buffers + EXTRA_BUFFERS;
    let Some(screen) = screen else {
        let fds = dec.start_capture_mmap(count)?;
        return Ok(Setup { geometry, format, buffers: fds.len(), memory: "decode only", cma: cma(), fds });
    };
    let v = geometry.visible;
    let mode = screen.display.mode_size();
    let area = match o.window {
        Some((w, h)) => {
            (((mode.0.saturating_sub(w)) / 2) as i32, ((mode.1.saturating_sub(h)) / 2) as i32, w, h)
        }
        None => (0, 0, mode.0, mode.1),
    };
    screen.dest = fit((v.width, v.height), area);
    screen.src = ((v.left as u32) << 16, (v.top as u32) << 16, v.width << 16, v.height << 16);
    let memory = if o.drm_buffers {
        // Dumb buffers of 8-bit "pixels", one row per pitch, as many rows as a frame needs.
        let rows = format.sizeimage.div_ceil(format.bytesperline);
        let mut fds = Vec::new();
        let mut handles = Vec::new();
        for _ in 0..count {
            let (card, _) = screen.card();
            let db = card
                .create_dumb_buffer((format.bytesperline, rows), DrmFourcc::R8, 8)
                .map_err(|e| format!("create a {}x{rows} dumb buffer: {e}", format.bytesperline))?;
            use drm::buffer::Buffer as _;
            if db.pitch() != format.bytesperline {
                return Err(format!(
                    "DRM gave a pitch of {} for the decoder's {}: frames would be sheared",
                    db.pitch(),
                    format.bytesperline
                ));
            }
            let fd = card
                .buffer_to_prime_fd(db.handle(), (libc::O_CLOEXEC | libc::O_RDWR) as u32)
                .map_err(|e| format!("export a dumb buffer: {e}"))?;
            handles.push(db.handle());
            fds.push(fd);
            screen.dumb.push(db);
        }
        dec.start_capture_dmabuf(fds)?;
        for h in handles {
            screen.add_frame(o, &geometry, &format, h)?;
        }
        "DRM dumb buffers, written by the decoder (DMABUF)"
    } else {
        let fds = dec.start_capture_mmap(count)?;
        for fd in &fds {
            let (card, _) = screen.card();
            let h = card
                .prime_fd_to_buffer(fd.as_fd())
                .map_err(|e| format!("import a decoded frame into DRM: {e}"))?;
            screen.add_frame(o, &geometry, &format, h)?;
        }
        "the codec's buffers, exported and imported by DRM (MMAP + EXPBUF)"
    };
    Ok(Setup { geometry, format, buffers: screen.fbs.len(), memory, cma: cma(), fds: Vec::new() })
}

#[derive(Default)]
struct Stats {
    decoded: usize,
    shown: usize,
    dropped: usize,
    /// From queuing an access unit to its frame coming out (includes reordering).
    latency: Vec<Duration>,
    /// How long SETPLANE took (it waits for vblank).
    plane: Vec<Duration>,
    /// How late each frame reached the plane, past its due time.
    late: Vec<Duration>,
    first_frame: Option<Duration>,
    decode_done: Option<Duration>,
}

/// Wait up to `timeout` for the decoder to have something.
fn wait(fd: i32, want_output: bool, timeout: Duration) {
    let mut events = libc::POLLIN | libc::POLLPRI;
    if want_output {
        events |= libc::POLLOUT;
    }
    let mut p = libc::pollfd { fd, events, revents: 0 };
    let ms = timeout.as_millis().clamp(1, 1000) as i32;
    // SAFETY: one valid pollfd.
    let r = unsafe { libc::poll(&mut p, 1, ms) };
    // A queue that isn't streaming yet reports POLLERR at once; don't spin on it.
    if r > 0 && p.revents & libc::POLLERR != 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    let file = o.file.as_deref().ok_or("no file")?;
    let data = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let one = annexb::access_units(&data);
    if one.is_empty() {
        return Err(format!("{file}: no H.264 start codes; is it Annex B (-bsf:v h264_mp4toannexb)?"));
    }
    let units: Vec<_> = std::iter::repeat_n(one.iter(), o.repeat).flatten().cloned().collect();
    let cma_before = cma();
    let mut screen = if o.null { None } else { Some(Screen::open(o)?) };
    let mut dec = Decoder::open()?;
    let period = Duration::from_secs_f64(1.0 / o.fps);

    let mut stats = Stats::default();
    let mut setup_done: Option<Setup> = None;
    let mut queued: HashMap<u64, Instant> = HashMap::new();
    let mut ready: VecDeque<crate::decoder::Frame> = VecDeque::new();
    let mut on_screen: Option<u32> = None;
    let mut due: Option<Instant> = None;
    let mut next = 0;
    let started = Instant::now();
    let cpu_start = cpu_time();
    let mut progress = Instant::now();
    let mut gpu_report: Vec<String> = Vec::new();

    let result = (|| -> Result<(), String> {
        loop {
            while next < units.len() {
                let stamp = next as u64 + 1;
                if !dec.feed(&data[units[next].clone()], stamp)? {
                    break;
                }
                queued.insert(stamp, Instant::now());
                next += 1;
                progress = Instant::now();
            }
            if next == units.len() {
                dec.stop()?;
            }
            for e in dec.events()? {
                match e {
                    DeviceEvent::SourceChange { .. } if setup_done.is_none() => {
                        setup_done = Some(setup(o, &mut dec, screen.as_mut())?);
                    }
                    DeviceEvent::SourceChange { changes } => {
                        return Err(format!(
                            "a second source change (changes {changes:#x}) mid-stream: not handled in the spike"
                        ));
                    }
                    _ => {}
                }
            }
            while let Some(f) = dec.frame()? {
                stats.decoded += 1;
                stats.first_frame.get_or_insert(started.elapsed());
                if let (Some(path), Some(s), 30) = (&o.dump, &setup_done, stats.decoded) {
                    let map = dec.dev.map(CAPTURE, f.index)?;
                    std::fs::write(path, map.bytes(s.format.sizeimage as usize))
                        .map_err(|e| format!("{path}: {e}"))?;
                }
                if let (Some(path), Some(s), 30) = (&o.gpu, &setup_done, stats.decoded) {
                    let fd = s.fds.get(f.index as usize).ok_or("no exported buffer for the frame")?;
                    let v = s.geometry.visible;
                    if (v.left, v.top) != (0, 0) {
                        return Err(format!("--gpu: a picture at ({}, {}), not the corner", v.left, v.top));
                    }
                    let chroma = s.format.bytesperline * s.format.height;
                    gpu_report =
                        crate::gpu::check(fd, (v.width, v.height), s.format.bytesperline, chroma, path)?;
                }
                if let Some(t) = queued.remove(&f.stamp) {
                    stats.latency.push(t.elapsed());
                }
                progress = Instant::now();
                if screen.is_none() {
                    dec.requeue(f.index)?;
                } else {
                    ready.push_back(f);
                }
            }
            if dec.finished && stats.decode_done.is_none() {
                stats.decode_done = Some(started.elapsed());
            }
            if dec.finished && ready.is_empty() {
                return Ok(());
            }
            if let (Some(s), Some(&f)) = (&screen, ready.front()) {
                let now = Instant::now();
                let d = *due.get_or_insert(now);
                if now >= d + period && ready.len() > 1 {
                    // A whole frame late with the next one waiting: skip this one.
                    ready.pop_front();
                    dec.requeue(f.index)?;
                    stats.dropped += 1;
                    due = Some(d + period);
                    continue;
                }
                if now + SHOW_EARLY >= d {
                    ready.pop_front();
                    stats.late.push(now.saturating_duration_since(d));
                    let t = Instant::now();
                    s.show(f.index)?;
                    stats.plane.push(t.elapsed());
                    if let Some(prev) = on_screen.replace(f.index) {
                        dec.requeue(prev)?;
                    }
                    stats.shown += 1;
                    due = Some(d + period);
                    progress = Instant::now();
                    continue;
                }
            }
            if progress.elapsed() > STALL {
                return Err(format!(
                    "no progress for {} s: {next} of {} access units queued, {} frames out, raw side {}",
                    STALL.as_secs(),
                    units.len(),
                    stats.decoded,
                    if dec.capture_started { "started" } else { "never set up (no source change)" }
                ));
            }
            let until_due = match (due, ready.is_empty()) {
                (Some(d), false) => d.saturating_duration_since(Instant::now() + SHOW_EARLY),
                _ => Duration::from_millis(5),
            };
            wait(dec.fd(), next < units.len(), until_due.min(Duration::from_millis(5)));
        }
    })();
    let elapsed = started.elapsed();
    let cpu = cpu_time();
    if let Some(s) = screen.as_mut() {
        s.clear();
    }
    result?;

    let (user, sys) = (cpu.0 - cpu_start.0, cpu.1 - cpu_start.1);
    let mut out = vec![
        format!(
            "**decode-probe** {file}: {} access units ({:.1} MB){}",
            one.len(),
            data.len() as f64 / 1e6,
            if o.repeat > 1 { format!(", played {} times", o.repeat) } else { String::new() }
        ),
        format!(
            "- Decoder: {} ({DECODER_CARD}){}",
            dec.dev.path,
            if dec.dev.mplane { ", multi-planar" } else { "" }
        ),
    ];
    if let Some(s) = &setup_done {
        let (g, f) = (&s.geometry, &s.format);
        out.push(format!(
            "- Frames: {} {}x{} coded, pitch {}, {} bytes each; picture {}x{} at ({}, {}); \
             decoder wants {} buffers, {} used",
            v4l2::fourcc_name(f.pixelformat),
            f.width,
            f.height,
            f.bytesperline,
            f.sizeimage,
            g.visible.width,
            g.visible.height,
            g.visible.left,
            g.visible.top,
            g.min_buffers,
            s.buffers
        ));
        out.push(format!("- Memory: {}", s.memory));
        out.push(format!("- CMA: {cma_before} before, {} once set up", s.cma));
    }
    if let Some(s) = &screen {
        let (w, h) = s.display.mode_size();
        let (x, y, dw, dh) = s.dest;
        out.push(format!(
            "- Display: {} {w}x{h} at {} Hz, overlay plane {}; video at {dw}x{dh}+{x}+{y}",
            s.display.output_name(),
            s.display.refresh_hz(),
            s.plane_id
        ));
    }
    let n = stats.decoded.max(1) as f64;
    let decode_time = stats.decode_done.unwrap_or(elapsed);
    out.push(format!(
        "- Frames: {} decoded, {} shown, {} dropped, {} corrupt; {} access units in",
        stats.decoded,
        stats.shown,
        stats.dropped,
        dec.errors,
        units.len()
    ));
    out.push(format!(
        "- Time: {:.2} s in all ({:.2} s of video at {} fps); decoding took {:.2} s, {:.1} frames a second",
        elapsed.as_secs_f64(),
        units.len() as f64 / o.fps,
        o.fps,
        decode_time.as_secs_f64(),
        n / decode_time.as_secs_f64()
    ));
    out.push(format!(
        "- First frame out {:.1} ms after the first access unit went in",
        stats.first_frame.map_or(0.0, ms)
    ));
    out.push(format!(
        "- Access unit to frame: p50 {:.1} ms, p99 {:.1}, max {:.1} (paced runs include waiting for a free buffer)",
        pct(&stats.latency, 0.5),
        pct(&stats.latency, 0.99),
        pct(&stats.latency, 1.0)
    ));
    if !stats.plane.is_empty() {
        out.push(format!(
            "- SETPLANE (waits for vblank): p50 {:.1} ms, p99 {:.1}; frames late on the plane p50 {:.1} ms, p99 {:.1}",
            pct(&stats.plane, 0.5),
            pct(&stats.plane, 0.99),
            pct(&stats.late, 0.5),
            pct(&stats.late, 0.99)
        ));
    }
    out.push(format!(
        "- CPU: {:.0} ms user, {:.0} ms system; {:.2} ms a frame ({:.1}% of one core)",
        ms(user),
        ms(sys),
        ms(user + sys) / n,
        100.0 * (user + sys).as_secs_f64() / elapsed.as_secs_f64()
    ));
    if o.gpu.is_some() && gpu_report.is_empty() {
        out.push("- GPU: fewer than 30 frames, so nothing was converted".into());
    }
    out.extend(gpu_report);
    Ok(out)
}

/// The decoder's formats, and the overlay planes that could show its frames.
pub fn list(o: &Options) -> Result<Vec<String>, String> {
    let mut out = vec![format!("CMA: {}", cma())];
    match v4l2::find(DECODER_CARD) {
        Ok(d) => {
            out.push(format!(
                "**{}: {}** (driver {}{})",
                d.path,
                d.card,
                d.driver,
                if d.mplane { ", multi-planar" } else { "" }
            ));
            for (name, t) in [("reads", v4l2::BUF_TYPE_VIDEO_OUTPUT), ("writes", CAPTURE)] {
                let f: Vec<_> = d
                    .formats(t)
                    .iter()
                    .map(|(c, desc)| format!("{} ({desc})", v4l2::fourcc_name(*c)))
                    .collect();
                out.push(format!("- {name}: {}", f.join(", ")));
            }
        }
        Err(e) => out.push(format!("- {e}")),
    }
    match Display::open_mode(o.card.as_deref(), 2, o.mode) {
        Ok(display) => {
            out.push(format!("**Display** {} ({})", display.output_name(), display.driver()));
            for p in display.planes()?.iter().filter(|p| p.this_display && p.kind != "cursor") {
                let yuv: Vec<_> = p
                    .formats
                    .iter()
                    .filter(|f| ["NV12", "YU12", "NV21", "YV12"].contains(&f.as_str()))
                    .cloned()
                    .collect();
                let props: Vec<_> = p
                    .properties
                    .iter()
                    .filter(|(n, _)| {
                        ["zpos", "COLOR_ENCODING", "COLOR_RANGE", "SCALING_FILTER"].contains(&n.as_str())
                    })
                    .map(|(n, v)| format!("{n} {v}"))
                    .collect();
                out.push(format!(
                    "- plane {} {}: YUV {}; {}",
                    p.id,
                    p.kind,
                    if yuv.is_empty() { "none".into() } else { yuv.join(" ") },
                    props.join("; ")
                ));
            }
        }
        Err(e) => out.push(format!("- display: {e}")),
    }
    Ok(out)
}
