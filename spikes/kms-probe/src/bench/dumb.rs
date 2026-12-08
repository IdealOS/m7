//! KMS dumb buffers for the bench: linear memory the CPU can write and the GPU can
//! import as a dma-buf (`layer`, `upload`), or a plane can show (`planes`). On vc4
//! they come from the CMA pool, which is small: making one can fail where a
//! texture wouldn't.

use std::os::fd::OwnedFd;

use compositor::backend::kms::display::Card;
use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{Device as _, dumbbuffer::DumbBuffer, framebuffer};

/// One dumb buffer. Give it back with [`Dumb::free`]; dropped, it stays until the
/// card is closed.
pub struct Dumb {
    buffer: DumbBuffer,
    /// Bytes from one row to the next.
    pub pitch: u32,
}

impl Dumb {
    /// A `w` x `h` buffer of 32-bit pixels: `XRGB8888`, or `ARGB8888` with `alpha`.
    pub fn new(card: &Card, (w, h): (u32, u32), alpha: bool) -> Result<Dumb, String> {
        let format = if alpha { DrmFourcc::Argb8888 } else { DrmFourcc::Xrgb8888 };
        let buffer =
            card.create_dumb_buffer((w, h), format, 32).map_err(|e| format!("a {w}x{h} dumb buffer: {e}"))?;
        let pitch = buffer.pitch();
        Ok(Dumb { buffer, pitch })
    }

    /// The buffer as a dma-buf, for the GPU to import.
    pub fn fd(&self, card: &Card) -> Result<OwnedFd, String> {
        card.buffer_to_prime_fd(self.buffer.handle(), drm::CLOEXEC | drm::RDWR)
            .map_err(|e| format!("export a dumb buffer: {e}"))
    }

    /// Let `f` write the buffer's bytes (`pitch` a row), through a CPU mapping.
    pub fn write(&mut self, card: &Card, f: impl FnOnce(&mut [u8])) -> Result<(), String> {
        let mut map =
            card.map_dumb_buffer(&mut self.buffer).map_err(|e| format!("map a dumb buffer: {e}"))?;
        f(&mut map);
        Ok(())
    }

    /// A framebuffer showing it (ARGB with depth 32, XRGB with 24), for a plane.
    pub fn framebuffer(&self, card: &Card) -> Result<framebuffer::Handle, String> {
        let depth = if self.buffer.format() == DrmFourcc::Argb8888 { 32 } else { 24 };
        card.add_framebuffer(&self.buffer, depth, 32).map_err(|e| format!("a framebuffer: {e}"))
    }

    pub fn free(self, card: &Card) {
        let _ = card.destroy_dumb_buffer(self.buffer);
    }
}
