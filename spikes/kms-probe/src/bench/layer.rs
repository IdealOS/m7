//! `layer`: a small change in a window's buffer (plan B1 in
//! docs/pi4-gpu-measurements.md). The floor section found that a pass over the
//! screen costs its whole area however little is drawn in it; this asks whether
//! a pass over a buffered window's texture does too, what the ways round that
//! cost, and what an extra pass or submit adds.

use serde_json::json;

use super::{Bench, GREY, NO_DISPLAY, Px, Summary, round3};

/// Window buffers' sizes, before rounding up to `STEP` as `compositor::buffered`
/// makes them: a dialog, a laptop-sized window, a large one and a nearly full
/// screen one.
const SIZES: [(u32, u32); 4] = [(512, 512), (1280, 800), (1920, 1280), (2560, 1408)];
/// `compositor::buffered`'s STEP: buffers are made in steps of this many pixels.
const STEP: u32 = 128;
/// A text caret, or one typed character.
const CARET: (u32, u32) = (16, 24);

pub(super) fn round_up(v: u32, step: u32) -> u32 {
    v.div_ceil(step) * step
}

/// The rectangle an alias of `r` covers: its x rounded down to a multiple of 16
/// and its width up to one (`compositor::alias` does the same for the screen).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn alias_rect([x, y, w, h]: Px) -> Px {
    let ax = x / 16 * 16;
    [ax, y, round_up(x + w - ax, 16), h]
}

impl Bench<'_> {
    pub(super) fn layer(&mut self) -> Result<(), String> {
        self.heading(
            "layer: one caret-sized change in a window's buffer",
            "GPU time (p50 / p90) to change a 16x24 rectangle in the middle of a window's \
             buffer (a GPU-owned texture, as `compositor::buffered` makes them). **Load + \
             draw:** today's partial redraw, a pass over the whole buffer that loads it, \
             with one draw scissored to the rectangle. **Scratch + copy:** draw into a \
             16x24 texture, then copy it into the buffer. **Alias:** the buffer made as a \
             dumb buffer and imported, with the rectangle (x rounded to 16) imported as a \
             texture of its own, cleared and drawn whole; it needs a display. Then the \
             same draw as 1 to 8 load passes in one submit, and 8 draws in 1 to 8 \
             submits (CPU encoding and submitting included), to price a pass and a submit.",
        );
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let cell = |s: &Result<Summary, String>| match s {
            Ok(s) => format!("{:.2} / {:.2} ms", s.p50, s.p90),
            Err(e) if e == NO_DISPLAY => "n/a".into(),
            Err(e) => format!("failed: {e}"),
        };
        let mut methods = vec![
            "| Buffer | MB | Load + draw | Scratch + copy | Alias: clear + draw |".to_string(),
            "| --- | --- | --- | --- | --- |".into(),
        ];
        let mut extra = vec![
            "| Buffer | 1 pass | 2 passes | 4 passes | 8 passes | 1 submit | 2 submits | 4 submits | 8 submits |"
                .to_string(),
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- |".into(),
        ];
        for (w, h) in SIZES {
            let (w, h) = (round_up(w, STEP), round_up(h, STEP));
            let buffer = self.texture_with(w, h, "bench layer", usage);
            let view = buffer.create_view(&Default::default());
            // Written once, so wgpu doesn't clear it before the first timed load.
            self.time_gpu(|enc| self.solid.pass(enc, &view, false, &[], GREY))?;
            let caret: Px = [w / 2 - 5, h / 2 - 7, CARET.0, CARET.1];
            let load = self.time_gpu(|enc| self.solid.pass(enc, &view, true, &[caret], GREY));

            let scratch = self.texture(CARET.0, CARET.1, "bench layer scratch");
            let scratch_view = scratch.create_view(&Default::default());
            let copy = self.time_gpu(|enc| {
                self.solid.pass(enc, &scratch_view, false, &[[0, 0, CARET.0, CARET.1]], GREY);
                enc.copy_texture_to_texture(
                    scratch.as_image_copy(),
                    wgpu::TexelCopyTextureInfo {
                        texture: &buffer,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: caret[0], y: caret[1], z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d { width: CARET.0, height: CARET.1, depth_or_array_layers: 1 },
                )
            });
            let alias = self.layer_alias((w, h), caret);

            let mut passes = Vec::new();
            for n in [1, 2, 4, 8] {
                passes.push(self.time_gpu(|enc| {
                    for _ in 0..n {
                        self.solid.pass(enc, &view, true, &[caret], GREY);
                    }
                }));
            }
            let mut submits = Vec::new();
            for k in [1usize, 2, 4, 8] {
                submits.push(self.time_submits(k, |enc| {
                    let draws = vec![caret; 8 / k];
                    self.solid.pass(enc, &view, true, &draws, GREY);
                }));
            }

            let mb = f64::from(w) * f64::from(h) * 4.0 / 1e6;
            methods.push(format!(
                "| {w}x{h} | {mb:.1} | {} | {} | {} |",
                cell(&load),
                cell(&copy),
                cell(&alias)
            ));
            let cells: Vec<String> = passes.iter().chain(&submits).map(cell).collect();
            extra.push(format!("| {w}x{h} | {} |", cells.join(" | ")));
            let case = format!("{w}x{h}");
            for (method, s) in [("load+draw", &load), ("scratch+copy", &copy), ("alias", &alias)] {
                let mut j = match s {
                    Ok(s) => s.json(),
                    Err(e) => json!({ "error": e }),
                };
                j["method"] = method.into();
                j["mb"] = round3(mb).into();
                self.row("layer", &case, j);
            }
            for (i, n) in [1, 2, 4, 8].into_iter().enumerate() {
                for (kind, s) in [("passes", &passes[i]), ("submits", &submits[i])] {
                    let mut j = match s {
                        Ok(s) => s.json(),
                        Err(e) => json!({ "error": e }),
                    };
                    j["method"] = format!("{n} {kind}").into();
                    self.row("layer", &case, j);
                }
            }
        }
        self.out.extend(methods);
        self.out.push(String::new());
        self.out.extend(extra);
        self.out.push(String::new());
        Ok(())
    }

    /// Time `record`'s commands recorded into `k` command buffers, each submitted on
    /// its own, from the first being recorded until the GPU has done the last.
    fn time_submits(
        &self,
        k: usize,
        mut record: impl FnMut(&mut wgpu::CommandEncoder),
    ) -> Result<Summary, String> {
        let mut v = Vec::with_capacity(self.frames);
        for i in 0..self.warmup + self.frames {
            let started = std::time::Instant::now();
            let mut last = None;
            for _ in 0..k {
                let mut enc =
                    self.device().create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                record(&mut enc);
                last = Some(self.target.queue().submit(Some(enc.finish())));
            }
            if let Some(index) = last {
                self.target.wait(index)?;
            }
            if i >= self.warmup {
                v.push(started.elapsed());
            }
        }
        Ok(super::summarize(&v))
    }

    /// The caret drawn through an alias of a dumb buffer the size of the window's.
    #[cfg(target_os = "linux")]
    fn layer_alias(&self, (w, h): (u32, u32), caret: Px) -> Result<Summary, String> {
        if !self.has_scanout() {
            return Err(NO_DISPLAY.into());
        }
        let card = self.card().ok_or(NO_DISPLAY)?;
        let dumb = super::dumb::Dumb::new(card, (w, h), false)?;
        let result = (|| {
            let [x, y, aw, ah] = alias_rect(caret);
            let offset = u64::from(y) * u64::from(dumb.pitch) + u64::from(x) * 4;
            let texture = self.target.import_dmabuf_texture(
                dumb.fd(card)?,
                aw,
                ah,
                dumb.pitch,
                offset,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )?;
            let view = texture.create_view(&Default::default());
            self.time_gpu(|enc| self.solid.pass(enc, &view, false, &[[0, 0, aw, ah]], GREY))
        })();
        dumb.free(card);
        result
    }

    #[cfg(not(target_os = "linux"))]
    fn layer_alias(&self, _size: (u32, u32), _caret: Px) -> Result<Summary, String> {
        Err(NO_DISPLAY.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_round_up_to_steps() {
        let sizes: Vec<(u32, u32)> =
            SIZES.iter().map(|&(w, h)| (round_up(w, STEP), round_up(h, STEP))).collect();
        assert_eq!(sizes, [(512, 512), (1280, 896), (1920, 1280), (2560, 1408)]);
    }

    #[test]
    fn aliases_start_on_16_and_cover_the_rectangle() {
        assert_eq!(alias_rect([635, 441, 16, 24]), [624, 441, 32, 24]);
        assert_eq!(alias_rect([640, 10, 16, 24]), [640, 10, 16, 24]);
        let [x, _, w, _] = alias_rect([1275, 0, 16, 24]);
        assert!(x % 16 == 0 && w % 16 == 0 && x <= 1275 && x + w >= 1275 + 16);
    }
}
