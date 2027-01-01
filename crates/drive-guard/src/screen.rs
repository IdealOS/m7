//! The display, taken over from the compositor once that's been stopped: plain pictures
//! in the kernel's own buffers, which need no graphics driver's library.

use std::fs::File;
use std::os::fd::{AsFd, BorrowedFd};

use drm::Device as _;
use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{
    ClipRect, Device as _, Mode, ModeTypeFlags, connector, crtc, dumbbuffer::DumbBuffer, framebuffer,
};

use crate::message::Picture;

struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

/// One monitor or panel.
struct Output {
    size: (usize, usize),
    crtc: crtc::Handle,
    connector: connector::Handle,
    mode: Mode,
    /// The computer's own panel, which a closed lid covers.
    own: bool,
    /// Whether it's on, once that's been chosen.
    lit: Option<bool>,
    buffer: DumbBuffer,
    shown: framebuffer::Handle,
}

/// Every display that's connected to one graphics device.
pub struct Screen {
    card: Card,
    outputs: Vec<Output>,
}

impl Screen {
    /// Take the first graphics device with a display. The compositor must have ended.
    /// Nothing shows until [`Screen::light`].
    pub fn take() -> Result<Screen, String> {
        let mut why = "there's no graphics device".to_owned();
        for n in 0..8 {
            let path = format!("/dev/dri/card{n}");
            let Ok(file) = File::options().read(true).write(true).open(&path) else { continue };
            match Screen::on(Card(file)) {
                Ok(screen) => return Ok(screen),
                Err(e) => why = format!("{path}: {e}"),
            }
        }
        Err(why)
    }

    fn on(card: Card) -> Result<Screen, String> {
        let io = |what: &'static str| move |e: std::io::Error| format!("can't {what}: {e}");
        // Only the one that opened it first has it already.
        card.acquire_master_lock().map_err(io("be the one that draws"))?;
        let all = card.resource_handles().map_err(io("ask what's there"))?;
        let mut free: Vec<crtc::Handle> = all.crtcs().to_vec();
        let mut outputs = Vec::new();
        for &handle in all.connectors() {
            let Ok(found) = card.get_connector(handle, true) else { continue };
            if found.state() != connector::State::Connected {
                continue;
            }
            let preferred = found.modes().iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED));
            let Some(&mode) = preferred.or(found.modes().first()) else { continue };
            let usable = found
                .encoders()
                .iter()
                .filter_map(|&e| card.get_encoder(e).ok())
                .flat_map(|e| all.filter_crtcs(e.possible_crtcs()))
                .find(|c| free.contains(c));
            let Some(crtc) = usable else { continue };
            let (w, h) = mode.size();
            let buffer = card
                .create_dumb_buffer((w.into(), h.into()), DrmFourcc::Xrgb8888, 32)
                .map_err(io("make a picture"))?;
            let shown = card.add_framebuffer(&buffer, 24, 32).map_err(io("show a picture"))?;
            free.retain(|&c| c != crtc);
            // An emulator's is called virtual.
            let panels = [
                connector::Interface::EmbeddedDisplayPort,
                connector::Interface::LVDS,
                connector::Interface::DSI,
                connector::Interface::Virtual,
            ];
            let own = panels.contains(&found.interface());
            let size = (w.into(), h.into());
            let output = Output { size, crtc, connector: handle, mode, own, lit: None, buffer, shown };
            // A laptop's own panel first: that's where the pointer is.
            if own { outputs.insert(0, output) } else { outputs.push(output) }
        }
        if outputs.is_empty() { Err("no display is connected".into()) } else { Ok(Screen { card, outputs }) }
    }

    /// Turn the displays on, but for the computer's own while the lid is closed. Returns
    /// whether that changed anything.
    pub fn light(&mut self, lid_closed: bool) -> Result<bool, String> {
        let mut changed = false;
        for o in &mut self.outputs {
            let want = !(o.own && lid_closed);
            if o.lit == Some(want) {
                continue;
            }
            let done = if want {
                self.card.set_crtc(o.crtc, Some(o.shown), (0, 0), &[o.connector], Some(o.mode))
            } else {
                self.card.set_crtc(o.crtc, None, (0, 0), &[], None)
            };
            done.map_err(|e| format!("can't turn a display {}: {e}", if want { "on" } else { "off" }))?;
            (o.lit, changed) = (Some(want), true);
        }
        Ok(changed)
    }

    /// Whether anyone could see the message.
    pub fn lit(&self) -> bool {
        self.outputs.iter().any(|o| o.lit == Some(true))
    }

    /// The size of each display; the pointer is on the first.
    pub fn sizes(&self) -> Vec<(usize, usize)> {
        self.outputs.iter().map(|o| o.size).collect()
    }

    /// Put `picture` on display number `output`, which it has the size of.
    pub fn show(&mut self, output: usize, picture: &Picture) -> Result<(), String> {
        let Output { buffer, shown, .. } = &mut self.outputs[output];
        let pitch = buffer.pitch() as usize;
        let mut memory = self.card.map_dumb_buffer(buffer).map_err(|e| format!("can't draw: {e}"))?;
        for (row, pixels) in memory.chunks_exact_mut(pitch).zip(picture.pixels.chunks_exact(picture.width)) {
            for (to, pixel) in row.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                *to = pixel.to_le_bytes();
            }
        }
        drop(memory);
        // For displays that copy the picture, such as an emulator's. Others refuse.
        let all = ClipRect::new(0, 0, picture.width as u16, picture.height as u16);
        let _ = self.card.dirty_framebuffer(*shown, &[all]);
        Ok(())
    }
}
