//! `canvas-plane`: a big canvas on its own display plane (docs/canvas-on-a-plane.md,
//! #97). A buffer bigger than the canvas's view goes on an overlay plane between the
//! background (the primary plane) and a full-screen frame (an ARGB overlay, clear
//! over the canvas, as the frame is over the background plane, #715). Panning moves
//! the plane's source rectangle; pinching scales it. No GPU drawing: one atomic
//! commit a vblank. It records what the commits cost, the vblanks missed and any
//! kernel lines about underruns, and asks the driver (TEST_ONLY) for the biggest
//! canvas buffer it shows. Nobody watches the screen: an HVS underflow can flicker
//! before the kernel says anything.
//!
//! It runs after `planes` and leaves the planes off.

use super::Bench;

impl Bench<'_> {
    #[cfg(not(target_os = "linux"))]
    pub(super) fn canvas_plane(&mut self) -> Result<(), String> {
        self.skip("canvas-plane", "needs a display (Linux, DRM)");
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn canvas_plane(&mut self) -> Result<(), String> {
        if !self.has_scanout() {
            self.skip("canvas-plane", "needs a display whose buffers the GPU can import");
            return Ok(());
        }
        linux::run(self)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::time::{Duration, Instant};

    use compositor::backend::kms::display::Card;
    use compositor::scene::{Rgba, Scene};
    use drm::control::atomic::AtomicModeReq;
    use drm::control::{AtomicCommitFlags, Device as _, Event, crtc, framebuffer};
    use serde_json::json;

    use super::super::dumb::Dumb;
    use super::super::planes::linux::{Overlay, WINDOW, display_log, overlays, window_pixels};
    use super::super::{Bench, summarize};

    /// Frames a case runs: 10 s at 60 Hz.
    const FRAMES: usize = 600;
    /// The zpos of each layer over the primary plane (the background, at 0).
    const CANVAS_Z: u64 = 1;
    const FRAME_Z: u64 = 2;
    const WINDOW_Z: u64 = 3;

    /// A plane's source rectangle in buffer pixels (fractional: the driver takes
    /// 16.16 fixed point) and where it goes on screen.
    #[derive(Clone, Copy, Debug)]
    struct Show {
        src: (f32, f32, f32, f32),
        dest: (i32, i32, u32, u32),
    }

    fn add(
        req: &mut AtomicModeReq,
        o: &Overlay,
        crtc: crtc::Handle,
        fb: framebuffer::Handle,
        s: Show,
        z: u64,
        blend: bool,
    ) {
        let id = o.handle.into();
        let fixed = |v: f32| (v.max(0.0) * 65536.0).round() as u64;
        req.add_raw_property(id, o.fb, u64::from(u32::from(fb)));
        req.add_raw_property(id, o.crtc, u64::from(u32::from(crtc)));
        req.add_raw_property(id, o.crtc_x, s.dest.0 as i64 as u64);
        req.add_raw_property(id, o.crtc_y, s.dest.1 as i64 as u64);
        req.add_raw_property(id, o.crtc_w, u64::from(s.dest.2));
        req.add_raw_property(id, o.crtc_h, u64::from(s.dest.3));
        req.add_raw_property(id, o.src_x, fixed(s.src.0));
        req.add_raw_property(id, o.src_y, fixed(s.src.1));
        req.add_raw_property(id, o.src_w, fixed(s.src.2));
        req.add_raw_property(id, o.src_h, fixed(s.src.3));
        if let Some(a) = o.alpha {
            req.add_raw_property(id, a, 0xffff);
        }
        if blend && let Some((b, premultiplied)) = o.blend {
            req.add_raw_property(id, b, premultiplied);
        }
        if let Some((zp, lo, hi)) = o.zpos {
            req.add_raw_property(id, zp, z.clamp(lo, hi));
        }
    }

    /// The canvas's view on screen: a big window's body, 64 px in from the sides,
    /// under a 96 px title bar and over a 64 px margin.
    fn view((w, h): (u32, u32)) -> (i32, i32, u32, u32) {
        (64, 96, w.saturating_sub(128).max(64), h.saturating_sub(160).max(64))
    }

    /// The canvas: a grid of coloured 256 px cells with lines every 64 px, so a
    /// pan or scale shows on screen.
    fn canvas_pixels(m: &mut [u8], pitch: usize, (w, h): (u32, u32)) {
        for y in 0..h as usize {
            let row = &mut m[y * pitch..y * pitch + w as usize * 4];
            for x in 0..w as usize {
                let line = x % 64 == 0 || y % 64 == 0;
                let (cx, cy) = (x / 256, y / 256);
                let px: [u8; 4] = if line {
                    [0x60, 0x60, 0x60, 0xff]
                } else {
                    let v = ((cx * 37 + cy * 91) % 64) as u8;
                    [0xc0 + v, 0xe0 - v, 0xf0 - v / 2, 0xff] // B, G, R, X
                };
                row[x * 4..x * 4 + 4].copy_from_slice(&px);
            }
        }
    }

    /// The frame: clear (premultiplied) everywhere but a window's chrome round the
    /// canvas's view: its title bar and a 1 px border, the view itself left clear.
    fn frame_pixels(m: &mut [u8], pitch: usize, (w, h): (u32, u32)) {
        let (vx, vy, vw, vh) = view((w, h));
        let (vx, vy, vw, vh) = (vx as usize, vy as usize, vw as usize, vh as usize);
        let (x0, y0, x1, y1) = (vx - 1, vy - 36, vx + vw + 1, vy + vh + 1);
        for y in 0..h as usize {
            let row = &mut m[y * pitch..y * pitch + w as usize * 4];
            for x in 0..w as usize {
                let inside = x >= x0 && x < x1 && y >= y0 && y < y1;
                let hole = x >= vx && x < vx + vw && y >= vy && y < vy + vh;
                let px: [u8; 4] = if !inside || hole {
                    [0, 0, 0, 0]
                } else if y < vy - 1 && x > x0 && x < x1 - 1 && y > y0 {
                    [0xe8, 0xe8, 0xe8, 0xff]
                } else {
                    [0x55, 0x55, 0x55, 0xff]
                };
                row[x * 4..x * 4 + 4].copy_from_slice(&px);
            }
        }
    }

    /// What one case did.
    struct Outcome {
        commits: Vec<Duration>,
        /// Time between page-flip events.
        intervals: Vec<Duration>,
        missed: u64,
        failed: usize,
        first_error: Option<String>,
        logged: Vec<String>,
    }

    /// Commit what `build` adds for frame `f`, each vblank for `FRAMES` frames,
    /// waiting for each commit's page-flip event before the next.
    fn run_case(card: &Card, build: impl Fn(usize, &mut AtomicModeReq)) -> Outcome {
        let before = display_log();
        let mut out = Outcome {
            commits: Vec::new(),
            intervals: Vec::new(),
            missed: 0,
            failed: 0,
            first_error: None,
            logged: Vec::new(),
        };
        let mut last: Option<(u32, Instant)> = None;
        let flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        for frame in 0..FRAMES {
            let mut req = AtomicModeReq::new();
            build(frame, &mut req);
            let t0 = Instant::now();
            let result = card.atomic_commit(flags, req);
            out.commits.push(t0.elapsed());
            if let Err(e) = result {
                out.failed += 1;
                out.first_error.get_or_insert_with(|| e.to_string());
                if e.raw_os_error() != Some(16) {
                    break;
                }
                continue;
            }
            'wait: loop {
                match card.receive_events() {
                    Ok(events) => {
                        for e in events {
                            if let Event::PageFlip(f) = e {
                                let now = Instant::now();
                                if let Some((seq, at)) = last {
                                    out.missed += u64::from(f.frame.wrapping_sub(seq).saturating_sub(1));
                                    out.intervals.push(now - at);
                                }
                                last = Some((f.frame, now));
                                break 'wait;
                            }
                        }
                    }
                    Err(e) => {
                        out.first_error.get_or_insert_with(|| format!("events: {e}"));
                        break 'wait;
                    }
                }
            }
        }
        out.logged = display_log().into_iter().skip(before.len()).collect();
        out
    }

    /// Whether the driver shows a `size` canvas buffer on `o`, its far corner in
    /// the view, with the frame over it (TEST_ONLY). `Err` says what failed first:
    /// making the buffer, its framebuffer, or the commit.
    fn takes(
        card: &Card,
        crtc: crtc::Handle,
        (o, frame_o): (&Overlay, &Overlay),
        frame_fb: framebuffer::Handle,
        screen: (u32, u32),
        size: (u32, u32),
    ) -> Result<(), String> {
        let (vx, vy, vw, vh) = view(screen);
        let dumb = Dumb::new(card, size, false).map_err(|e| format!("buffer: {e}"))?;
        let result = (|| {
            let fb = dumb.framebuffer(card).map_err(|e| format!("framebuffer: {e}"))?;
            let (sw, sh) = (vw.min(size.0) as f32, vh.min(size.1) as f32);
            let src = (size.0 as f32 - sw, size.1 as f32 - sh, sw, sh);
            let mut req = AtomicModeReq::new();
            add(&mut req, o, crtc, fb, Show { src, dest: (vx, vy, sw as u32, sh as u32) }, CANVAS_Z, false);
            let full = (0.0, 0.0, screen.0 as f32, screen.1 as f32);
            add(
                &mut req,
                frame_o,
                crtc,
                frame_fb,
                Show { src: full, dest: (0, 0, screen.0, screen.1) },
                FRAME_Z,
                true,
            );
            let r = card.atomic_commit(AtomicCommitFlags::TEST_ONLY, req).map_err(|e| format!("commit: {e}"));
            let _ = card.destroy_framebuffer(fb);
            r
        })();
        dumb.free(card);
        result
    }

    /// The largest of `sizes` that `takes` says yes to, and the first refusal.
    fn largest(
        sizes: &[(u32, u32)],
        mut test: impl FnMut((u32, u32)) -> Result<(), String>,
    ) -> (Option<(u32, u32)>, Option<String>) {
        let mut best = None;
        for &s in sizes {
            match test(s) {
                Ok(()) => best = Some(s),
                Err(e) => return (best, Some(format!("{}x{}: {e}", s.0, s.1))),
            }
        }
        (best, None)
    }

    pub(super) fn run(b: &mut Bench) -> Result<(), String> {
        b.heading(
            "canvas-plane: a big canvas on its own plane, panned and pinched with no GPU drawing",
            "The primary plane shows a still frame of the 20-window demo desktop (the \
             background). Over it, at zpos 1, an XRGB8888 canvas buffer bigger than its \
             view, shown in a big window's body; over that, at zpos 2, a full-screen \
             premultiplied ARGB8888 frame, clear except the window's title bar and border \
             (and clear over the canvas). Each case commits once a vblank for 600 frames, \
             changing only the canvas plane's source rectangle (or, last, also moving a \
             1280x800 window on a fourth plane). Commit: the commit call's time. Flip: \
             time between page-flip events (16.7 ms at 60 Hz). Missed: vblanks between \
             flips beyond one. Log: new kernel lines mentioning vc4, hvs, underrun or \
             fifo (the Pi 4's kernel never logs an underrun: #1312). **Nobody watched the \
             screen.** Then TEST_ONLY commits find the biggest \
             canvas buffer the driver shows.",
        );
        let (w, h) = (b.w, b.h);
        {
            let mut scene = Scene::new();
            scene.apply_all(compositor::demo::build(w as f32, h as f32, 20));
            let list = scene.draw_list();
            let d = b.kms.as_deref().ok_or("no display")?;
            let back = d.back_index();
            let (fd, pitch) = d.export_buffers()?.into_iter().nth(back).ok_or("no such buffer")?;
            let texture =
                b.target.import_dmabuf_texture(fd, w, h, pitch, 0, wgpu::TextureUsages::RENDER_ATTACHMENT)?;
            let view = texture.create_view(&Default::default());
            b.target.render_to(&view, (w, h), &list, 1.0, Rgba::BLACK, None)?;
            let d = b.kms.as_deref_mut().ok_or("no display")?;
            d.flip()?;
            d.wait_for_flip()?;
        }
        let d = b.kms.as_deref().ok_or("no display")?;
        let (card, crtc) = d.card();
        let overlays = overlays(card, crtc)?;
        let mut lines =
            vec![format!("Screen {w}x{h}; {} ARGB8888 overlay planes.", overlays.len()), String::new()];
        if overlays.len() < 3 || overlays[1].blend.is_none() {
            lines.push("Skipped: needs three overlays, the frame's with premultiplied blending.".into());
            b.out.extend(lines);
            b.out.push(String::new());
            return Ok(());
        }
        let (canvas_o, frame_o, window_o) = (&overlays[0], &overlays[1], &overlays[2]);
        let (vx, vy, vw, vh) = view((w, h));
        let mut frame = Dumb::new(card, (w, h), true)?;
        let mut window = Dumb::new(card, WINDOW, true)?;
        let mut json_rows: Vec<(String, serde_json::Value)> = Vec::new();
        let result = (|| -> Result<(), String> {
            let fp = frame.pitch as usize;
            frame.write(card, |m| frame_pixels(m, fp, (w, h)))?;
            let frame_fb = frame.framebuffer(card)?;
            let wp = window.pitch as usize;
            window.write(card, |m| window_pixels(m, wp))?;
            let window_fb = window.framebuffer(card)?;

            // The biggest buffer: wider at the view's height, then taller at its width.
            eprintln!("kms-probe: bench canvas-plane: sizes");
            let steps = [1.0f32, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0];
            let wide: Vec<(u32, u32)> = steps.iter().map(|k| (((vw as f32) * k) as u32, vh)).collect();
            let tall: Vec<(u32, u32)> = steps.iter().map(|k| (vw, ((vh as f32) * k) as u32)).collect();
            let test = |s| takes(card, crtc, (canvas_o, frame_o), frame_fb, (w, h), s);
            let (widest, wide_no) = largest(&wide, test);
            let (tallest, tall_no) = largest(&tall, test);
            // The canvas: its view and half a screen more each side, or as near as fits.
            let want = (vw + w, vh + h);
            let size = (widest.map_or(vw, |s| s.0).min(want.0), tallest.map_or(vh, |s| s.1).min(want.1));
            let both = takes(card, crtc, (canvas_o, frame_o), frame_fb, (w, h), size);
            let mut canvas = Dumb::new(card, size, false)?;
            let cp = canvas.pitch as usize;
            canvas.write(card, |m| canvas_pixels(m, cp, size))?;
            let canvas_fb = canvas.framebuffer(card)?;

            let full = Show { src: (0.0, 0.0, w as f32, h as f32), dest: (0, 0, w, h) };
            let (mx, my) = ((size.0 - vw.min(size.0)) as f32, (size.1 - vh.min(size.1)) as f32);
            // A position going back and forth over `span` at `step` a frame.
            let swing = |f: usize, step: f32, span: f32| {
                if span <= 0.0 {
                    return 0.0;
                }
                let t = (f as f32 * step) % (2.0 * span);
                if t > span { 2.0 * span - t } else { t }
            };
            let pan = move |f: usize, step: f32| Show {
                src: (swing(f, step, mx), swing(f, step * 0.5, my), vw as f32, vh as f32),
                dest: (vx, vy, vw, vh),
            };
            // Pinching: the source shown `k` times the view's size about the buffer's
            // middle, `k` going from 1 to `to` and back every 2 s.
            let pinch = move |f: usize, to: f32| {
                let t = (f % 120) as f32 / 60.0;
                let t = if t <= 1.0 { t } else { 2.0 - t };
                let k = 1.0 + (to - 1.0) * t;
                let (sw, sh) = ((vw as f32 * k).min(size.0 as f32), (vh as f32 * k).min(size.1 as f32));
                Show {
                    src: ((size.0 as f32 - sw) / 2.0, (size.1 as f32 - sh) / 2.0, sw, sh),
                    dest: (vx, vy, vw, vh),
                }
            };
            type Build<'a> = Box<dyn Fn(usize, &mut AtomicModeReq) + 'a>;
            let layers = |req: &mut AtomicModeReq, canvas: Show| {
                add(req, canvas_o, crtc, canvas_fb, canvas, CANVAS_Z, false);
                add(req, frame_o, crtc, frame_fb, full, FRAME_Z, true);
            };
            let cases: Vec<(String, Build)> = vec![
                ("still (baseline)".into(), Box::new(move |_, r| layers(r, pan(0, 0.0)))),
                ("pan 10 px a frame".into(), Box::new(move |f, r| layers(r, pan(f, 10.0)))),
                ("pan 40 px a frame".into(), Box::new(move |f, r| layers(r, pan(f, 40.0)))),
                (
                    "pan 10 px, canvas full screen".into(),
                    Box::new(move |f, r| {
                        let (sw, sh) = (w.min(size.0) as f32, h.min(size.1) as f32);
                        let s = Show {
                            src: (
                                swing(f, 10.0, size.0 as f32 - sw),
                                swing(f, 5.0, size.1 as f32 - sh),
                                sw,
                                sh,
                            ),
                            dest: (0, 0, sw as u32, sh as u32),
                        };
                        layers(r, s)
                    }),
                ),
                (
                    "pinch in to 2x (source 1 to 0.5 of the view)".into(),
                    Box::new(move |f, r| layers(r, pinch(f, 0.5))),
                ),
                (
                    "pinch out to 0.5x (source 1 to 2x the view)".into(),
                    Box::new(move |f, r| layers(r, pinch(f, 2.0))),
                ),
                (
                    "pan 10 px + a window moving on a 4th plane".into(),
                    Box::new(move |f, r| {
                        layers(r, pan(f, 10.0));
                        let x = swing(f, 10.0, w.saturating_sub(WINDOW.0) as f32) as i32;
                        let s = Show {
                            src: (0.0, 0.0, WINDOW.0 as f32, WINDOW.1 as f32),
                            dest: (x, 120.min(h.saturating_sub(WINDOW.1) as i32), WINDOW.0, WINDOW.1),
                        };
                        add(r, window_o, crtc, window_fb, s, WINDOW_Z, true);
                    }),
                ),
            ];
            let mut rows = Vec::new();
            for (name, build) in &cases {
                eprintln!("kms-probe: bench canvas-plane: {name}");
                rows.push((name.clone(), run_case(card, build)));
            }

            let size_line = |what: &str, best: Option<(u32, u32)>, no: &Option<String>| {
                format!(
                    "- {what}: {} ({})",
                    best.map_or("none".into(), |(a, c)| format!("{a}x{c}")),
                    no.as_deref().unwrap_or("every size tried was taken")
                )
            };
            lines.push(format!(
                "Canvas view {vw}x{vh} at ({vx}, {vy}). TEST_ONLY, a canvas buffer with the frame over it:"
            ));
            lines.push(String::new());
            lines.push(size_line(&format!("widest at {vh} rows"), widest, &wide_no));
            lines.push(size_line(&format!("tallest at {vw} columns"), tallest, &tall_no));
            lines.push(format!(
                "- used for the cases: {}x{} ({:.0} MB; wanted {}x{}): {}",
                size.0,
                size.1,
                f64::from(canvas.pitch) * f64::from(size.1) / 1e6,
                want.0,
                want.1,
                both.as_ref().map_or_else(|e| format!("refused, {e}"), |()| "taken".into())
            ));
            lines.push(String::new());
            lines.push(
                "| Case | Frames | Commit p50 | p90 | max | Flip p50 | Flip max | Missed vblanks | Failed | Log lines |".into(),
            );
            lines.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |".into());
            for (name, o) in &rows {
                let s = summarize(&o.commits);
                let f = summarize(&o.intervals);
                let max = |v: &[Duration]| v.iter().max().map_or(0.0, |d| d.as_secs_f64() * 1000.0);
                lines.push(format!(
                    "| {name} | {} | {:.3} ms | {:.3} | {:.3} | {:.2} ms | {:.2} | {} | {}{} | {} |",
                    o.commits.len(),
                    s.p50,
                    s.p90,
                    max(&o.commits),
                    f.p50,
                    max(&o.intervals),
                    o.missed,
                    o.failed,
                    o.first_error.as_ref().map_or(String::new(), |e| format!(" ({e})")),
                    o.logged.len()
                ));
                json_rows.push((
                    name.clone(),
                    json!({ "frames": o.commits.len(), "commit": s.json(), "flip": f.json(),
                            "missed_vblanks": o.missed, "failed": o.failed, "error": o.first_error,
                            "log_lines": o.logged }),
                ));
            }
            json_rows.push((
                "sizes".into(),
                json!({ "view": [vw, vh], "widest": widest, "wide_refusal": wide_no, "tallest": tallest,
                        "tall_refusal": tall_no, "used": size, "used_taken": both.is_ok() }),
            ));
            let logged: Vec<&String> = rows.iter().flat_map(|(_, o)| &o.logged).collect();
            if !logged.is_empty() {
                lines.push(String::new());
                lines.push("Kernel lines logged during the cases:".into());
                lines.push(String::new());
                lines.extend(logged.iter().take(20).map(|l| format!("    {l}")));
            }
            let mut req = AtomicModeReq::new();
            for o in &overlays {
                o.off(&mut req);
            }
            card.atomic_commit(AtomicCommitFlags::empty(), req).map_err(|e| format!("planes off: {e}"))?;
            for fb in [canvas_fb, frame_fb, window_fb] {
                let _ = card.destroy_framebuffer(fb);
            }
            canvas.free(card);
            Ok(())
        })();
        frame.free(card);
        window.free(card);
        for (case, j) in json_rows {
            b.row("canvas-plane", &case, j);
        }
        b.out.extend(lines);
        b.out.push(String::new());
        result
    }
}
