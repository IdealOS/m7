//! `upload`: getting a window's or a photo's pixels to the GPU (plan B5 in
//! docs/pi4-gpu-measurements.md): `write_texture` into a tiled texture, the same
//! from another thread while a frame draws, and a dumb buffer the CPU fills, then
//! imports as a dma-buf. The memory section's `write_texture` of a whole screen is
//! the figure to compare with.

use std::time::{Duration, Instant};

use compositor::scene::{Rgba, Scene};
use serde_json::json;

use super::{Bench, round3, summarize};

/// A window's pixels, and a phone photo's.
const SIZES: [(&str, u32, u32); 2] = [("window", 1280, 800), ("photo", 4032, 3024)];
const RUNS: usize = 5;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn mbs(bytes: usize, ms: f64) -> f64 {
    if ms <= 0.0 { 0.0 } else { bytes as f64 / 1e6 / (ms / 1000.0) }
}

impl Bench<'_> {
    pub(super) fn upload(&mut self) -> Result<(), String> {
        self.heading(
            "upload: a window's and a photo's pixels to the GPU",
            "Five times each; best and median ms, and MB/s at the best. **write_texture:** \
             into a tiled texture, submitted and waited for. **…from a thread:** the same \
             on another thread while this one draws full frames of the 20-window demo \
             desktop; the frame column is the median frame meanwhile, against the frames \
             drawn alone. **Dumb buffer fill:** the CPU writing the pixels into a dumb \
             buffer (scanout-type, linear, write-combined memory); **import:** exporting it \
             as a dma-buf and importing that as a texture; **copy to tiled:** the GPU \
             copying the imported texture into a tiled one, as sampling it often would \
             need. The dumb buffer cases need a display, and the CMA pool to have room.",
        );
        self.out.push("| Picture | Way | Best | Median | MB/s at best | Frame meanwhile |".into());
        self.out.push("| --- | --- | --- | --- | --- | --- |".into());

        // Frames drawn alone, to compare with frames drawn during an upload.
        let frame_texture = self.frame_target(0)?;
        let frame_view = frame_texture.create_view(&Default::default());
        let mut scene = Scene::new();
        scene.apply_all(compositor::demo::build(self.w as f32, self.h as f32, 20));
        let list = scene.draw_list();
        let size = (self.w, self.h);
        let mut alone = Vec::new();
        for i in 0..self.warmup + 10 {
            let t0 = Instant::now();
            self.target.render_to(&frame_view, size, &list, 1.0, Rgba::BLACK, None)?;
            if i >= self.warmup {
                alone.push(t0.elapsed());
            }
        }
        let alone = summarize(&alone).p50;
        self.out.push(format!("| (none) | frames alone | | | | {alone:.2} ms |"));
        self.row("upload", "frames alone", json!({ "frame_p50_ms": round3(alone) }));

        for (name, w, h) in SIZES {
            let bytes = (w * h * 4) as usize;
            let pixels = vec![0x7fu8; bytes];
            let texture = self.texture_with(
                w,
                h,
                "bench upload",
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            );
            let write = |queue: &wgpu::Queue| {
                queue.write_texture(
                    texture.as_image_copy(),
                    &pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
                queue.submit(None)
            };
            let mut v = Vec::new();
            for _ in 0..RUNS + 1 {
                let t0 = Instant::now();
                let index = write(self.target.queue());
                self.target.wait(index)?;
                v.push(t0.elapsed());
            }
            v.remove(0);
            self.upload_row(name, "write_texture", bytes, &v, None);

            // The same from a worker thread, while this one draws frames.
            let queue = self.target.queue().clone();
            let device = self.device().clone();
            let mut during = Vec::new();
            let uploads = std::thread::scope(|s| -> Result<Vec<Duration>, String> {
                let worker = s.spawn(|| {
                    let mut v = Vec::new();
                    for _ in 0..RUNS {
                        let t0 = Instant::now();
                        let index = write(&queue);
                        device
                            .poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None })
                            .map_err(|e| format!("poll: {e}"))?;
                        v.push(t0.elapsed());
                    }
                    Ok::<_, String>(v)
                });
                while !worker.is_finished() {
                    let t0 = Instant::now();
                    self.target.render_to(&frame_view, size, &list, 1.0, Rgba::BLACK, None)?;
                    during.push(t0.elapsed());
                }
                worker.join().map_err(|_| "the upload thread panicked".to_string())?
            })?;
            let frame = summarize(&during).p50;
            self.upload_row(name, "write_texture from a thread", bytes, &uploads, Some(frame));

            // As the compositor does (#373): a strip of rows before each frame,
            // submitted with it, until the picture is all there.
            let strip_rows = (compositor::decode::STRIP_BYTES / (w as usize * 4)).max(1) as u32;
            let mut frames = Vec::new();
            let t0 = Instant::now();
            let mut row = 0;
            while row < h {
                let n = strip_rows.min(h - row);
                let start = (row * w * 4) as usize;
                let t = Instant::now();
                self.target.queue().write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y: row, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &pixels[start..start + (n * w * 4) as usize],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(n),
                    },
                    wgpu::Extent3d { width: w, height: n, depth_or_array_layers: 1 },
                );
                self.target.queue().submit(None);
                self.target.render_to(&frame_view, size, &list, 1.0, Rgba::BLACK, None)?;
                frames.push(t.elapsed());
                row += n;
            }
            let whole = t0.elapsed();
            let s = summarize(&frames);
            let worst = frames.iter().max().copied().map_or(0.0, ms);
            self.out.push(format!(
                "| {name} | 2 MB strips, one a frame ({} frames, {:.0} ms in all) | | | | {:.2} ms (worst {worst:.2}) |",
                frames.len(),
                ms(whole),
                s.p50
            ));
            self.row(
                "upload",
                &format!("{name} strips"),
                json!({ "bytes": bytes, "frames": frames.len(), "total_ms": round3(ms(whole)),
                        "frame_p50_ms": round3(s.p50), "frame_max_ms": round3(worst) }),
            );

            self.upload_dumb(name, (w, h));
        }
        self.out.push(String::new());
        Ok(())
    }

    fn upload_row(&mut self, name: &str, way: &str, bytes: usize, v: &[Duration], frame: Option<f64>) {
        let best = v.iter().min().copied().map_or(0.0, ms);
        let median = summarize(v).p50;
        let rate = mbs(bytes, best);
        let frame_cell = frame.map_or(String::new(), |f| format!("{f:.2} ms"));
        self.out
            .push(format!("| {name} | {way} | {best:.2} ms | {median:.2} ms | {rate:.0} | {frame_cell} |"));
        self.row(
            "upload",
            &format!("{name} {way}"),
            json!({ "bytes": bytes, "best_ms": round3(best), "median_ms": round3(median), "mb_per_s": rate.round(),
                    "frame_p50_ms": frame.map(round3) }),
        );
    }

    fn upload_failed(&mut self, name: &str, way: &str, why: &str) {
        let cell =
            if why == super::NO_DISPLAY { "n/a (no display)".to_string() } else { format!("failed: {why}") };
        self.out.push(format!("| {name} | {way} | {cell} | | | |"));
        self.row("upload", &format!("{name} {way}"), json!({ "error": why }));
    }

    /// Fill a dumb buffer on the CPU, import it, and copy it into a tiled texture.
    #[cfg(target_os = "linux")]
    fn upload_dumb(&mut self, name: &str, (w, h): (u32, u32)) {
        use super::dumb::Dumb;
        if !self.has_scanout() {
            self.upload_failed(name, "dumb buffer", super::NO_DISPLAY);
            return;
        }
        let bytes = (w * h * 4) as usize;
        let row: Vec<u8> = vec![0x5a; (w * 4) as usize];
        let (mut fills, mut imports, mut copies) = (Vec::new(), Vec::new(), Vec::new());
        let tiled = self.texture_with(w, h, "bench upload tiled", wgpu::TextureUsages::COPY_DST);
        for _ in 0..RUNS {
            let card = self.card().expect("checked by has_scanout");
            let mut dumb = match Dumb::new(card, (w, h), false) {
                Ok(d) => d,
                Err(e) => {
                    let cma = std::fs::read_to_string("/proc/meminfo")
                        .ok()
                        .and_then(|m| {
                            m.lines()
                                .find(|l| l.starts_with("CmaFree"))
                                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                        })
                        .unwrap_or_default();
                    self.upload_failed(name, "dumb buffer", &format!("{e} ({cma})"));
                    return;
                }
            };
            let pitch = dumb.pitch as usize;
            let t0 = Instant::now();
            let filled = dumb.write(card, |m| {
                for y in 0..h as usize {
                    m[y * pitch..y * pitch + row.len()].copy_from_slice(&row);
                }
            });
            fills.push(t0.elapsed());
            let result = filled.and_then(|()| {
                let t0 = Instant::now();
                let texture = self.target.import_dmabuf_texture(
                    dumb.fd(card)?,
                    w,
                    h,
                    dumb.pitch,
                    0,
                    wgpu::TextureUsages::COPY_SRC,
                )?;
                imports.push(t0.elapsed());
                let t0 = Instant::now();
                let mut enc = self.device().create_command_encoder(&Default::default());
                enc.copy_texture_to_texture(
                    texture.as_image_copy(),
                    tiled.as_image_copy(),
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
                let index = self.target.queue().submit(Some(enc.finish()));
                self.target.wait(index)?;
                copies.push(t0.elapsed());
                Ok(())
            });
            dumb.free(card);
            if let Err(e) = result {
                self.upload_failed(name, "dumb buffer import", &e);
                return;
            }
        }
        self.upload_row(name, "dumb buffer: CPU fill", bytes, &fills, None);
        self.upload_row(name, "dumb buffer: import", bytes, &imports, None);
        self.upload_row(name, "dumb buffer: copy to tiled", bytes, &copies, None);
    }

    #[cfg(not(target_os = "linux"))]
    fn upload_dumb(&mut self, name: &str, _size: (u32, u32)) {
        self.upload_failed(name, "dumb buffer", super::NO_DISPLAY);
    }
}
