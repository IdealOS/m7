//! `alloc`: what making a texture costs (plan B2 in docs/pi4-gpu-measurements.md).
//! `compositor::buffered` notes that making one "can stall for 200 ms on a Pi 4";
//! a stall like that lands on an animation's first frame. This times it, every
//! sample, as the stall may be rare.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{Bench, GREY, round3};

/// Samples of each case.
const SAMPLES: usize = 10;
/// Window buffers kept alive for the second round, as when 20 windows are buffered.
const ALIVE: usize = 20;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

impl Bench<'_> {
    pub(super) fn alloc(&mut self) -> Result<(), String> {
        self.heading(
            "alloc: making a texture",
            "CPU time, every sample in order (ms). **create:** `create_texture` alone, each \
             kept alive so none reuses another's memory. **create + clear:** making one and \
             the first pass that clears it, waited for (when the memory is really \
             touched). **re-made:** the same, each made just after one of the same size \
             was dropped and the GPU let go of it: does wgpu or v3dv reuse the memory? \
             Then all of it again with 20 window-sized buffers (1280x896) already alive.",
        );
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        let sizes = [(512, 512), (1920, 1080), (self.w, self.h)];
        self.out.push("| Alive | Size | Case | Samples (ms) | Worst |".into());
        self.out.push("| --- | --- | --- | --- | --- |".into());
        for alive in [0, ALIVE] {
            let kept: Vec<wgpu::Texture> = (0..alive)
                .map(|_| {
                    let t = self.texture_with(1280, 896, "bench alloc window", usage);
                    let v = t.create_view(&Default::default());
                    let mut enc = self.device().create_command_encoder(&Default::default());
                    self.solid.pass(&mut enc, &v, false, &[], GREY);
                    self.target.queue().submit(Some(enc.finish()));
                    t
                })
                .collect();
            self.finish()?;
            for (w, h) in sizes {
                let mut cases: Vec<(&str, Vec<Duration>)> = Vec::new();

                let mut held = Vec::with_capacity(SAMPLES);
                let mut v = Vec::with_capacity(SAMPLES);
                for _ in 0..SAMPLES {
                    let t0 = Instant::now();
                    held.push(self.texture_with(w, h, "bench alloc", usage));
                    v.push(t0.elapsed());
                }
                cases.push(("create", v));
                drop(held);
                self.finish()?;

                let mut held = Vec::with_capacity(SAMPLES);
                let mut v = Vec::with_capacity(SAMPLES);
                for _ in 0..SAMPLES {
                    let t0 = Instant::now();
                    held.push(self.made_and_cleared(w, h, usage)?);
                    v.push(t0.elapsed());
                }
                cases.push(("create + clear", v));
                drop(held);
                self.finish()?;

                // One made and dropped first, so the first sample has one to reuse.
                drop(self.made_and_cleared(w, h, usage)?);
                self.finish()?;
                let mut v = Vec::with_capacity(SAMPLES);
                for _ in 0..SAMPLES {
                    let t0 = Instant::now();
                    let t = self.made_and_cleared(w, h, usage)?;
                    v.push(t0.elapsed());
                    drop(t);
                    self.finish()?;
                }
                cases.push(("re-made + clear", v));

                for (case, v) in cases {
                    let samples: Vec<f64> = v.iter().map(|d| round3(ms(*d))).collect();
                    let worst = samples.iter().copied().fold(0.0, f64::max);
                    let list: Vec<String> = samples.iter().map(|s| format!("{s:.2}")).collect();
                    self.out
                        .push(format!("| {alive} | {w}x{h} | {case} | {} | {worst:.2} |", list.join(" ")));
                    self.row(
                        "alloc",
                        &format!("{w}x{h} {case}"),
                        json!({ "alive": alive, "size": [w, h], "samples_ms": samples, "worst_ms": worst }),
                    );
                }
            }
            drop(kept);
            self.finish()?;
        }
        self.out.push(String::new());
        Ok(())
    }

    /// A new texture and the first pass that clears it, waited for.
    fn made_and_cleared(&self, w: u32, h: u32, usage: wgpu::TextureUsages) -> Result<wgpu::Texture, String> {
        let t = self.texture_with(w, h, "bench alloc", usage);
        let view = t.create_view(&Default::default());
        let mut enc = self.device().create_command_encoder(&Default::default());
        self.solid.pass(&mut enc, &view, false, &[], GREY);
        let index = self.target.queue().submit(Some(enc.finish()));
        self.target.wait(index)?;
        Ok(t)
    }
}
