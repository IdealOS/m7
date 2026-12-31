//! What the monitor shows, read back through the display hardware (#171).
//!
//! The Pi's display controller can write a picture to memory instead of to a
//! monitor: its `Writeback` connector. That connector has a CRTC of its own, so it
//! can't listen in on the monitor's. Instead each plane showing on the monitor is
//! shown on the writeback CRTC too: the same buffer, place, opacity and order, copied
//! from the kernel's own state. The hardware that mixes the monitor's picture then
//! mixes this one, so it has the cursor, video and every other plane in it, which a
//! picture drawn offscreen doesn't.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use drm::Device as _;
use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::atomic::AtomicModeReq;
use drm::control::dumbbuffer::DumbBuffer;
use drm::control::{
    AtomicCommitFlags, Device as ControlDevice, Mode, connector, crtc, framebuffer, plane, property,
};

use super::display::Card;
use super::plane::Props;
use crate::headless::Image;

/// How long the hardware may take over a frame before it's given up on.
const TIMEOUT: Duration = Duration::from_millis(500);

/// Plane properties that aren't the monitor's to copy: where the plane goes is set
/// here, and the rest are for one commit.
const OWN: [&str; 4] = ["type", "CRTC_ID", "IN_FENCE_FD", "FB_DAMAGE_CLIPS"];

/// The planes on a monitor, copied to the writeback connector and read from there.
/// [`Writeback::close`] it when done: until then the display controller mixes both.
pub struct Writeback {
    /// The CRTC the monitor is on, copied from.
    from: crtc::Handle,
    crtc: crtc::Handle,
    connector: connector::Handle,
    crtc_props: Props,
    connector_props: Props,
    mode_blob: u64,
    size: (u32, u32),
    buffer: DumbBuffer,
    fb: framebuffer::Handle,
    /// Planes showing something on the writeback CRTC now.
    used: Vec<plane::Handle>,
    on: bool,
    /// Whether the cursor is in the picture.
    pub cursor: bool,
    /// What the last frame took.
    pub timing: Timing,
}

/// What reading a frame back took.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    /// Until the kernel had taken the frame.
    pub commit: Duration,
    /// Until the hardware had written it, after that.
    pub written: Duration,
    /// Copying it out of the buffer.
    pub read: Duration,
    pub planes: usize,
}

impl Writeback {
    /// Get ready to read back what CRTC `from` shows, in `mode`. The card must be in
    /// atomic mode.
    pub fn open(card: &Card, from: crtc::Handle, mode: Mode) -> Result<Writeback, String> {
        card.set_client_capability(drm::ClientCapability::WritebackConnectors, true)
            .map_err(|e| format!("no writeback connectors: {e}"))?;
        let made = Self::open_connector(card, from, mode);
        if made.is_err() {
            hide_connectors(card);
        }
        made
    }

    fn open_connector(card: &Card, from: crtc::Handle, mode: Mode) -> Result<Writeback, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let (connector, crtc) = res
            .connectors()
            .iter()
            .filter_map(|&c| card.get_connector(c, false).ok())
            .filter(|c| c.interface() == connector::Interface::Writeback)
            .find_map(|c| {
                let crtc = c
                    .encoders()
                    .iter()
                    .filter_map(|&e| card.get_encoder(e).ok())
                    .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
                    .find(|&x| x != from)?;
                Some((c.handle(), crtc))
            })
            .ok_or("the display has no writeback connector")?;
        let crtc_props = Props::of(card, crtc)?;
        if crtc_props.value("ACTIVE") != Some(0) {
            return Err("the writeback connector's CRTC is in use".into());
        }
        let connector_props = Props::of(card, connector)?;
        let formats = connector_props
            .value("WRITEBACK_PIXEL_FORMATS")
            .and_then(|blob| card.get_property_blob(blob).ok())
            .map(|b| b.as_chunks::<4>().0.iter().map(|f| u32::from_le_bytes(*f)).collect::<Vec<_>>())
            .unwrap_or_default();
        if !formats.contains(&(DrmFourcc::Xrgb8888 as u32)) {
            let names: Vec<_> = formats.iter().map(|&f| super::display::fourcc_name(f)).collect();
            return Err(format!("writeback doesn't write XR24, only {}", names.join(" ")));
        }
        let (w, h) = mode.size();
        let size = (u32::from(w), u32::from(h));
        let buffer = card
            .create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)
            .map_err(|e| format!("create writeback buffer: {e}"))?;
        let fb = match card.add_framebuffer(&buffer, 24, 32) {
            Ok(fb) => fb,
            Err(e) => {
                let _ = card.destroy_dumb_buffer(buffer);
                return Err(format!("add writeback framebuffer: {e}"));
            }
        };
        let mode_blob = match card.create_property_blob(&mode) {
            Ok(b) => u64::from(b),
            Err(e) => {
                let _ = card.destroy_framebuffer(fb);
                let _ = card.destroy_dumb_buffer(buffer);
                return Err(format!("mode blob: {e}"));
            }
        };
        Ok(Writeback {
            from,
            crtc,
            connector,
            crtc_props,
            connector_props,
            mode_blob,
            size,
            buffer,
            fb,
            used: Vec::new(),
            on: false,
            cursor: true,
            timing: Timing::default(),
        })
    }

    /// The monitor's picture now, once the hardware has written it: a refresh or two.
    pub fn frame(&mut self, card: &Card) -> Result<Image, String> {
        let started = Instant::now();
        let mut req = AtomicModeReq::new();
        let planes = self.copy_planes(card, &mut req)?;
        if !self.on {
            req.add_raw_property(self.crtc.into(), self.crtc_props.handle("MODE_ID")?, self.mode_blob);
            req.add_raw_property(self.crtc.into(), self.crtc_props.handle("ACTIVE")?, 1);
        }
        let mut fence: i32 = -1;
        let to = self.connector.into();
        let p = &self.connector_props;
        req.add_raw_property(to, p.handle("CRTC_ID")?, u64::from(u32::from(self.crtc)));
        req.add_raw_property(to, p.handle("WRITEBACK_FB_ID")?, u64::from(u32::from(self.fb)));
        // The kernel writes the fence's descriptor here while it takes the commit.
        req.add_raw_property(to, p.handle("WRITEBACK_OUT_FENCE_PTR")?, &raw mut fence as u64);
        let flags = if self.on { AtomicCommitFlags::empty() } else { AtomicCommitFlags::ALLOW_MODESET };
        card.atomic_commit(flags, req)
            .map_err(|e| format!("show {} planes on the writeback connector: {e}", planes.len()))?;
        self.on = true;
        self.timing = Timing { commit: started.elapsed(), planes: planes.len(), ..Timing::default() };
        self.used = planes;

        let started = Instant::now();
        if fence < 0 {
            return Err("writeback gave no fence".into());
        }
        // SAFETY: the commit succeeded, so the kernel made this descriptor for us.
        let fence = unsafe { OwnedFd::from_raw_fd(fence) };
        let mut poll = libc::pollfd { fd: fence.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let n = unsafe { libc::poll(&mut poll, 1, TIMEOUT.as_millis() as i32) };
        if n != 1 || poll.revents & libc::POLLIN == 0 {
            return Err(format!("the hardware wrote nothing in {} ms", TIMEOUT.as_millis()));
        }
        self.timing.written = started.elapsed();

        let started = Instant::now();
        let image = self.read(card)?;
        self.timing.read = started.elapsed();
        Ok(image)
    }

    /// Put the monitor's planes on the writeback CRTC too, in `req`. Returns the
    /// planes used; ones used last time and not now are taken off.
    fn copy_planes(&self, card: &Card, req: &mut AtomicModeReq) -> Result<Vec<plane::Handle>, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let mut showing = Vec::new();
        let mut free = Vec::new();
        for handle in card.plane_handles().map_err(|e| format!("list planes: {e}"))? {
            let info = card.get_plane(handle).map_err(|e| format!("get plane: {e}"))?;
            let props = Props::of(card, handle)?;
            if info.crtc() == Some(self.from) && info.framebuffer().is_some() {
                if self.cursor || !props.is("type", "Cursor") {
                    showing.push((handle, props));
                }
            } else if (info.crtc().is_none() || self.used.contains(&handle))
                && res.filter_crtcs(info.possible_crtcs()).contains(&self.crtc)
            {
                free.push((handle, props));
            }
        }
        // In the order they're stacked: by zpos, and by number where that's the same.
        // The planes here are taken in number order, so both rules carry over.
        showing.sort_by_key(|(h, p)| (p.value("zpos").unwrap_or(0), u32::from(*h)));
        free.sort_by_key(|(h, _)| u32::from(*h));
        let mut used = Vec::new();
        for (_, from) in &showing {
            let primary = from.is("type", "Primary");
            let at = free
                .iter()
                .position(|(_, p)| p.is("type", "Primary") == primary)
                .ok_or("the writeback connector has too few planes")?;
            let (to, props) = free.remove(at);
            req.add_raw_property(to.into(), props.handle("CRTC_ID")?, u64::from(u32::from(self.crtc)));
            for (name, value) in from.settable().filter(|(name, _)| !OWN.contains(name)) {
                if let Ok(p) = props.handle(name) {
                    req.add_raw_property(to.into(), p, value);
                }
            }
            used.push(to);
        }
        for (old, props) in free.iter().filter(|(h, _)| self.used.contains(h)) {
            take_off(req, *old, props)?;
        }
        Ok(used)
    }

    fn read(&mut self, card: &Card) -> Result<Image, String> {
        let (w, h) = self.size;
        let pitch = self.buffer.pitch() as usize;
        let map = card.map_dumb_buffer(&mut self.buffer).map_err(|e| format!("map writeback buffer: {e}"))?;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let row = w as usize * 4;
        for (to, from) in pixels.chunks_exact_mut(row).zip(map.as_ref().chunks(pitch)) {
            // The whole row at once: the buffer isn't cached, so reading bytes of it
            // one by one is slow.
            to.copy_from_slice(&from[..row]);
            for px in to.as_chunks_mut::<4>().0 {
                *px = [px[2], px[1], px[0], 255];
            }
        }
        Ok(Image { width: w, height: h, pixels })
    }

    /// Turn the writeback connector off again.
    pub fn close(self, card: &Card) {
        if self.on
            && let Err(e) = self.turn_off(card)
        {
            log::warn!("kms: turning writeback off: {e}");
        }
        let _ = card.destroy_property_blob(self.mode_blob);
        let _ = card.destroy_framebuffer(self.fb);
        let _ = card.destroy_dumb_buffer(self.buffer);
        hide_connectors(card);
    }

    fn turn_off(&self, card: &Card) -> Result<(), String> {
        let mut req = AtomicModeReq::new();
        for &p in &self.used {
            take_off(&mut req, p, &Props::of(card, p)?)?;
        }
        req.add_raw_property(self.connector.into(), self.connector_props.handle("CRTC_ID")?, 0);
        req.add_raw_property(self.crtc.into(), self.crtc_props.handle("ACTIVE")?, 0);
        req.add_raw_property(self.crtc.into(), self.crtc_props.handle("MODE_ID")?, 0);
        card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req).map_err(|e| e.to_string())
    }
}

/// Leave writeback connectors out of the card's list again, for code that looks for
/// a monitor there.
fn hide_connectors(card: &Card) {
    let _ = card.set_client_capability(drm::ClientCapability::WritebackConnectors, false);
}

fn take_off(req: &mut AtomicModeReq, plane: plane::Handle, props: &Props) -> Result<(), String> {
    let set = |name: &str| -> Result<property::Handle, String> { props.handle(name) };
    req.add_raw_property(plane.into(), set("FB_ID")?, 0);
    req.add_raw_property(plane.into(), set("CRTC_ID")?, 0);
    Ok(())
}
