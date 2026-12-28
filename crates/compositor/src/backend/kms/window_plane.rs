//! A window on an overlay plane (#167, `--overlay-windows on`): the window being
//! dragged, or one fading and scaling as it opens or closes, drawn once into a
//! buffer the display scans out, and moved, scaled and faded by the plane's position,
//! size and `alpha`. Moving a 1280x800 window so cost ~0.1 ms of CPU a frame and no GPU on
//! a Pi 4, against 17 to 24 ms of GPU to composite it (docs/pi4-gpu-measurements.md,
//! B4).
//!
//! [`crate::overlay::take_window`] picks the window and takes it out of the frame;
//! this draws it ([`WindowPlane::prepare`]), asks the driver whether it takes the
//! plane so placed (a test commit, [`WindowPlane::fits`]), and adds the plane's
//! state to the frame's commit. A window it can't take is put back and drawn on the
//! GPU, as without planes.
//!
//! The buffer is premultiplied ARGB8888, which the renderer's output over a
//! transparent clear is, and the plane blends it premultiplied. Two buffers, so a
//! window whose content changes while on the plane is drawn into the one not on
//! screen. Where frames leave the display a fence rather than wait for the GPU
//! ([`crate::frame_fence`]), so does the window: the commit that first shows a buffer
//! carries the fence of what was drawn into it ([`Drawing`]).
//!
//! The plane is the overlay with the highest `zpos` that takes ARGB with
//! alpha and isn't the video plane: above video, under the cursor.

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};

use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::atomic::AtomicModeReq;
use drm::control::dumbbuffer::DumbBuffer;
use drm::control::{AtomicCommitFlags, Device as ControlDevice, crtc, framebuffer, plane, property};

use super::display::Card;
use super::plane::{IN_FENCE, Props, add_fence, take_off};
use crate::headless::Offscreen;
use crate::overlay::Lifted;
use crate::scene::{DrawList, Layer, Rgba};

/// Buffers grow in steps of this many pixels a side, so a window a little bigger
/// than the last one keeps its buffer (making one can stall for tens of ms).
const STEP: u32 = 64;

/// The plane's properties.
struct WindowProps {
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
    /// `alpha`, whose opaque value is 0xffff.
    alpha: property::Handle,
    /// `pixel blend mode` and its `Pre-multiplied` value.
    blend: (property::Handle, u64),
    /// `IN_FENCE_FD`, if it has one.
    fence: Option<property::Handle>,
}

/// How far the GPU is with what was drawn into a buffer.
#[derive(Default)]
enum Drawing {
    /// Finished, or a commit showing it has its fence. A later commit comes after that
    /// one's flip, so after the fence too.
    #[default]
    Done,
    /// Submitted, its fence still to be taken ([`WindowPlane::take_fence`]).
    Submitted,
    /// Until this is signalled. Kept until a commit that shows the buffer succeeds: a
    /// commit's fence is for that commit alone.
    Until(OwnedFd),
}

/// A buffer the plane shows: a dumb buffer, its framebuffer, and the same memory
/// as a texture the GPU draws into.
pub(super) struct PlaneBuffer {
    pub(super) buffer: DumbBuffer,
    pub(super) fb: framebuffer::Handle,
    pub(super) view: wgpu::TextureView,
    _texture: wgpu::Texture,
    pub(super) size: (u32, u32),
    /// What's drawn in it, and at what scale.
    drawn: Option<(Vec<Layer>, f32)>,
}

/// What the plane shows, in the mode's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowShow {
    fb: framebuffer::Handle,
    /// The buffer's drawn part, from its corner.
    src: (u32, u32),
    /// Where on screen, which may be partly off it.
    dest: (i32, i32, u32, u32),
    /// 0 (clear) to 0xffff (opaque).
    alpha: u16,
}

impl WindowShow {
    /// As the display controller sees it, for what it costs ([`crate::plane_load`]).
    pub fn cost(&self) -> crate::plane_load::Shown {
        crate::plane_load::Shown::rgb(self.src, (self.dest.2, self.dest.3))
    }
}

/// A test commit's answer is the same for the same sizes and place.
type Shape = ((u32, u32), (i32, i32, u32, u32));

pub struct WindowPlane {
    plane: plane::Handle,
    crtc: crtc::Handle,
    props: WindowProps,
    buffers: [Option<PlaneBuffer>; 2],
    /// Of each buffer.
    drawing: [Drawing; 2],
    /// The buffer the latest commit put on the plane, if it put one.
    showing: Option<usize>,
    /// The buffer a window about to open was just drawn into, to show next.
    ahead: Option<usize>,
    committed: Option<WindowShow>,
    /// The last commit took it off or left it so, and it can stay out of the next ([`take_off`]).
    off: bool,
    tested: HashMap<Shape, bool>,
}

/// How big `lifted` is drawn at `scale`, in pixels.
fn size_of(lifted: &Lifted, scale: f32) -> (u32, u32) {
    let px = |v: f32| (v * scale).round().max(1.0) as u32;
    (px(lifted.bounds.w), px(lifted.bounds.h))
}

impl PlaneBuffer {
    pub(super) fn bytes(&self) -> u64 {
        super::display::dumb_bytes(&self.buffer)
    }
}

impl WindowPlane {
    pub fn buffer_bytes(&self) -> u64 {
        self.buffers.iter().flatten().map(PlaneBuffer::bytes).sum()
    }

    /// The overlay plane `crtc` can use with the highest `zpos` that takes
    /// ARGB8888, `alpha` and premultiplied blending, other than `not` (video's).
    pub fn find(
        card: &Card,
        crtc: crtc::Handle,
        planes: &[plane::Handle],
        not: Option<plane::Handle>,
    ) -> Result<Option<WindowPlane>, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let mut best: Option<(u64, plane::Handle, WindowProps)> = None;
        for &plane in planes {
            if Some(plane) == not {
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
            let (Ok(alpha), Some(blend)) =
                (p.handle("alpha"), p.choice("pixel blend mode", "Pre-multiplied"))
            else {
                continue;
            };
            let zpos = p.value("zpos").unwrap_or(0);
            if best.as_ref().is_some_and(|(z, ..)| *z >= zpos) {
                continue;
            }
            let props = WindowProps {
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
                alpha,
                blend,
                fence: p.handle(IN_FENCE).ok(),
            };
            best = Some((zpos, plane, props));
        }
        Ok(best.map(|(zpos, plane, props)| {
            log::info!("kms: windows can go on overlay plane {} (zpos {zpos})", u32::from(plane));
            WindowPlane {
                plane,
                crtc,
                props,
                buffers: [None, None],
                drawing: Default::default(),
                showing: None,
                ahead: None,
                committed: None,
                off: false,
                tested: HashMap::new(),
            }
        }))
    }

    /// Draw `lifted` into a buffer (unless the one on the plane holds it already),
    /// and say how the plane shows it: `scale` frame pixels to a logical one, frames
    /// `mode` times smaller than the display's mode. Drawing into a buffer replaced
    /// by a commit whose flip hasn't happened yet would show on screen: the caller
    /// waits for pending flips when `needs_draw` says so. The GPU may still be drawing
    /// it: [`WindowPlane::take_fence`] comes before the commit.
    pub fn prepare(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        lifted: &Lifted,
        scale: f32,
        mode: (f64, f64),
    ) -> Result<WindowShow, String> {
        self.prepare_with(card, target, lifted, scale, mode, true)
    }

    fn prepare_with(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        lifted: &Lifted,
        scale: f32,
        mode: (f64, f64),
        fence: bool,
    ) -> Result<WindowShow, String> {
        let px = |v: f32| (v * scale).round();
        let size = size_of(lifted, scale);
        let held = self.holding(lifted, scale, size);
        self.ahead = None;
        let index = match held {
            Some(i) => i,
            None => {
                let i = self.showing.map_or(0, |s| 1 - s);
                self.draw_into(i, card, target, lifted, scale, fence)?;
                i
            }
        };
        let b = self.buffers[index].as_ref().expect("drawn");
        let (x0, y0) = (f64::from(px(lifted.dest.x)) * mode.0, f64::from(px(lifted.dest.y)) * mode.1);
        let x1 = f64::from(px(lifted.dest.x + lifted.dest.w)) * mode.0;
        let y1 = f64::from(px(lifted.dest.y + lifted.dest.h)) * mode.1;
        let (x0, y0, x1, y1) = (x0.round(), y0.round(), x1.round(), y1.round());
        Ok(WindowShow {
            fb: b.fb,
            src: size,
            dest: (x0 as i32, y0 as i32, (x1 - x0).max(1.0) as u32, (y1 - y0).max(1.0) as u32),
            alpha: (lifted.opacity.clamp(0.0, 1.0) * 65535.0).round() as u16,
        })
    }

    /// [`WindowPlane::prepare`] for a window still invisible, to show from the next
    /// frame on: its buffer is kept for that. One with a surface's frame in it is
    /// waited for: that frame goes back to its service once the flips queued by then are
    /// done, and none of them is this window's.
    pub fn prepare_ahead(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        lifted: &Lifted,
        scale: f32,
        mode: (f64, f64),
    ) -> Result<WindowShow, String> {
        let show = self.prepare_with(card, target, lifted, scale, mode, !lifted.shows_surface())?;
        self.ahead = self.index_of(&show);
        Ok(show)
    }

    fn index_of(&self, show: &WindowShow) -> Option<usize> {
        self.buffers.iter().position(|b| b.as_ref().is_some_and(|b| b.fb == show.fb))
    }

    /// Draw the next window again though nothing in it changed: how it's drawn did.
    pub fn forget(&mut self) {
        for b in self.buffers.iter_mut().flatten() {
            b.drawn = None;
        }
    }

    /// Whether [`WindowPlane::prepare`] would draw: no buffer holds `lifted` yet.
    pub fn needs_draw(&self, lifted: &Lifted, scale: f32) -> bool {
        self.holding(lifted, scale, size_of(lifted, scale)).is_none()
    }

    /// The buffer on the plane, or the one drawn ahead, if it holds `lifted` drawn at
    /// `scale`, `size` big.
    fn holding(&self, lifted: &Lifted, scale: f32, size: (u32, u32)) -> Option<usize> {
        [self.showing, self.ahead].into_iter().flatten().find(|&i| {
            self.buffers[i].as_ref().is_some_and(|b| {
                let same =
                    b.drawn.as_ref().is_some_and(|(layers, s)| *s == scale && *layers == lifted.layers);
                same && b.size.0 >= size.0 && b.size.1 >= size.1
            })
        })
    }

    fn draw_into(
        &mut self,
        i: usize,
        card: &Card,
        target: &mut Offscreen,
        lifted: &Lifted,
        scale: f32,
        fence: bool,
    ) -> Result<(), String> {
        let size = size_of(lifted, scale);
        // The other buffer's fence, before this drawing's takes its place.
        self.take_fence(target)?;
        let fits = self.buffers[i].as_ref().is_some_and(|b| b.size.0 >= size.0 && b.size.1 >= size.1);
        if !fits {
            if let Some(old) = self.buffers[i].take() {
                free(card, old);
            }
            let grown = (size.0.next_multiple_of(STEP), size.1.next_multiple_of(STEP));
            self.buffers[i] = Some(make(card, target, grown)?);
        }
        let b = self.buffers[i].as_mut().expect("made");
        let list = DrawList { layers: lifted.layers.clone(), ..DrawList::default() };
        b.drawn = None;
        let fence = fence && self.props.fence.is_some();
        let fenced = target.render_aside(&b.view, b.size, &list, scale, Rgba::TRANSPARENT, fence)?;
        b.drawn = Some((lifted.layers.clone(), scale));
        self.drawing[i] = if fenced { Drawing::Submitted } else { Drawing::Done };
        Ok(())
    }

    /// Take the fence of the buffer drawn last, if it has one not taken yet: before a
    /// commit shows it, and after the frame is submitted, as this may wait for the GPU
    /// to wake ([`Offscreen::take_aside_fence`]).
    pub fn take_fence(&mut self, target: &mut Offscreen) -> Result<(), String> {
        for d in &mut self.drawing {
            if matches!(d, Drawing::Submitted) {
                *d = target.take_aside_fence()?.map_or(Drawing::Done, Drawing::Until);
            }
        }
        Ok(())
    }

    /// Have `req`, which puts `show` on the plane, wait until the GPU has drawn it.
    pub fn fence(&self, req: &mut AtomicModeReq, show: Option<&WindowShow>) {
        let Some(i) = show.and_then(|s| self.index_of(s)) else { return };
        debug_assert!(!matches!(self.drawing[i], Drawing::Submitted), "its fence wasn't taken");
        if let Drawing::Until(f) = &self.drawing[i] {
            add_fence(req, self.plane, self.props.fence, Some(f.as_fd()));
        }
    }

    /// Wait for the GPU to finish what it was given a fence for: no commit took it.
    pub fn wait_drawn(&mut self) -> Result<(), String> {
        for d in &mut self.drawing {
            if let Drawing::Until(f) = d {
                crate::gpu_work::gpu_wait(|| crate::frame_fence::wait(f))?;
                *d = Drawing::Done;
            }
        }
        Ok(())
    }

    /// Whether the driver takes `show` on the plane: asked with a test commit, once
    /// for each size and place.
    pub fn fits(&mut self, card: &Card, show: &WindowShow) -> bool {
        let shape = (show.src, show.dest);
        if let Some(&ok) = self.tested.get(&shape) {
            return ok;
        }
        let mut req = AtomicModeReq::new();
        self.add(&mut req, Some(show));
        let ok = match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, req) {
            Ok(()) => true,
            Err(e) => {
                log::info!("kms: the window plane can't show {:?} at {:?}: {e}", show.src, show.dest);
                false
            }
        };
        if self.tested.len() > 256 {
            self.tested.clear();
        }
        self.tested.insert(shape, ok);
        ok
    }

    /// Say that `show` doesn't fit after all (a real commit with it failed).
    pub fn refuse(&mut self, show: &WindowShow) {
        self.tested.insert((show.src, show.dest), false);
    }

    /// The plane.
    pub fn plane(&self) -> plane::Handle {
        self.plane
    }

    /// Whether the latest commit had anything on the plane.
    pub fn is_on(&self) -> bool {
        self.committed.is_some()
    }

    /// Whether showing `show` (or nothing) changes what the plane shows.
    pub fn changes(&self, show: Option<&WindowShow>) -> bool {
        self.committed.as_ref() != show
    }

    /// Add putting `show` on the plane (or taking what's there off) to `req`.
    pub fn add(&self, req: &mut AtomicModeReq, show: Option<&WindowShow>) {
        let v = &self.props;
        let id = self.plane.into();
        let Some(s) = show else {
            take_off(req, self.plane, (v.fb, v.crtc), self.off);
            return;
        };
        req.add_raw_property(id, v.fb, u64::from(u32::from(s.fb)));
        req.add_raw_property(id, v.crtc, u64::from(u32::from(self.crtc)));
        // CRTC_X and _Y are signed: a window partly off the left or top.
        req.add_raw_property(id, v.crtc_x, i64::from(s.dest.0) as u64);
        req.add_raw_property(id, v.crtc_y, i64::from(s.dest.1) as u64);
        req.add_raw_property(id, v.crtc_w, u64::from(s.dest.2));
        req.add_raw_property(id, v.crtc_h, u64::from(s.dest.3));
        // The source is in 16.16 fixed point.
        req.add_raw_property(id, v.src_x, 0);
        req.add_raw_property(id, v.src_y, 0);
        req.add_raw_property(id, v.src_w, u64::from(s.src.0) << 16);
        req.add_raw_property(id, v.src_h, u64::from(s.src.1) << 16);
        req.add_raw_property(id, v.alpha, u64::from(s.alpha));
        req.add_raw_property(id, v.blend.0, v.blend.1);
    }

    /// A commit with `show` (or nothing) on the plane succeeded.
    pub fn committed(&mut self, show: Option<&WindowShow>) {
        self.committed = show.copied();
        self.off = show.is_none();
        self.showing = show.and_then(|s| self.index_of(s));
        if let Some(i) = self.showing {
            self.drawing[i] = Drawing::Done;
        }
    }

    /// Let go of the buffers (the display is closing).
    pub fn close(&mut self, card: &Card) {
        for b in self.buffers.iter_mut().filter_map(Option::take) {
            free(card, b);
        }
    }
}

/// A `size` buffer: a dumb buffer, its framebuffer, and the GPU's view of it.
/// An ARGB8888 buffer of `size` for a plane, with its framebuffer, imported into
/// `target` to draw into.
pub(super) fn make(card: &Card, target: &Offscreen, size: (u32, u32)) -> Result<PlaneBuffer, String> {
    crate::gpu_work::plane_buffer(|| make_uncounted(card, target, size))
}

fn make_uncounted(card: &Card, target: &Offscreen, size: (u32, u32)) -> Result<PlaneBuffer, String> {
    let buffer = card
        .create_dumb_buffer(size, DrmFourcc::Argb8888, 32)
        .map_err(|e| format!("a {}x{} buffer for the window plane: {e}", size.0, size.1))?;
    let made = (|| {
        let fb = card.add_framebuffer(&buffer, 32, 32).map_err(|e| format!("a framebuffer: {e}"))?;
        let fd = match card.buffer_to_prime_fd(buffer.handle(), drm::CLOEXEC | drm::RDWR) {
            Ok(fd) => fd,
            Err(e) => {
                let _ = card.destroy_framebuffer(fb);
                return Err(format!("export the window plane's buffer: {e}"));
            }
        };
        match target.import_dmabuf_texture(
            fd,
            size.0,
            size.1,
            buffer.pitch(),
            0,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        ) {
            Ok(texture) => Ok((fb, texture)),
            Err(e) => {
                let _ = card.destroy_framebuffer(fb);
                Err(e)
            }
        }
    })();
    match made {
        Ok((fb, texture)) => {
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            Ok(PlaneBuffer { buffer, fb, view, _texture: texture, size, drawn: None })
        }
        Err(e) => {
            let _ = card.destroy_dumb_buffer(buffer);
            Err(e)
        }
    }
}

pub(super) fn free(card: &Card, b: PlaneBuffer) {
    let _ = card.destroy_framebuffer(b.fb);
    let _ = card.destroy_dumb_buffer(b.buffer);
}
