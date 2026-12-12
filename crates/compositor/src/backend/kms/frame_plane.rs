//! The desktop frame on an overlay plane, and the background on the primary plane
//! under it (#108, step 1: #714): the `display.background_plane` setting, or
//! `--background-plane on`.
//!
//! On vc4 the primary plane's `zpos` is fixed at 0, the bottom, so the background
//! goes there and the frame (windows, panels, menus) moves up to a full-screen
//! overlay, its scanout buffers read as premultiplied ARGB8888 through a second
//! framebuffer on the same memory. Above it the video plane and then the window
//! plane, as without it; the cursor stays on top.
//!
//! In this step the frame still draws its own, opaque, backdrop, so the background
//! buffer (filled once, black) never shows: the picture is the same, and what's
//! checked is that the commit, the planes' order and the formats work, and what two
//! full-screen planes cost. A commit the driver refuses turns it off, said once.

use drm::buffer::DrmFourcc;
use drm::control::atomic::AtomicModeReq;
use drm::control::dumbbuffer::DumbBuffer;
use drm::control::{Device as ControlDevice, crtc, framebuffer, plane, property};

use super::display::Card;
use super::plane::Props;

/// The frame plane's properties.
struct FrameProps {
    fb: property::Handle,
    crtc: property::Handle,
    crtc_x: property::Handle,
    crtc_y: property::Handle,
    crtc_w: property::Handle,
    crtc_h: property::Handle,
    src_x: property::Handle,
    src_y: property::Handle,
    src_w: property::Handle,
    src_h: property::Handle,
    zpos: property::Handle,
    /// `pixel blend mode`'s handle and its `Pre-multiplied` value.
    blend: (property::Handle, u64),
}

/// The zpos the frame plane takes: just above the primary.
const FRAME_ZPOS: u64 = 1;

pub struct FramePlane {
    plane: plane::Handle,
    crtc: crtc::Handle,
    props: FrameProps,
    /// The video plane, its `zpos` property and its own value: moved to just above
    /// the frame while the frame is on its plane, and back after.
    video: Option<(plane::Handle, property::Handle, u64)>,
    /// The background on the primary plane: its buffer and framebuffer, made the
    /// first time it's wanted.
    background: Option<(DumbBuffer, framebuffer::Handle)>,
    /// Each scanout buffer's ARGB8888 framebuffer, by index, made as they're shown.
    alpha_fbs: Vec<Option<framebuffer::Handle>>,
    /// Wanted on (the setting), and on in the latest commit.
    pub wanted: bool,
    pub committed: bool,
    /// A commit with it failed: off until the setting is turned off and on again.
    refused: bool,
    /// The first frame on the plane has had its alpha looked at.
    pub alpha_checked: bool,
}

impl FramePlane {
    /// The overlay plane `crtc` can use with the lowest `zpos` that takes ARGB8888,
    /// premultiplied blending and a `zpos` it can set, other than `not` (the video
    /// and window planes'). `video` is the video plane, moved over the frame.
    pub fn find(
        card: &Card,
        crtc: crtc::Handle,
        planes: &[plane::Handle],
        not: &[plane::Handle],
        video: Option<plane::Handle>,
    ) -> Result<Option<FramePlane>, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let mut best: Option<(u64, plane::Handle, FrameProps)> = None;
        for &plane in planes {
            if not.contains(&plane) {
                continue;
            }
            let info = card.get_plane(plane).map_err(|e| format!("get plane: {e}"))?;
            if !res.filter_crtcs(info.possible_crtcs()).contains(&crtc)
                || !info.formats().contains(&(DrmFourcc::Argb8888 as u32))
            {
                continue;
            }
            let p = Props::of(card, plane)?;
            if !p.is("type", "Overlay") {
                continue;
            }
            let (Ok(zpos), Some(blend)) = (p.handle("zpos"), p.choice("pixel blend mode", "Pre-multiplied"))
            else {
                continue;
            };
            let z = p.value("zpos").unwrap_or(u64::MAX);
            if best.as_ref().is_some_and(|(b, ..)| *b <= z) {
                continue;
            }
            let props = FrameProps {
                fb: p.handle("FB_ID")?,
                crtc: p.handle("CRTC_ID")?,
                crtc_x: p.handle("CRTC_X")?,
                crtc_y: p.handle("CRTC_Y")?,
                crtc_w: p.handle("CRTC_W")?,
                crtc_h: p.handle("CRTC_H")?,
                src_x: p.handle("SRC_X")?,
                src_y: p.handle("SRC_Y")?,
                src_w: p.handle("SRC_W")?,
                src_h: p.handle("SRC_H")?,
                zpos,
                blend,
            };
            best = Some((z, plane, props));
        }
        let video = match video {
            Some(v) => {
                let p = Props::of(card, v)?;
                p.handle("zpos").ok().map(|h| (v, h, p.value("zpos").unwrap_or(0)))
            }
            None => None,
        };
        Ok(best.map(|(z, plane, props)| {
            log::info!(
                "kms: the frame can go on overlay plane {} (zpos {z}), the background under it",
                u32::from(plane)
            );
            FramePlane {
                plane,
                crtc,
                props,
                video,
                background: None,
                alpha_fbs: Vec::new(),
                wanted: false,
                committed: false,
                refused: false,
                alpha_checked: false,
            }
        }))
    }

    /// Whether the next commit puts the frame on its plane.
    pub fn on(&self) -> bool {
        self.wanted && !self.refused
    }

    /// Follow the setting. Turning it off forgets a refusal, so it can be tried again.
    pub fn want(&mut self, on: bool) {
        if on != self.wanted {
            log::info!("kms: the background plane {}", if on { "wanted" } else { "off" });
            self.wanted = on;
            if !on {
                self.refused = false;
            }
        }
    }

    /// A commit with it failed: off from now on, until wanted again.
    pub fn refuse(&mut self, e: &str) {
        log::warn!("kms: a commit with the frame on its own plane failed ({e}); one plane, as before");
        self.refused = true;
    }

    /// The background's framebuffer, a black buffer of the mode's `size`, made the
    /// first time.
    pub fn background(&mut self, card: &Card, size: (u32, u32)) -> Result<framebuffer::Handle, String> {
        if let Some((_, fb)) = &self.background {
            return Ok(*fb);
        }
        let mut buffer = card
            .create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)
            .map_err(|e| format!("create background buffer: {e}"))?;
        // Dumb buffers start zeroed, but say so: black, opaque.
        if let Ok(mut map) = card.map_dumb_buffer(&mut buffer) {
            map.as_mut().fill(0);
        }
        match card.add_framebuffer(&buffer, 24, 32) {
            Ok(fb) => {
                self.background = Some((buffer, fb));
                Ok(fb)
            }
            Err(e) => {
                let _ = card.destroy_dumb_buffer(buffer);
                Err(format!("add background framebuffer: {e}"))
            }
        }
    }

    /// Scanout buffer `index`'s ARGB8888 framebuffer, made from `buffer` (its frame
    /// `size`) the first time.
    pub fn alpha_fb(
        &mut self,
        card: &Card,
        index: usize,
        buffer: &impl drm::buffer::Buffer,
    ) -> Result<framebuffer::Handle, String> {
        if self.alpha_fbs.len() <= index {
            self.alpha_fbs.resize(index + 1, None);
        }
        if let Some(fb) = self.alpha_fbs[index] {
            return Ok(fb);
        }
        // Legacy ADDFB with depth 32 is ARGB8888.
        let fb = card.add_framebuffer(buffer, 32, 32).map_err(|e| format!("add ARGB framebuffer: {e}"))?;
        self.alpha_fbs[index] = Some(fb);
        Ok(fb)
    }

    /// Add the frame plane's state to `req`: showing `fb` (a frame of `frame` pixels)
    /// over the whole `mode`, or nothing. The video plane moves over it, and back.
    pub fn add(
        &self,
        req: &mut AtomicModeReq,
        fb: Option<framebuffer::Handle>,
        frame: (u32, u32),
        mode: (u32, u32),
    ) {
        let v = &self.props;
        let id = self.plane.into();
        let Some(fb) = fb else {
            req.add_raw_property(id, v.fb, 0);
            req.add_raw_property(id, v.crtc, 0);
            if let Some((plane, zpos, own)) = self.video {
                req.add_raw_property(plane.into(), zpos, own);
            }
            return;
        };
        req.add_raw_property(id, v.fb, u64::from(u32::from(fb)));
        req.add_raw_property(id, v.crtc, u64::from(u32::from(self.crtc)));
        req.add_raw_property(id, v.crtc_x, 0);
        req.add_raw_property(id, v.crtc_y, 0);
        req.add_raw_property(id, v.crtc_w, u64::from(mode.0));
        req.add_raw_property(id, v.crtc_h, u64::from(mode.1));
        // The source is in 16.16 fixed point.
        req.add_raw_property(id, v.src_x, 0);
        req.add_raw_property(id, v.src_y, 0);
        req.add_raw_property(id, v.src_w, u64::from(frame.0) << 16);
        req.add_raw_property(id, v.src_h, u64::from(frame.1) << 16);
        req.add_raw_property(id, v.zpos, FRAME_ZPOS);
        req.add_raw_property(id, v.blend.0, v.blend.1);
        if let Some((plane, zpos, own)) = self.video {
            req.add_raw_property(plane.into(), zpos, own.max(FRAME_ZPOS + 1));
        }
    }

    /// Let go of the background buffer and the ARGB framebuffers (the display is
    /// closing; the plane is off screen).
    pub fn close(&mut self, card: &Card) {
        for fb in self.alpha_fbs.drain(..).flatten() {
            let _ = card.destroy_framebuffer(fb);
        }
        if let Some((buffer, fb)) = self.background.take() {
            let _ = card.destroy_framebuffer(fb);
            let _ = card.destroy_dumb_buffer(buffer);
        }
    }
}
