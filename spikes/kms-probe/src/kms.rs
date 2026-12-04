//! The probe's frame loop on top of the compositor's KMS display
//! ([`compositor::backend::kms::display`]), timing each stage separately.

use std::time::{Duration, Instant};

use compositor::backend::RenderHeight;
use compositor::backend::kms::display::{Display, RENDER_FORMAT};
use compositor::damage::DamageTracker;
use compositor::headless::Offscreen;
use compositor::scene::{Rgba, Scene};

use crate::{BgPlane, Options, Timings, animate};

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    let mut display = Display::open_mode(o.card.as_deref(), o.buffers, o.mode)?;
    if o.planes {
        return planes(&display);
    }
    if let Some(bg) = &o.bg_plane {
        return bg_plane(display, o, bg);
    }
    let mode = display.mode_size();
    let scaling = o.render_height.map(|rows| scale(&mut display, rows, o.filter));
    let (w, h) = display.size();

    let setup = Instant::now();
    // Direct scanout renders into the display's buffers, so the offscreen texture and
    // readback buffer go unused: keep them tiny.
    let (tw, th) = if o.direct { (1, 1) } else { (w, h) };
    let mut target = Offscreen::new(tw, th, RENDER_FORMAT)?;
    let gpu_setup = setup.elapsed();
    // Spike B: one texture per scanout buffer, backed by that buffer's memory. Not
    // being able to is a finding, not an error: report it (and any scaling) and stop.
    let mut scanout = Vec::new();
    if o.direct {
        let stop = |line: String| Ok(scaling.iter().cloned().chain([line]).collect());
        if target.adapter.device_type == wgpu::DeviceType::Cpu {
            return stop(format!(
                "Direct scanout: skipped. {} renders on the CPU, where copying is the only path.",
                target.adapter.name
            ));
        }
        let imported = display.export_buffers().and_then(|bufs| {
            bufs.into_iter().map(|(fd, pitch)| target.import_dmabuf(fd, w, h, pitch)).collect()
        });
        match imported {
            Ok(views) => scanout = views,
            Err(e) => return stop(format!("Direct scanout: not available on {}: {e}", target.adapter.name)),
        }
    }

    let mut scene = Scene::new();
    scene.apply_all(compositor::demo::build(w as f32, h as f32, o.windows));

    let mut out = vec![
        format!("DRM driver: {}", display.driver()),
        format!("Output: {} at {}x{} @ {} Hz", display.output_name(), mode.0, mode.1, display.refresh_hz()),
        scaling.unwrap_or_else(|| format!("Rendering at {w}x{h}, the display's own size")),
        format!(
            "wgpu adapter: {} ({:?}, driver {} {}), set up in {:.0} ms",
            target.adapter.name,
            target.adapter.backend,
            target.adapter.driver,
            target.adapter.driver_info,
            gpu_setup.as_secs_f64() * 1000.0
        ),
        format!(
            "Scene: {} windows, {} nodes; {} scanout buffers{}",
            o.windows,
            scene.len(),
            o.buffers,
            if o.damage { "; redrawing only what changed (region damage)" } else { "" }
        ),
        format!(
            "Scanout: {}",
            if o.direct {
                "direct (the GPU renders into each KMS buffer through a dma-buf)"
            } else {
                "copy (render offscreen, read back, copy into the KMS buffer)"
            }
        ),
        String::new(),
    ];

    // Buffers drawn into in turn: the scanout buffers, or the one offscreen texture.
    let mut damage = DamageTracker::new(if o.direct { o.buffers } else { 1 });
    let mut t = Timings::default();
    let started = Instant::now();
    let mut hud = String::from("starting");
    for frame in 0..o.frames.max(1) {
        let frame_start = Instant::now();
        let mut flip_wait = Duration::ZERO;
        // Double buffering: the free buffer is on screen until the pending flip lands.
        if display.buffer_count() < 3 {
            flip_wait += display.wait_for_flip()?;
        }
        animate(&mut scene, frame, &hud);

        let render_start = Instant::now();
        let list = scene.draw_list();
        let screen = (w as f32, h as f32);
        let buffer = if o.direct { display.back_index() } else { 0 };
        damage.next_frame(&list, screen);
        let region = if o.damage { damage.region_for(buffer, screen) } else { None };
        if let Some(r) = &region {
            t.damaged.push(r.iter().map(|r| r.area()).sum::<f32>() / (screen.0 * screen.1));
        } else {
            t.damaged.push(1.0);
        }
        if o.direct {
            // Straight into the back buffer; render_to returns once the GPU is done.
            target.render_to(&scanout[buffer], (w, h), &list, 1.0, Rgba::BLACK, region.as_deref())?;
            t.render.push(render_start.elapsed());
        } else {
            // Render and read back into a staging Vec, then copy into the mapped dumb
            // buffer, so the two costs show up separately.
            let mut rows: Vec<u8> = Vec::with_capacity((w * h * 4) as usize);
            target.render(&list, 1.0, Rgba::BLACK, region.as_deref(), |row| rows.extend_from_slice(row))?;
            t.render.push(render_start.elapsed());
            let copy_start = Instant::now();
            display.copy_into_back(&rows)?;
            t.copy.push(copy_start.elapsed());
        }
        damage.drew(buffer);
        t.encode.push(target.timing.encode);
        t.gpu.push(target.timing.gpu);
        t.read.push(target.timing.read);

        flip_wait += display.flip()?;
        t.flip_wait.push(flip_wait);
        t.frame.push(frame_start.elapsed());
        if frame % 30 == 29 {
            let recent = &t.frame[t.frame.len() - 30..];
            let avg = recent.iter().sum::<Duration>().as_secs_f64() / 30.0;
            hud = format!("kms-probe  {:.1} ms/frame  {:.0} fps", avg * 1000.0, 1.0 / avg);
        }
    }
    display.wait_for_flip()?;
    out.extend(t.report(started, o.direct));

    if !o.hold.is_zero() {
        // tools/spike-kms and tools/qemu-smoke.ts wait for this line before capturing.
        eprintln!("kms-probe: holding the last frame for {} s", o.hold.as_secs());
        std::thread::sleep(o.hold);
    }
    Ok(out)
}

/// Render at most `rows` rows and have the display's primary plane scale frames up to
/// the mode, then set `filter` if given. Returns the report's line about it. Neither
/// failing is an error: the probe then renders at the mode's size, or with the
/// driver's own filter, and the line says why.
fn scale(display: &mut Display, rows: u32, filter: Option<&str>) -> String {
    let mode = display.mode_size();
    let want = RenderHeight::AtMost(rows).size(mode, false);
    if want == mode {
        return format!("Rendering at {}x{}: the display has no more than {rows} rows", mode.0, mode.1);
    }
    if let Err(e) = display.scale_from(want) {
        return format!("Scaling unavailable ({e}); rendering at {}x{}", mode.0, mode.1);
    }
    let mut line =
        format!("Rendering at {}x{}, scaled up to {}x{} by the display", want.0, want.1, mode.0, mode.1);
    match filter.map(|f| (f, display.set_scaling_filter(f))) {
        None => {}
        Some((f, Ok(()))) => line.push_str(&format!(", SCALING_FILTER {f}")),
        Some((f, Err(e))) => line.push_str(&format!("; SCALING_FILTER {f} not set: {e}")),
    }
    line
}

/// The `--planes` report: each plane the card has, its formats and properties.
fn planes(display: &Display) -> Result<Vec<String>, String> {
    let (w, h) = display.mode_size();
    let mut out = vec![
        format!("DRM driver: {}", display.driver()),
        format!("Output: {} at {w}x{h} @ {} Hz", display.output_name(), display.refresh_hz()),
    ];
    for plane in display.planes()? {
        out.push(String::new());
        out.push(format!(
            "**Plane {}: {}**{}",
            plane.id,
            plane.kind,
            if plane.this_display { ", usable on this display" } else { ", not for this display" }
        ));
        out.push(String::new());
        out.push(format!("- formats: {}", plane.formats.join(" ")));
        out.extend(plane.properties.iter().map(|(name, value)| format!("- {name}: {value}")));
    }
    Ok(out)
}

/// The underrun count the display hardware (vc4's HVS) keeps, if it's readable.
fn hvs_underruns() -> Option<u64> {
    ["/sys/kernel/debug/dri/1/hvs_underrun", "/sys/kernel/debug/dri/0/hvs_underrun"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok()?.trim().parse().ok())
}

/// Spike for #108 (`--bg-plane`): the desktop's animated background on the primary
/// plane, at half size (scaled up by the display) unless `--full-background`, and
/// the windows over it on an overlay plane, drawn once, unless `--no-overlay`. Each
/// frame redraws only the background, as an animated one would on its own plane.
fn bg_plane(mut display: Display, o: &Options, bg: &BgPlane) -> Result<Vec<String>, String> {
    use compositor::background::Background;
    let mode = display.mode_size();
    let (lw, lh) = (mode.0 as f32, mode.1 as f32);
    let mut out = vec![
        format!("DRM driver: {}", display.driver()),
        format!("Output: {} at {}x{} @ {} Hz", display.output_name(), mode.0, mode.1, display.refresh_hz()),
    ];
    let underruns_before = hvs_underruns();

    // The background's size: half the mode's, or all of it.
    let small = (mode.0 / 2, mode.1 / 2);
    let scale = if bg.full {
        // Set the mode with the first buffer, as scale_from does for the small ones.
        out.push(format!("Background on the primary plane at {}x{}, the display's own size", mode.0, mode.1));
        1.0
    } else {
        display.scale_from(small)?;
        out.push(format!(
            "Background on the primary plane at {}x{}, scaled up to {}x{} by the display",
            small.0, small.1, mode.0, mode.1
        ));
        0.5
    };
    let (w, h) = display.size();
    let mut target = Offscreen::new(mode.0, mode.1, RENDER_FORMAT)?;
    out.push(format!("wgpu adapter: {} ({:?})", target.adapter.name, target.adapter.backend));

    let background = Background::parse(Some(&bg.value));
    let mut scene = Scene::new();
    scene.apply_all(compositor::demo::build(lw, lh, 0));
    let set = |scene: &mut Scene, t: f32| {
        if let serde_json::Value::Object(props) = background.desktop_props(t) {
            scene.apply(protocol::SceneOp::Set { id: compositor::demo::DESKTOP, props });
        }
    };
    set(&mut scene, 0.0);

    // The first frame must be on screen before an overlay plane can join it.
    let background_list = |scene: &mut Scene, t: f32| {
        let mut list = scene.draw_list();
        list.layers.truncate(1);
        list.particles = background.particles(t);
        list
    };
    let first = background_list(&mut scene, 0.0);
    target.resize(w, h);
    let mut rows: Vec<u8> = Vec::with_capacity((w * h * 4) as usize);
    target.render(&first, scale, Rgba::BLACK, None, |r| rows.extend_from_slice(r))?;
    display.copy_into_back(&rows)?;
    display.flip()?;
    display.wait_for_flip()?;

    if bg.overlay {
        // The windows, over a see-through desktop: the demo scene less its first
        // layer's quads, onto transparent.
        let mut windows = Scene::new();
        windows.apply_all(compositor::demo::build(lw, lh, o.windows));
        let mut list = windows.draw_list();
        if let Some(desktop) = list.layers.first_mut() {
            desktop.quads.clear();
        }
        target.resize(mode.0, mode.1);
        let mut over: Vec<u8> = Vec::with_capacity((mode.0 * mode.1 * 4) as usize);
        target.render(&list, 1.0, Rgba([0, 0, 0, 0]), None, |r| over.extend_from_slice(r))?;
        if let Some(path) = &bg.save {
            let img =
                compositor::headless::Image { width: mode.0, height: mode.1, pixels: bgra_to_rgba(&over) };
            img.save_png(std::path::Path::new(path)).map_err(|e| format!("save {path}: {e}"))?;
        }
        let plane = display.show_overlay(&over)?;
        out.push(format!(
            "Windows ({}) on overlay plane {plane}, {}x{} ARGB8888, drawn once",
            o.windows, mode.0, mode.1
        ));
        target.resize(w, h);
    } else {
        out.push("No overlay plane: the background alone".into());
    }

    // Frames: the background moves on 1/30 s each, as fast as flips allow.
    let mut t = Timings::default();
    let started = Instant::now();
    for frame in 1..=o.frames.max(1) {
        let frame_start = Instant::now();
        let time = frame as f32 / 30.0;
        set(&mut scene, time);
        let list = background_list(&mut scene, time);
        let render_start = Instant::now();
        rows.clear();
        target.render(&list, scale, Rgba::BLACK, None, |r| rows.extend_from_slice(r))?;
        t.render.push(render_start.elapsed());
        let copy_start = Instant::now();
        display.copy_into_back(&rows)?;
        t.copy.push(copy_start.elapsed());
        t.encode.push(target.timing.encode);
        t.gpu.push(target.timing.gpu);
        t.read.push(target.timing.read);
        t.damaged.push(1.0);
        let wait = display.flip()?;
        t.flip_wait.push(wait);
        t.frame.push(frame_start.elapsed());
    }
    display.wait_for_flip()?;
    if let Some(path) = &bg.writeback {
        match display.writeback_capture() {
            Ok(rgba) => {
                let img = compositor::headless::Image { width: mode.0, height: mode.1, pixels: rgba };
                img.save_png(std::path::Path::new(path)).map_err(|e| format!("save {path}: {e}"))?;
                out.push(format!("Writeback: what the display composited, saved to {path}"));
            }
            Err(e) => out.push(format!("Writeback: not captured: {e}")),
        }
    }
    out.push(String::new());
    out.extend(t.report(started, false));
    let elapsed = started.elapsed().as_secs_f64();
    out.push(format!("{} frames in {elapsed:.1} s: {:.1} fps", o.frames, o.frames as f64 / elapsed));
    match (underruns_before, hvs_underruns()) {
        (Some(a), Some(b)) => {
            out.push(format!("HVS underruns: {} during the run ({a} before, {b} after)", b - a))
        }
        _ => out.push("HVS underruns: not readable".into()),
    }
    if !o.hold.is_zero() {
        eprintln!("kms-probe: holding the last frame for {} s", o.hold.as_secs());
        std::thread::sleep(o.hold);
        if let (Some(a), Some(b)) = (underruns_before, hvs_underruns()) {
            out.push(format!("HVS underruns after holding {} s: {} in all", o.hold.as_secs(), b - a));
        }
    }
    Ok(out)
}

/// BGRA rows as RGBA, to save as PNG.
fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
}
