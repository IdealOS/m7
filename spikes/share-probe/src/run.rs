//! The frame loop: the demo drawn by direct scanout, each shown buffer encoded.

use std::time::{Duration, Instant};

use compositor::backend::kms::display::{Display, RENDER_FORMAT};
use compositor::damage::DamageTracker;
use compositor::headless::Offscreen;
use compositor::scene::{Rgba, Scene};
use protocol::SceneOp;

use crate::{Options, pct};
use compositor::backend::kms::share::pace::Pacer;
use compositor::backend::kms::share::pipeline::{self, Config, Packet, Pipeline};
use compositor::backend::kms::share::sink::{self, Sink};
use compositor::backend::kms::share::v4l2;

/// Slide the frontmost window and update the HUD, as kms-probe does, so every
/// frame changes and the encoder has motion and text to code.
fn animate(scene: &mut Scene, frame: usize, hud: &str) {
    let top = scene.top_level();
    if top.len() >= 3 {
        let id = top[top.len() - 2];
        let x = 300.0 + 200.0 * (frame as f32 / 30.0).sin();
        let props = serde_json::json!({ "x": x }).as_object().cloned().unwrap_or_default();
        scene.apply(SceneOp::Set { id, props });
    }
    scene.apply(compositor::demo::hud(hud));
}

/// Frames timed with the hardware to itself, after the run.
const ALONE_FRAMES: usize = 60;

/// The user and system CPU time this process has used.
fn cpu_time() -> (Duration, Duration) {
    // SAFETY: a zeroed rusage for getrusage to fill.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    (tv(u.ru_utime), tv(u.ru_stime))
}

/// CMA (contiguous memory, which the codec and the display allocate from) from
/// /proc/meminfo, as "free of total".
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

#[derive(Default)]
struct Stats {
    render: Vec<Duration>,
    stall: Vec<Duration>,
    isp: Vec<Duration>,
    /// The encoder's part of `latency` (with the ISP; without it, all of it).
    encode: Vec<Duration>,
    latency: Vec<Duration>,
    sizes: Vec<usize>,
    key_sizes: Vec<usize>,
    submitted: usize,
    dropped: usize,
    first_self_contained: Option<bool>,
}

impl Stats {
    fn take(&mut self, p: &Packet) {
        self.first_self_contained.get_or_insert_with(|| sink::self_contained(&p.data));
        self.latency.push(p.latency);
        if !p.isp.is_zero() {
            self.isp.push(p.isp);
        }
        self.encode.push(p.latency.saturating_sub(p.isp));
        if p.keyframe { &mut self.key_sizes } else { &mut self.sizes }.push(p.data.len());
    }
}

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    let mut display = Display::open_mode(o.card.as_deref(), 3, o.mode)?;
    let (w, h) = display.size();
    let mut target = Offscreen::new(1, 1, RENDER_FORMAT)?;
    if target.adapter.device_type == wgpu::DeviceType::Cpu {
        return Err(format!(
            "{} renders on the CPU; screen sharing needs direct scanout (a GPU that imports dma-bufs)",
            target.adapter.name
        ));
    }
    // One set of dma-bufs for the GPU to draw into, another for the video hardware.
    let scanout = display
        .export_buffers()?
        .into_iter()
        .map(|(fd, pitch)| target.import_dmabuf(fd, w, h, pitch, false))
        .collect::<Result<Vec<_>, _>>()?;
    let exported = display.export_buffers()?;
    let pitch = exported[0].1;
    let stream = o.stream.unwrap_or_else(|| compositor::film::fit((w, h), pipeline::ENCODER_MAX));
    let config = Config {
        source: (w, h),
        pitch,
        stream,
        fps: o.fps,
        bitrate: (o.bitrate_mbps * 1e6) as u32,
        keyframe_every: o.fps * 2,
        force_isp: o.isp,
        part: None,
    };
    let setup = Instant::now();
    let mut pipe = Pipeline::new(&config, exported.into_iter().map(|(fd, _)| fd).collect())?;
    let pipe_setup = setup.elapsed();
    let mut sink = Sink::new(o.out.as_deref(), o.serve)?;
    if let Some(port) = o.serve {
        eprintln!("share-probe: serving H.264 on port {port}");
    }

    let mut scene = Scene::new();
    scene.apply_all(compositor::demo::build(w as f32, h as f32, o.windows));
    let mut damage = DamageTracker::new(display.buffer_count());
    let mut s = Stats::default();
    let mut packets = Vec::new();
    let mut pacer = Pacer::new(o.fps);
    let mut seq = 0u64;
    let mut hud = String::from("share-probe");
    let cpu_start = cpu_time();
    let started = Instant::now();
    for frame in 0..o.frames.max(1) {
        let back = display.back_index();
        s.stall.push(pipe.release(back, &mut packets)?);
        animate(&mut scene, frame, &hud);
        let render_start = Instant::now();
        let list = scene.draw_list();
        let screen = (w as f32, h as f32);
        damage.next_frame(&list, screen);
        let region = damage.region_for(back, screen);
        target.render_to(&scanout[back], (w, h), &list, 1.0, Rgba::BLACK, region.as_deref())?;
        damage.drew(back);
        s.render.push(render_start.elapsed());
        display.flip()?;

        // The frame is finished (render_to waited for the GPU): encode it while it shows.
        if pacer.take(Instant::now()) {
            if pipe.submit(back, seq)? {
                s.submitted += 1;
                seq += 1;
            } else {
                s.dropped += 1;
            }
        }
        // A measuring tool, not the desktop: every viewer is let in without asking.
        sink.accept();
        for e in sink.take_events() {
            if let sink::SinkEvent::Joined { id, .. } = e
                && sink.admit(id)
            {
                pipe.force_keyframe()?;
            }
        }
        packets.extend(pipe.pump(Duration::ZERO)?);
        for p in packets.drain(..) {
            s.take(&p);
            if sink.send(&p.data, p.keyframe)? {
                pipe.force_keyframe()?;
            }
        }
        if frame % 30 == 29 && !s.latency.is_empty() {
            hud = format!("share-probe  encode {:.1} ms  {} frames", pct(&s.latency, 0.5), s.submitted);
        }
    }
    for p in pipe.drain(Duration::from_millis(500))? {
        s.take(&p);
        sink.send(&p.data, p.keyframe)?;
    }
    let elapsed = started.elapsed();
    let (user, system) = cpu_time();
    let (user, system) = (user - cpu_start.0, system - cpu_start.1);
    let cpu = user + system;
    display.wait_for_flip()?;

    // The hardware alone: the screen holds still and one frame at a time goes
    // through, each waited for in poll(). In the loop above a finished buffer is
    // only noticed once a frame, after the flip, so its ISP and latency rows count
    // whole frame times; these are the ISP's and encoder's own. The three scanout
    // buffers hold slightly different frames, so the encoder still sees motion.
    // Its packets go to the sink too, so --out ends with the frame --dump writes.
    let mut alone = Stats::default();
    for i in 0..ALONE_FRAMES {
        if pipe.submit(i % display.buffer_count(), seq)? {
            seq += 1;
        }
        for p in pipe.drain(Duration::from_secs(1))? {
            alone.take(&p);
            sink.send(&p.data, p.keyframe)?;
        }
    }
    // --dump: the last frame encoded, as the display has it, to check the stream's
    // colours against (the last packet in the --out file is this frame).
    if let Some(path) = &o.dump {
        let index = (ALONE_FRAMES - 1) % display.buffer_count();
        let len = pitch as usize * h as usize;
        // SAFETY: mapping `len` bytes of a dma-buf at least that large, read-only.
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, pipe.source_fd(index), 0)
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mmap scanout buffer: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: `ptr` maps `len` readable bytes until the munmap below.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec();
        // SAFETY: unmapping what mmap returned.
        unsafe { libc::munmap(ptr, len) };
        std::fs::write(path, bytes).map_err(|e| format!("{path}: {e}"))?;
        eprintln!("share-probe: wrote scanout buffer {index} ({w}x{h}, pitch {pitch}) to {path}");
    }

    let coded = s.sizes.len() + s.key_sizes.len();
    let bytes: usize = s.sizes.iter().chain(&s.key_sizes).sum();
    let avg = |v: &[usize]| v.iter().sum::<usize>() as f64 / v.len().max(1) as f64 / 1024.0;
    let row =
        |name: &str, v: &[Duration]| format!("| {name} | {:.2} ms | {:.2} ms |", pct(v, 0.5), pct(v, 0.99));
    let mut out = vec![
        format!("DRM driver: {}", display.driver()),
        format!("Output: {} at {w}x{h} @ {} Hz", display.output_name(), display.refresh_hz()),
        format!("wgpu adapter: {} ({:?})", target.adapter.name, target.adapter.backend),
        format!(
            "Pipeline: scanout buffers -> {}{}, {} in, set up in {:.0} ms",
            pipe.isp_card.as_ref().map_or(String::new(), |c| format!("{c} -> ")),
            pipe.encoder_card,
            v4l2::fourcc_name(pipe.input_format),
            pipe_setup.as_secs_f64() * 1000.0
        ),
        format!(
            "Stream: H.264 {}x{} at up to {} fps, {} Mbit/s VBR, keyframe every {} frames",
            pipe.stream.0, pipe.stream.1, o.fps, o.bitrate_mbps, config.keyframe_every
        ),
        format!("CMA: {}", cma()),
    ];
    out.extend(pipe.warnings.iter().map(|w| format!("Encoder refused: {w}")));
    out.extend([
        String::new(),
        "| Stage | p50 | p99 |".into(),
        "| --- | --- | --- |".into(),
        row("Render into the scanout buffer", &s.render),
        row("Wait for the hardware to release a buffer", &s.stall),
        row("ISP: scale and convert", &s.isp),
        row("Encode", &s.encode),
        row("Handed over to packet out (ISP + encode)", &s.latency),
        String::new(),
        format!("The hardware alone ({} frames, each waited for in poll()):", alone.latency.len()),
        String::new(),
        "| Stage | p50 | p99 |".into(),
        "| --- | --- | --- |".into(),
        row("ISP: scale and convert", &alone.isp),
        row("Encode", &alone.encode),
        row("Handed over to packet out (ISP + encode)", &alone.latency),
        String::new(),
        format!(
            "{} frames drawn in {:.2} s = {:.1} fps; {} handed to the encoder, {} dropped (no room), {} coded",
            o.frames.max(1),
            elapsed.as_secs_f64(),
            o.frames.max(1) as f64 / elapsed.as_secs_f64(),
            s.submitted,
            s.dropped,
            coded
        ),
        format!(
            "Packets: {:.1} KB average, keyframes {:.1} KB ({}); {:.2} Mbit/s over the run",
            avg(&s.sizes),
            avg(&s.key_sizes),
            s.key_sizes.len(),
            bytes as f64 * 8.0 / elapsed.as_secs_f64() / 1e6
        ),
        format!(
            "First packet carries SPS, PPS and an IDR slice: {}",
            s.first_self_contained.map_or("no packets".into(), |b| if b { "yes".into() } else { "no".to_string() })
        ),
        format!(
            "CPU: {:.1} ms per drawn frame ({:.1} user, {:.1} system; {:.0}% of one core), drawing included",
            cpu.as_secs_f64() * 1000.0 / o.frames.max(1) as f64,
            user.as_secs_f64() * 1000.0 / o.frames.max(1) as f64,
            system.as_secs_f64() * 1000.0 / o.frames.max(1) as f64,
            100.0 * cpu.as_secs_f64() / elapsed.as_secs_f64()
        ),
    ]);
    if sink.serving() {
        out.push(format!(
            "Viewers: {} joined, {:.1} MB sent, {} resyncs after falling behind",
            sink.stats.viewers,
            sink.stats.sent_bytes as f64 / 1e6,
            sink.stats.resyncs
        ));
    }
    if let Some(path) = &o.out {
        out.push(format!("Stream written to {path}"));
    }
    Ok(out)
}

/// `--list`: every V4L2 node, its queues' formats, and the CMA pool.
pub fn list() -> Result<Vec<String>, String> {
    let mut out = vec![format!("CMA: {}", cma())];
    let nodes = v4l2::nodes();
    if nodes.is_empty() {
        out.push("No /dev/video* nodes. Is the bcm2835-codec module loaded?".into());
    }
    for node in nodes {
        out.push(String::new());
        let d = match node {
            Ok(d) => d,
            Err(e) => {
                out.push(format!("- {e}"));
                continue;
            }
        };
        out.push(format!(
            "**{}: {}** (driver {}, caps {:#x}{}{})",
            d.path,
            d.card,
            d.driver,
            d.caps,
            if d.is_m2m() { ", memory-to-memory" } else { "" },
            if d.mplane { ", multi-planar" } else { "" }
        ));
        for (name, t) in [("reads", v4l2::BUF_TYPE_VIDEO_OUTPUT), ("writes", v4l2::BUF_TYPE_VIDEO_CAPTURE)] {
            let f = d.formats(t);
            if !f.is_empty() {
                let names: Vec<_> =
                    f.iter().map(|(c, desc)| format!("{} ({desc})", v4l2::fourcc_name(*c))).collect();
                out.push(format!("- {name}: {}", names.join(", ")));
            }
        }
    }
    Ok(out)
}
