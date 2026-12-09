//! Aliases of the scanout buffers that partial frames are drawn through (see
//! [`crate::alias`]): each a rectangle of one buffer imported as a render target of
//! its own. They're imported as damage needs them and kept a while, as the same
//! rectangle is often damaged again (a blinking caret, a clock, a progress bar).

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use crate::alias::{self, PxRect};
use crate::headless::Offscreen;

/// How many aliases to keep, most recently used last.
const KEEP: usize = 32;

pub struct Aliases {
    /// Each scanout buffer's dma-buf, in buffer order.
    buffers: Vec<OwnedFd>,
    /// The buffers' row pitch in bytes.
    pitch: u32,
    kept: Vec<Kept>,
    /// Since the last [`Aliases::report`]: imports, their time, and reuses.
    imports: u32,
    import_time: Duration,
    slowest: Duration,
    reused: u32,
    /// Imports refused so far.
    failures: u32,
}

/// Refused imports after which aliases go off for good: a driver that refuses
/// these would refuse the next, and each try costs.
const GIVE_UP: u32 = 8;

struct Kept {
    buffer: usize,
    rect: PxRect,
    view: wgpu::TextureView,
    _texture: wgpu::Texture,
}

impl Aliases {
    /// Aliases of `buffers` (dma-bufs, rows of `pitch` bytes), or why there can't be.
    pub fn new(buffers: Vec<OwnedFd>, pitch: u32) -> Result<Aliases, String> {
        if !alias::pitch_ok(pitch) {
            return Err(format!(
                "a {pitch}-byte pitch puts rows off the {}-byte alignment aliases need",
                alias::OFFSET_ALIGN
            ));
        }
        Ok(Aliases {
            buffers,
            pitch,
            kept: Vec::new(),
            imports: 0,
            import_time: Duration::ZERO,
            slowest: Duration::ZERO,
            reused: 0,
            failures: 0,
        })
    }

    /// A render target for each of `rects` (aligned, see [`alias::plan`]) of buffer
    /// `buffer`, imported unless kept from before.
    pub fn views(
        &mut self,
        target: &Offscreen,
        buffer: usize,
        rects: &[PxRect],
    ) -> Result<Vec<wgpu::TextureView>, String> {
        let mut views = Vec::with_capacity(rects.len());
        for &rect in rects {
            if let Some(i) = self.kept.iter().position(|k| k.buffer == buffer && k.rect == rect) {
                let k = self.kept.remove(i);
                views.push(k.view.clone());
                self.kept.push(k);
                self.reused += 1;
                continue;
            }
            let fd = self
                .buffers
                .get(buffer)
                .ok_or_else(|| format!("no scanout buffer {buffer}"))?
                .try_clone()
                .map_err(|e| format!("dup scanout dma-buf: {e}"))?;
            let started = Instant::now();
            let texture = target
                .import_dmabuf_texture(
                    fd,
                    rect[2],
                    rect[3],
                    self.pitch,
                    alias::offset(rect, self.pitch),
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                )
                .map_err(|e| format!("{e} (at {},{} in buffer {buffer})", rect[0], rect[1]))?;
            let took = started.elapsed();
            (self.imports, self.import_time) = (self.imports + 1, self.import_time + took);
            self.slowest = self.slowest.max(took);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            views.push(view.clone());
            self.kept.push(Kept { buffer, rect, view, _texture: texture });
            if self.kept.len() > KEEP {
                self.kept.remove(0);
            }
        }
        Ok(views)
    }

    /// An import [`Aliases::views`] asked for was refused: whether to give up on
    /// aliases now.
    pub fn failed(&mut self) -> bool {
        self.failures += 1;
        self.failures >= GIVE_UP
    }

    /// A line on imports and reuses since the last report, if there were any.
    pub fn report(&mut self) -> Option<String> {
        if self.imports == 0 && self.reused == 0 {
            return None;
        }
        let mean = self.import_time.checked_div(self.imports).unwrap_or_default();
        let line = format!(
            "aliases: {} imported (mean {:.2} ms, slowest {:.2} ms), {} reused, {} kept",
            self.imports,
            mean.as_secs_f64() * 1000.0,
            self.slowest.as_secs_f64() * 1000.0,
            self.reused,
            self.kept.len()
        );
        (self.imports, self.import_time, self.slowest, self.reused) = (0, Duration::ZERO, Duration::ZERO, 0);
        Some(line)
    }
}
