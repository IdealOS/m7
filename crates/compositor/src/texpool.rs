//! Textures kept after use, to be used again (#372).
//!
//! Making a texture on the Pi 4 stalls 30 to 65 ms every few makes, and nearly
//! every time for a screen-sized one (`docs/pi4-gpu-measurements.md`, B2), so a
//! window's buffer, or an animation's temporary, made on the first frame of an
//! open, close or minimize, held that frame up. The buffered compositor gives its
//! buffers back here when a layer goes or outgrows one, and takes them from here
//! before making new ones. Buffers come in `STEP`-rounded sizes, so one given back
//! usually fits the next asked for.
//!
//! What waits here unused is GPU memory nobody draws with, so it's kept within
//! [`BUDGET`] bytes (the oldest given back go first) and for at most [`KEEP`]
//! frames, and [`TexturePool::trim`] lets it all go.

/// The most bytes of textures kept unused.
pub(crate) const BUDGET: u64 = 64 << 20;
/// Frames a texture is kept unused before it goes: about 10 seconds of animation
/// at 60 fps, but frames only pass while something draws.
pub(crate) const KEEP: u64 = 600;

/// What a texture is: a pooled one is used again only for the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kind {
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
}

struct Kept {
    texture: wgpu::Texture,
    kind: Kind,
    /// The frame it was given back in.
    since: u64,
    /// Made ahead ([`TexturePool::reserve`]): kept until taken, whatever its age.
    reserved: bool,
}

#[derive(Default)]
pub(crate) struct TexturePool {
    kept: Vec<Kept>,
    frame: u64,
    /// Takes answered from the pool, and textures made, since it was made: for tests
    /// and the inspector.
    pub(crate) reused: u64,
    pub(crate) made: u64,
    reserved_once: bool,
}

/// A texture's bytes, at 4 a pixel (the formats pooled are all 4).
fn bytes(t: &wgpu::Texture) -> u64 {
    u64::from(t.width()) * u64::from(t.height()) * 4
}

impl TexturePool {
    /// A texture of `format` and `usage` at least `min` and at most `max` in each
    /// side: the smallest such kept one, or a new one `min` in size.
    pub(crate) fn take(
        &mut self,
        device: &wgpu::Device,
        label: &str,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
        min: (u32, u32),
        max: (u32, u32),
    ) -> wgpu::Texture {
        let kind = Kind { format, usage };
        let fits =
            |t: &wgpu::Texture| (min.0..=max.0).contains(&t.width()) && (min.1..=max.1).contains(&t.height());
        let best = self
            .kept
            .iter()
            .enumerate()
            .filter(|(_, k)| k.kind == kind && fits(&k.texture))
            .min_by_key(|(_, k)| bytes(&k.texture))
            .map(|(i, _)| i);
        if let Some(i) = best {
            self.reused += 1;
            return self.kept.swap_remove(i).texture;
        }
        self.made += 1;
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: min.0, height: min.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    }

    /// Keep `texture` for a later [`TexturePool::take`]. What it holds is left as it
    /// is: whoever takes it draws it whole, or clears it, first.
    pub(crate) fn give(&mut self, texture: wgpu::Texture) {
        let kind = Kind { format: texture.format(), usage: texture.usage() };
        self.kept.push(Kept { texture, kind, since: self.frame, reserved: false });
        self.keep_within_budget();
    }

    /// Make a texture ahead of the first frame that needs one, and keep it until
    /// one does: the first window animation's temporary, or a big window's buffer,
    /// then takes it instead of stalling. Once per pool.
    pub(crate) fn reserve(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
        size: (u32, u32),
    ) {
        if std::mem::replace(&mut self.reserved_once, true) {
            return;
        }
        let texture = self.take(device, "reserved", format, usage, size, size);
        self.made -= 1;
        let kind = Kind { format, usage };
        self.kept.push(Kept { texture, kind, since: self.frame, reserved: true });
    }

    /// A frame has passed: textures kept unused for [`KEEP`] frames go.
    pub(crate) fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.kept.retain(|k| k.reserved || frame - k.since < KEEP);
    }

    /// Let every kept texture go, for when GPU memory is short.
    pub(crate) fn trim(&mut self) {
        self.kept.clear();
    }

    /// The bytes kept unused.
    pub(crate) fn bytes(&self) -> u64 {
        self.kept.iter().map(|k| bytes(&k.texture)).sum()
    }

    fn keep_within_budget(&mut self) {
        // Oldest first (the kept list is in the order they were given back), and
        // never the reserved one, which doesn't count.
        let given =
            |p: &TexturePool| p.kept.iter().filter(|k| !k.reserved).map(|k| bytes(&k.texture)).sum::<u64>();
        while given(self) > BUDGET {
            let Some(i) = self.kept.iter().position(|k| !k.reserved) else { break };
            self.kept.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> Option<wgpu::Device> {
        match crate::headless::Offscreen::new(8, 8, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => Some(t.device().clone()),
            Err(e) if e.starts_with("no GPU adapter") => None,
            Err(e) => panic!("{e}"),
        }
    }

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
    const USAGE: wgpu::TextureUsages =
        wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

    #[test]
    fn a_texture_given_back_is_taken_again_when_it_fits() {
        let Some(device) = device() else { return };
        let mut pool = TexturePool::default();
        let t = pool.take(&device, "t", FORMAT, USAGE, (256, 128), (512, 256));
        assert_eq!((pool.made, pool.reused), (1, 0));
        pool.give(t);
        // Too big for this, so another is made.
        let small = pool.take(&device, "t", FORMAT, USAGE, (64, 64), (128, 128));
        assert_eq!((small.width(), pool.made, pool.reused), (64, 2, 0));
        // Another kind isn't used for it either.
        let other =
            pool.take(&device, "t", wgpu::TextureFormat::Bgra8UnormSrgb, USAGE, (256, 128), (512, 256));
        assert_eq!((pool.made, pool.reused), (3, 0));
        drop(other);
        // This one fits.
        let again = pool.take(&device, "t", FORMAT, USAGE, (200, 100), (400, 200));
        assert_eq!((again.width(), again.height(), pool.made, pool.reused), (256, 128, 3, 1));
        assert_eq!(pool.bytes(), 0);
    }

    #[test]
    fn kept_textures_go_after_a_while_and_over_the_budget() {
        let Some(device) = device() else { return };
        let mut pool = TexturePool::default();
        let t = pool.take(&device, "t", FORMAT, USAGE, (64, 64), (64, 64));
        pool.give(t);
        for _ in 0..KEEP - 1 {
            pool.end_frame();
        }
        assert_eq!(pool.bytes(), 64 * 64 * 4, "kept for a while");
        pool.end_frame();
        assert_eq!(pool.bytes(), 0, "then let go");
        // Screen-sized textures, 4 * 3440 * 1440 bytes each (about 19 MB): three fit
        // in the budget, so the oldest of four goes.
        let big: Vec<wgpu::Texture> =
            (0..4).map(|_| pool.take(&device, "big", FORMAT, USAGE, (3456, 1536), (3456, 1536))).collect();
        let first = big[0].clone();
        for t in big {
            pool.give(t);
        }
        assert!(pool.bytes() <= BUDGET);
        assert_eq!(pool.kept.len(), 3);
        // The reserved one stays however long, and over the budget, until taken.
        pool.reserve(&device, FORMAT, USAGE, (128, 128));
        pool.reserve(&device, FORMAT, USAGE, (128, 128));
        for _ in 0..KEEP * 2 {
            pool.end_frame();
        }
        assert_eq!(pool.kept.len(), 1, "only the reserved one left, made once");
        let t = pool.take(&device, "t", FORMAT, USAGE, (100, 100), (200, 200));
        assert_eq!((t.width(), pool.kept.len()), (128, 0));
        assert!(!pool.kept.iter().any(|k| k.texture == first), "the oldest went");
        pool.give(t);
        pool.trim();
        assert_eq!(pool.bytes(), 0);
    }
}
