//! `planes`: a window on an HVS overlay plane (plan B4 in
//! docs/pi4-gpu-measurements.md). The display hardware can show buffers on overlay
//! planes and blend them itself, so a window moved or faded there costs the GPU
//! nothing. This moves and fades window-sized buffers on planes by atomic commits,
//! one a vblank, drawing nothing, and records what the commits cost, the vblanks
//! missed and any HVS underrun the kernel logged; then asks the driver (TEST_ONLY)
//! how many it takes at once. Nobody watches the screen: an underflow can show as
//! flicker before the kernel says anything.
//!
//! It runs last: it puts a desktop frame on screen and leaves it there.

use super::Bench;

impl Bench<'_> {
    #[cfg(not(target_os = "linux"))]
    pub(super) fn planes(&mut self) -> Result<(), String> {
        self.skip("planes", "needs a display (Linux, DRM)");
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn planes(&mut self) -> Result<(), String> {
        if !self.has_scanout() {
            self.skip("planes", "needs a display whose buffers the GPU can import");
            return Ok(());
        }
        linux::run(self)
    }
}

#[cfg(target_os = "linux")]
pub(super) mod linux {
    use std::time::{Duration, Instant};

    use compositor::backend::kms::display::Card;
    use compositor::scene::{Rgba, Scene};
    use drm::Device as _;
    use drm::control::atomic::AtomicModeReq;
    use drm::control::{AtomicCommitFlags, Device as _, Event, crtc, framebuffer, plane, property};
    use serde_json::json;

    use super::super::dumb::Dumb;
    use super::super::{Bench, summarize};

    /// The window buffer: a 1280x800 window with its shadow round it.
    pub(crate) const WINDOW: (u32, u32) = (1280, 800);
    /// How far the shadow reaches, px.
    const SHADOW: u32 = 32;
    /// Frames a moving case runs: 10 s at 60 Hz.
    const FRAMES: usize = 600;
    /// Pixels a frame a window moves.
    const STEP: i32 = 10;

    /// One overlay plane's properties.
    pub(crate) struct Overlay {
        pub(crate) handle: plane::Handle,
        pub(crate) fb: property::Handle,
        pub(crate) crtc: property::Handle,
        pub(crate) crtc_x: property::Handle,
        pub(crate) crtc_y: property::Handle,
        pub(crate) crtc_w: property::Handle,
        pub(crate) crtc_h: property::Handle,
        pub(crate) src_x: property::Handle,
        pub(crate) src_y: property::Handle,
        pub(crate) src_w: property::Handle,
        pub(crate) src_h: property::Handle,
        pub(crate) alpha: Option<property::Handle>,
        /// `pixel blend mode`'s handle and its `Pre-multiplied` value.
        pub(crate) blend: Option<(property::Handle, u64)>,
        /// `zpos`'s handle and range.
        pub(crate) zpos: Option<(property::Handle, u64, u64)>,
    }

    fn props(card: &Card, handle: plane::Handle) -> Result<Vec<(String, property::Info, u64)>, String> {
        let values = card.get_properties(handle).map_err(|e| format!("plane properties: {e}"))?;
        let mut out = Vec::new();
        for (&p, &raw) in &values {
            if let Ok(info) = card.get_property(p) {
                out.push((info.name().to_string_lossy().into_owned(), info, raw));
            }
        }
        Ok(out)
    }

    /// The overlay planes `crtc` can use that show ARGB8888.
    pub(crate) fn overlays(card: &Card, crtc: crtc::Handle) -> Result<Vec<Overlay>, String> {
        card.set_client_capability(drm::ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("universal planes: {e}"))?;
        card.set_client_capability(drm::ClientCapability::Atomic, true)
            .map_err(|e| format!("atomic: {e}"))?;
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let mut found = Vec::new();
        for handle in card.plane_handles().map_err(|e| format!("list planes: {e}"))? {
            let info = card.get_plane(handle).map_err(|e| format!("get plane: {e}"))?;
            if !res.filter_crtcs(info.possible_crtcs()).contains(&crtc)
                || !info.formats().contains(&(drm::buffer::DrmFourcc::Argb8888 as u32))
            {
                continue;
            }
            let p = props(card, handle)?;
            let get = |name: &str| p.iter().find(|(n, ..)| n == name);
            let handle_of =
                |name: &str| get(name).map(|(_, i, _)| i.handle()).ok_or(format!("no {name} property"));
            let is_overlay = get("type").is_some_and(|(_, info, raw)| match info.value_type() {
                property::ValueType::Enum(e) => {
                    e.values().1.iter().any(|c| c.value() == *raw && c.name().to_bytes() == b"Overlay")
                }
                _ => false,
            });
            if !is_overlay {
                continue;
            }
            let blend = get("pixel blend mode").and_then(|(_, info, _)| match info.value_type() {
                property::ValueType::Enum(e) => e
                    .values()
                    .1
                    .iter()
                    .find(|c| c.name().to_bytes() == b"Pre-multiplied")
                    .map(|c| (info.handle(), c.value())),
                _ => None,
            });
            let zpos = get("zpos").and_then(|(_, info, _)| match info.value_type() {
                property::ValueType::UnsignedRange(lo, hi) if info.mutable() => {
                    Some((info.handle(), *lo, *hi))
                }
                _ => None,
            });
            found.push(Overlay {
                handle,
                fb: handle_of("FB_ID")?,
                crtc: handle_of("CRTC_ID")?,
                crtc_x: handle_of("CRTC_X")?,
                crtc_y: handle_of("CRTC_Y")?,
                crtc_w: handle_of("CRTC_W")?,
                crtc_h: handle_of("CRTC_H")?,
                src_x: handle_of("SRC_X")?,
                src_y: handle_of("SRC_Y")?,
                src_w: handle_of("SRC_W")?,
                src_h: handle_of("SRC_H")?,
                alpha: get("alpha").map(|(_, i, _)| i.handle()),
                blend,
                zpos,
            });
        }
        Ok(found)
    }

    /// A case: its name, how many planes, and where plane `i` goes at frame `f`.
    type Case = (String, usize, Box<dyn Fn(usize, usize) -> Place>);

    /// Where one plane goes this frame.
    #[derive(Clone, Copy)]
    struct Place {
        x: i32,
        y: i32,
        /// Shown this much of the buffer's size (1: unscaled).
        scale: f32,
        /// 0 to 1, where the plane has `alpha`.
        alpha: f32,
    }

    impl Overlay {
        fn add(
            &self,
            req: &mut AtomicModeReq,
            crtc: crtc::Handle,
            fb: framebuffer::Handle,
            p: Place,
            z: u64,
        ) {
            let id = self.handle.into();
            let (w, h) = WINDOW;
            req.add_raw_property(id, self.fb, u64::from(u32::from(fb)));
            req.add_raw_property(id, self.crtc, u64::from(u32::from(crtc)));
            // CRTC_X and _Y are signed 32-bit, as raw 64-bit values.
            req.add_raw_property(id, self.crtc_x, p.x as i64 as u64);
            req.add_raw_property(id, self.crtc_y, p.y as i64 as u64);
            req.add_raw_property(id, self.crtc_w, (w as f32 * p.scale).round() as u64);
            req.add_raw_property(id, self.crtc_h, (h as f32 * p.scale).round() as u64);
            req.add_raw_property(id, self.src_x, 0);
            req.add_raw_property(id, self.src_y, 0);
            req.add_raw_property(id, self.src_w, u64::from(w) << 16);
            req.add_raw_property(id, self.src_h, u64::from(h) << 16);
            if let Some(a) = self.alpha {
                req.add_raw_property(id, a, (p.alpha.clamp(0.0, 1.0) * 65535.0).round() as u64);
            }
            if let Some((b, premultiplied)) = self.blend {
                req.add_raw_property(id, b, premultiplied);
            }
            if let Some((zp, lo, hi)) = self.zpos {
                req.add_raw_property(id, zp, (lo + z).min(hi));
            }
        }

        pub(crate) fn off(&self, req: &mut AtomicModeReq) {
            req.add_raw_property(self.handle.into(), self.fb, 0);
            req.add_raw_property(self.handle.into(), self.crtc, 0);
        }
    }

    /// A window with a soft shadow, premultiplied ARGB8888: the body opaque, its
    /// title bar darker, the shadow fading out over `SHADOW` px.
    pub(crate) fn window_pixels(m: &mut [u8], pitch: usize) {
        let (w, h) = (WINDOW.0 as i32, WINDOW.1 as i32);
        let s = SHADOW as i32;
        for y in 0..h {
            for x in 0..w {
                // Distance outside the body (inset by the shadow).
                let dx = (s - x).max(x - (w - 1 - s)).max(0);
                let dy = (s - y).max(y - (h - 1 - s)).max(0);
                let px: [u8; 4] = if dx == 0 && dy == 0 {
                    let v = if y < s + 36 { 0xd8 } else { 0xf4 };
                    [v, v, v, 0xff] // B, G, R, A
                } else {
                    let d = ((dx * dx + dy * dy) as f32).sqrt() / s as f32;
                    let a = ((1.0 - d).max(0.0).powi(2) * 0.45 * 255.0) as u8;
                    [0, 0, 0, a] // black, premultiplied
                };
                let at = y as usize * pitch + x as usize * 4;
                m[at..at + 4].copy_from_slice(&px);
            }
        }
    }

    /// Kernel log lines that say the display fell behind (`vc4`, `hvs`, underrun).
    pub(crate) fn display_log() -> Vec<String> {
        let Ok(out) = std::process::Command::new("dmesg").output() else { return Vec::new() };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| {
                let l = l.to_lowercase();
                l.contains("underrun") || l.contains("hvs") || l.contains("vc4") || l.contains("fifo")
            })
            .map(String::from)
            .collect()
    }

    /// What one case did.
    struct Outcome {
        commits: Vec<Duration>,
        missed: u64,
        failed: usize,
        first_error: Option<String>,
        logged: Vec<String>,
    }

    /// Commit `place(frame, plane)` for `planes` planes each vblank for `FRAMES`
    /// frames, waiting for each commit's page-flip event before the next.
    fn run_case(
        card: &Card,
        crtc: crtc::Handle,
        overlays: &[Overlay],
        fb: framebuffer::Handle,
        planes: usize,
        place: impl Fn(usize, usize) -> Place,
    ) -> Outcome {
        let before = display_log();
        let mut out =
            Outcome { commits: Vec::new(), missed: 0, failed: 0, first_error: None, logged: Vec::new() };
        let mut last_seq: Option<u32> = None;
        let flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        for frame in 0..FRAMES {
            let mut req = AtomicModeReq::new();
            for (i, o) in overlays.iter().take(planes).enumerate() {
                o.add(&mut req, crtc, fb, place(frame, i), i as u64);
            }
            let t0 = Instant::now();
            let result = card.atomic_commit(flags, req);
            out.commits.push(t0.elapsed());
            if let Err(e) = result {
                out.failed += 1;
                out.first_error.get_or_insert_with(|| e.to_string());
                // EBUSY: the last flip is still pending; anything else won't change.
                if e.raw_os_error() != Some(16) {
                    break;
                }
                continue;
            }
            // Wait for this commit's flip.
            'wait: loop {
                match card.receive_events() {
                    Ok(events) => {
                        for e in events {
                            if let Event::PageFlip(f) = e {
                                if let Some(prev) = last_seq {
                                    out.missed += u64::from(f.frame.wrapping_sub(prev).saturating_sub(1));
                                }
                                last_seq = Some(f.frame);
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
        let after = display_log();
        out.logged = after.into_iter().skip(before.len()).collect();
        out
    }

    /// The most of `overlays` the driver takes at once (TEST_ONLY), each showing the
    /// window at `scale`, staggered over the screen.
    fn most_accepted(
        card: &Card,
        crtc: crtc::Handle,
        overlays: &[Overlay],
        fb: framebuffer::Handle,
        (w, h): (u32, u32),
        scale: f32,
    ) -> (usize, Option<String>) {
        let mut best = 0;
        let mut refusal = None;
        for n in 1..=overlays.len() {
            let mut req = AtomicModeReq::new();
            for (i, o) in overlays.iter().take(n).enumerate() {
                let span_x = (w as i32 - (WINDOW.0 as f32 * scale) as i32).max(1);
                let span_y = (h as i32 - (WINDOW.1 as f32 * scale) as i32).max(1);
                let p =
                    Place { x: (i as i32 * 211) % span_x, y: (i as i32 * 97) % span_y, scale, alpha: 1.0 };
                o.add(&mut req, crtc, fb, p, i as u64);
            }
            match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, req) {
                Ok(()) => best = n,
                Err(e) => {
                    refusal = Some(format!("{n} refused: {e}"));
                    break;
                }
            }
        }
        (best, refusal)
    }

    /// A bouncing position along x for plane `i` at `frame`, `STEP` px a frame.
    fn bounce(frame: usize, i: usize, (w, h): (u32, u32), scale: f32) -> (i32, i32) {
        let span = (w as i32 - (WINDOW.0 as f32 * scale) as i32).max(1);
        let travel = frame as i32 * STEP + i as i32 * 300;
        let x = travel % (2 * span);
        let x = if x > span { 2 * span - x } else { x };
        let y = ((60 + i * 90) as i32).min((h as i32 - (WINDOW.1 as f32 * scale) as i32).max(0));
        (x, y)
    }

    pub(super) fn run(b: &mut Bench) -> Result<(), String> {
        b.heading(
            "planes: a window on an overlay plane, no GPU drawing",
            "The primary plane shows a still frame of the 20-window demo desktop. A \
             1280x800 window with a soft shadow (premultiplied ARGB8888, one dumb \
             buffer) goes on one or more overlay planes, which then move 10 px a frame \
             (or fade) for 600 frames, one non-blocking atomic commit a vblank, each \
             waited for. Commit: the commit call's time. Missed: vblanks between flips \
             beyond one (from the flip events' frame counters). Log: new kernel lines \
             mentioning vc4, hvs, underrun or fifo. **Nobody watched the screen** (the \
             bench ran remotely), and the Pi 4's kernel never logs an HVS underflow (#1312): \
             no lines doesn't mean none.",
        );
        let (w, h) = (b.w, b.h);
        // A still desktop on the primary plane: drawn into the next buffer, flipped to.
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
        let mut lines = vec![format!(
            "{} overlay planes this display can use show ARGB8888; alpha on {}, premultiplied blending on {}, \
             settable zpos on {}.",
            overlays.len(),
            overlays.iter().filter(|o| o.alpha.is_some()).count(),
            overlays.iter().filter(|o| o.blend.is_some()).count(),
            overlays.iter().filter(|o| o.zpos.is_some()).count()
        )];
        lines.push(String::new());
        if overlays.is_empty() {
            b.out.extend(lines);
            b.out.push(String::new());
            return Ok(());
        }
        let mut dumb = Dumb::new(card, WINDOW, true)?;
        let pitch = dumb.pitch as usize;
        let mut rows = Vec::new();
        let mut json_rows: Vec<(String, serde_json::Value)> = Vec::new();
        let result = (|| -> Result<(), String> {
            dumb.write(card, |m| window_pixels(m, pitch))?;
            let fb = dumb.framebuffer(card)?;
            let still =
                |i: usize| Place { x: 200 + i as i32 * 300, y: 120 + i as i32 * 90, scale: 1.0, alpha: 1.0 };
            let mut cases: Vec<Case> = Vec::new();
            for n in [1, 2, 4, 6] {
                if n <= overlays.len() {
                    cases.push((
                        format!("move {n}"),
                        n,
                        Box::new(move |f, i| {
                            let (x, y) = bounce(f, i, (w, h), 1.0);
                            Place { x, y, scale: 1.0, alpha: 1.0 }
                        }),
                    ));
                }
            }
            if overlays[0].alpha.is_some() {
                cases.push((
                    "fade 1 (alpha 0 to 1 and back, every 2 s)".into(),
                    1,
                    Box::new(move |f, i| {
                        let t = (f % 120) as f32 / 60.0;
                        Place { alpha: if t <= 1.0 { t } else { 2.0 - t }, ..still(i) }
                    }),
                ));
            }
            cases.push((
                "move 1 scaled 0.95x".into(),
                1,
                Box::new(move |f, i| {
                    let (x, y) = bounce(f, i, (w, h), 0.95);
                    Place { x, y, scale: 0.95, alpha: 1.0 }
                }),
            ));
            for (name, n, place) in cases {
                eprintln!("kms-probe: bench planes: {name}");
                let o = run_case(card, crtc, &overlays, fb, n, place);
                rows.push((name, o));
            }
            let unscaled = most_accepted(card, crtc, &overlays, fb, (w, h), 1.0);
            let scaled = most_accepted(card, crtc, &overlays, fb, (w, h), 0.95);
            lines.push("| Case | Frames | Commit p50 | Commit p90 | Commit max | Missed vblanks | Failed commits | Log lines |".into());
            lines.push("| --- | --- | --- | --- | --- | --- | --- | --- |".into());
            for (name, o) in &rows {
                let s = summarize(&o.commits);
                let max = o.commits.iter().max().map_or(0.0, |d| d.as_secs_f64() * 1000.0);
                lines.push(format!(
                    "| {name} | {} | {:.3} ms | {:.3} ms | {max:.3} ms | {} | {}{} | {} |",
                    o.commits.len(),
                    s.p50,
                    s.p90,
                    o.missed,
                    o.failed,
                    o.first_error.as_ref().map_or(String::new(), |e| format!(" ({e})")),
                    o.logged.len()
                ));
            }
            lines.push(String::new());
            let refusal = |r: &Option<String>| r.as_ref().map_or("none refused".to_string(), Clone::clone);
            lines.push(format!(
                "TEST_ONLY: the driver takes {} window planes at once at {w}x{h} unscaled ({}), {} scaled 0.95x ({}).",
                unscaled.0,
                refusal(&unscaled.1),
                scaled.0,
                refusal(&scaled.1)
            ));
            let logged: Vec<&String> = rows.iter().flat_map(|(_, o)| &o.logged).collect();
            if !logged.is_empty() {
                lines.push(String::new());
                lines.push("Kernel lines logged during the cases:".into());
                lines.push(String::new());
                lines.extend(logged.iter().take(20).map(|l| format!("    {l}")));
            }
            for (name, o) in &rows {
                let s = summarize(&o.commits);
                json_rows.push((
                    name.clone(),
                    json!({ "frames": o.commits.len(), "commit": s.json(), "missed_vblanks": o.missed,
                            "failed": o.failed, "error": o.first_error, "log_lines": o.logged }),
                ));
            }
            json_rows.push((
                "test-only".into(),
                json!({ "unscaled": unscaled.0, "scaled": scaled.0, "unscaled_refusal": unscaled.1, "scaled_refusal": scaled.1 }),
            ));
            // Every plane off again, and wait for that to reach the screen.
            let mut req = AtomicModeReq::new();
            for o in &overlays {
                o.off(&mut req);
            }
            card.atomic_commit(AtomicCommitFlags::empty(), req).map_err(|e| format!("planes off: {e}"))?;
            let _ = card.destroy_framebuffer(fb);
            Ok(())
        })();
        dumb.free(card);
        for (case, j) in json_rows {
            b.row("planes", &case, j);
        }
        b.out.extend(lines);
        b.out.push(String::new());
        result
    }
}
