//! Atomic commits, and the overlay plane video goes on (#229).
//!
//! The first frame sets the mode the legacy way ([`super::display::Display::flip`]);
//! after that every frame is one atomic commit, non-blocking, with a page-flip
//! event: the primary plane's new buffer, plus the video plane's state whenever it
//! changes. So a video frame and the desktop frame drawn with it reach the screen
//! at the same vblank, and a video covered this frame leaves the plane in the same
//! commit that draws it on the GPU. Spike L found legacy SETPLANE blocking for up to
//! 10.5 ms, which would make 60 fps video late.
//!
//! A video frame on the plane is the decoder's own buffer, imported into DRM once
//! per buffer ([`VideoPlane::import`]) and kept while the surface keeps it. A frame an
//! app drew is copied into a buffer of the display's own ([`VideoPlane::copy`]).

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use drm::Device as _;
use drm::buffer::{Buffer as _, DrmFourcc, DrmModifier, Handle as GemHandle, PlanarBuffer};
use drm::control::atomic::AtomicModeReq;
use drm::control::dumbbuffer::DumbBuffer;
use drm::control::{
    AtomicCommitFlags, Device as ControlDevice, FbCmd2Flags, crtc, framebuffer, plane, property,
};
use protocol::surface::{COLUMN, DRM_FORMAT_NV12, DRM_FORMAT_P030, Matrix, columns_modifier};

use super::display::Card;
use crate::image::Image;
use crate::overlay::{Frame, Placement};
use crate::surface::{Columns, SharedBuffer, SharedFormat};

/// A DRM object's properties by name, with their values now.
pub(super) struct Props(HashMap<String, (property::Info, u64)>);

impl Props {
    pub(super) fn of<H: drm::control::ResourceHandle>(card: &Card, handle: H) -> Result<Props, String> {
        let values = card.get_properties(handle).map_err(|e| format!("properties: {e}"))?;
        let mut props = HashMap::new();
        for (&p, &raw) in &values {
            if let Ok(info) = card.get_property(p) {
                props.insert(info.name().to_string_lossy().into_owned(), (info, raw));
            }
        }
        Ok(Props(props))
    }

    pub(super) fn handle(&self, name: &str) -> Result<property::Handle, String> {
        self.0.get(name).map(|(info, _)| info.handle()).ok_or_else(|| format!("no {name} property"))
    }

    /// An enum property's handle and the value of its choice `choice`, if it has both.
    /// Whether enum property `name` is set to its choice `choice` now.
    pub(super) fn is(&self, name: &str, choice: &str) -> bool {
        self.choice(name, choice)
            .is_some_and(|(_, value)| self.0.get(name).is_some_and(|(_, now)| *now == value))
    }

    /// The properties a commit may set, with their values now.
    pub(super) fn settable(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().filter(|(_, (info, _))| info.mutable()).map(|(name, (_, now))| (name.as_str(), *now))
    }

    /// Property `name`'s value now, if it has one.
    pub(super) fn value(&self, name: &str) -> Option<u64> {
        self.0.get(name).map(|(_, now)| *now)
    }

    pub(super) fn choice(&self, name: &str, choice: &str) -> Option<(property::Handle, u64)> {
        let (info, _) = self.0.get(name)?;
        let property::ValueType::Enum(values) = info.value_type() else { return None };
        let (_, choices) = values.values();
        let c = choices.iter().find(|c| c.name().to_bytes() == choice.as_bytes())?;
        Some((info.handle(), c.value()))
    }
}

/// The card in atomic mode: the CRTC's primary plane, and the plane video goes on.
pub struct Atomic {
    primary: plane::Handle,
    primary_fb: property::Handle,
    /// Its `CRTC_ID`, and the CRTC it shows on.
    primary_crtc: (property::Handle, crtc::Handle),
    /// The primary plane's source and destination properties, where it has them:
    /// to show a background smaller than the screen, scaled up (#716).
    primary_size: Option<SizeProps>,
    /// The primary plane's `IN_FENCE_FD`, if it has one.
    primary_fence: Option<property::Handle>,
    /// `None` where no overlay plane on this display reads NV12.
    pub video: Option<VideoPlane>,
    /// The plane a window goes on (`--overlay-windows on`), where there's one.
    pub window: Option<super::window_plane::WindowPlane>,
    /// The plane the frame goes on over the background (`display.background_plane`).
    pub frame: Option<super::frame_plane::FramePlane>,
    /// The plane a big canvas goes on (#97).
    pub canvas: Option<super::canvas_plane::CanvasPlane>,
}

impl Atomic {
    /// Switch `card` to atomic commits, once `crtc` shows `showing` on its primary
    /// plane. An error means the driver can't (QEMU's virtio-gpu, with atomic off):
    /// frames then page-flip the legacy way, and video is drawn on the GPU.
    pub fn start(card: &Card, crtc: crtc::Handle, showing: framebuffer::Handle) -> Result<Atomic, String> {
        card.set_client_capability(drm::ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("universal planes: {e}"))?;
        card.set_client_capability(drm::ClientCapability::Atomic, true)
            .map_err(|e| format!("atomic: {e}"))?;
        let planes = card.plane_handles().map_err(|e| format!("list planes: {e}"))?;
        let primary = planes
            .iter()
            .copied()
            .find(|&p| card.get_plane(p).is_ok_and(|info| info.framebuffer() == Some(showing)))
            .ok_or("no plane is showing the display's buffer")?;
        let primary_props = Props::of(card, primary)?;
        let primary_fb = primary_props.handle("FB_ID")?;
        let primary_crtc = (primary_props.handle("CRTC_ID")?, crtc);
        let primary_size = SizeProps::of(&primary_props).ok();
        let primary_fence = primary_props.handle(IN_FENCE).ok();
        let video = match VideoPlane::find(card, crtc, &planes) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("kms: no video plane ({e}); video is drawn on the GPU");
                None
            }
        };
        let not = video.as_ref().map(|v| v.plane);
        let window = super::window_plane::WindowPlane::find(card, crtc, &planes, not).unwrap_or_else(|e| {
            log::warn!("kms: no window plane ({e})");
            None
        });
        let taken: Vec<plane::Handle> =
            [not, window.as_ref().map(|w| w.plane())].into_iter().flatten().collect();
        let frame =
            super::frame_plane::FramePlane::find(card, crtc, &planes, &taken, not).unwrap_or_else(|e| {
                log::warn!("kms: no plane for the frame ({e})");
                None
            });
        let taken: Vec<plane::Handle> = taken.into_iter().chain(frame.as_ref().map(|f| f.plane())).collect();
        let canvas =
            super::canvas_plane::CanvasPlane::find(card, crtc, &planes, &taken).unwrap_or_else(|e| {
                log::warn!("kms: no canvas plane ({e})");
                None
            });
        Ok(Atomic {
            primary,
            primary_fb,
            primary_crtc,
            primary_size,
            primary_fence,
            video,
            window,
            frame,
            canvas,
        })
    }

    /// The bytes of the planes' own buffers: the window's, the background's and the
    /// canvas's. Video's belong to the service that decodes it.
    pub fn buffer_bytes(&self) -> u64 {
        self.window.as_ref().map_or(0, |w| w.buffer_bytes())
            + self.frame.as_ref().map_or(0, |f| f.buffer_bytes())
            + self.canvas.as_ref().map_or(0, |c| c.buffer_bytes())
    }

    /// The aliases kept of the canvas plane's buffers.
    pub fn canvas_aliases(&self) -> Option<&super::aliases::Aliases> {
        self.canvas.as_ref().and_then(|c| c.aliases())
    }

    /// Take the desktop off the screen in `req`: the primary plane, and the frame's own.
    pub fn no_desktop(&self, req: &mut AtomicModeReq, frame: (u32, u32), mode: (u32, u32)) {
        self.primary_plane().off(req);
        if let Some(f) = self.frame.as_ref().filter(|f| f.is_committed()) {
            f.add(req, None, frame, mode);
        }
    }

    /// The primary plane, to show a buffer on while another field is borrowed.
    pub fn primary_plane(&self) -> PrimaryPlane {
        PrimaryPlane {
            plane: self.primary,
            fb: self.primary_fb,
            crtc: self.primary_crtc,
            size: self.primary_size,
            fence: self.primary_fence,
        }
    }

    /// Whether a commit can be told to wait for a frame's fence, on whichever plane
    /// the frame goes.
    pub fn takes_fences(&self) -> bool {
        self.primary_fence.is_some() && self.frame.as_ref().is_none_or(|f| f.takes_fences())
    }
}

/// A plane's source and destination rectangles' properties.
#[derive(Clone, Copy)]
pub struct SizeProps {
    src: [property::Handle; 4],
    crtc: [property::Handle; 4],
}

impl SizeProps {
    fn of(p: &Props) -> Result<SizeProps, String> {
        Ok(SizeProps {
            src: [p.handle("SRC_X")?, p.handle("SRC_Y")?, p.handle("SRC_W")?, p.handle("SRC_H")?],
            crtc: [p.handle("CRTC_X")?, p.handle("CRTC_Y")?, p.handle("CRTC_W")?, p.handle("CRTC_H")?],
        })
    }
}

/// The property of a plane that takes a sync file: the commit waits for it before it
/// shows the plane's buffer. It's for that one commit, and the file stays the caller's.
pub(super) const IN_FENCE: &str = "IN_FENCE_FD";

/// Have `req` wait for `fence` before showing what it puts on `plane`.
pub(super) fn add_fence(
    req: &mut AtomicModeReq,
    plane: plane::Handle,
    prop: Option<property::Handle>,
    fence: Option<BorrowedFd<'_>>,
) {
    if let (Some(prop), Some(fence)) = (prop, fence) {
        req.add_raw_property(plane.into(), prop, fence.as_raw_fd() as u64);
    }
}

/// The primary plane, its `FB_ID` and `CRTC_ID` properties (with the CRTC), and its size
/// and fence properties if it has them.
#[derive(Clone, Copy)]
pub struct PrimaryPlane {
    plane: plane::Handle,
    fb: property::Handle,
    crtc: (property::Handle, crtc::Handle),
    size: Option<SizeProps>,
    fence: Option<property::Handle>,
}

impl PrimaryPlane {
    /// Show `fb` on it, in `req`, also if it was off.
    pub fn show(self, req: &mut AtomicModeReq, fb: framebuffer::Handle) {
        req.add_raw_property(self.plane.into(), self.fb, u64::from(u32::from(fb)));
        req.add_raw_property(self.plane.into(), self.crtc.0, u64::from(u32::from(self.crtc.1)));
    }

    /// Show nothing on it, in `req`: black, where no other plane is.
    pub fn off(self, req: &mut AtomicModeReq) {
        req.add_raw_property(self.plane.into(), self.fb, 0);
        req.add_raw_property(self.plane.into(), self.crtc.0, 0);
    }

    /// Have `req` wait for `fence` before showing the buffer it puts on it.
    pub fn fence(self, req: &mut AtomicModeReq, fence: Option<BorrowedFd<'_>>) {
        add_fence(req, self.plane, self.fence, fence);
    }

    /// Whether it can show a buffer smaller than the screen, scaled up.
    pub fn scales(self) -> bool {
        self.size.is_some()
    }

    /// Show `fb`, `size` pixels, over the whole `mode`, in `req`: scaled up by the
    /// display if it's smaller. Without size properties, just `fb`.
    pub fn show_sized(
        self,
        req: &mut AtomicModeReq,
        fb: framebuffer::Handle,
        size: (u32, u32),
        mode: (u32, u32),
    ) {
        self.show(req, fb);
        let Some(p) = self.size else { return };
        let id = self.plane.into();
        // The source is in 16.16 fixed point.
        for (h, v) in p.src.into_iter().zip([0, 0, u64::from(size.0) << 16, u64::from(size.1) << 16]) {
            req.add_raw_property(id, h, v);
        }
        for (h, v) in p.crtc.into_iter().zip([0, 0, u64::from(mode.0), u64::from(mode.1)]) {
            req.add_raw_property(id, h, v);
        }
    }
}

/// The flags of a commit that flips: the call returns at once, and the page-flip
/// event says when it's on screen.
pub const FLIP: AtomicCommitFlags = AtomicCommitFlags::NONBLOCK.union(AtomicCommitFlags::PAGE_FLIP_EVENT);

/// How long [`flip`] keeps trying while the kernel is busy with the last commit.
const BUSY_LIMIT: Duration = Duration::from_millis(100);

/// Commit `req` as a flip, once the last one's event has come (callers wait for that
/// first, so a flip that's merely pending never gets here).
///
/// The kernel can still be busy with the last commit then (`EBUSY`). It tracks a plane
/// that was off and stayed off apart from the CRTC's flip, and calls that done only when
/// the driver has finished the commit: before the flip on vc4, but after its event on
/// i915. That's over in moments, so try again rather than fail the frame.
pub fn flip(card: &Card, req: &AtomicModeReq) -> std::io::Result<()> {
    let started = Instant::now();
    let mut tries = 0;
    let result = while_busy(BUSY_LIMIT, || {
        tries += 1;
        card.atomic_commit(FLIP, req.clone())
    });
    if tries > 1 {
        // Often enough to see, without a line a frame: the 1st, 2nd, 4th, 8th time...
        let times = BUSY_FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
        if times.is_power_of_two() || result.is_err() {
            let ms = started.elapsed().as_secs_f64() * 1e3;
            log::info!("kms: the kernel was busy with the last commit for {ms:.1} ms ({times} times so far)");
        }
    }
    result
}

/// How many flips the kernel was too busy for at first.
static BUSY_FLIPS: AtomicU64 = AtomicU64::new(0);

/// Call `commit` again for as long as it says `EBUSY`, for up to `limit`.
fn while_busy(limit: Duration, mut commit: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let started = Instant::now();
    loop {
        match commit() {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && started.elapsed() < limit => {
                std::thread::sleep(Duration::from_micros(200));
            }
            result => return result,
        }
    }
}

/// Show nothing on `plane`, in `req`: its `FB_ID` and `CRTC_ID` are `props`. Leaves a
/// plane that's `already` off out of the commit, which could find the kernel busy with
/// it ([`flip`]).
pub fn take_off(
    req: &mut AtomicModeReq,
    plane: plane::Handle,
    (fb, crtc): (property::Handle, property::Handle),
    already: bool,
) {
    if !already {
        req.add_raw_property(plane.into(), fb, 0);
        req.add_raw_property(plane.into(), crtc, 0);
    }
}

/// The video plane's properties.
struct VideoProps {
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
    /// `COLOR_ENCODING`'s handle and its BT.601 and BT.709 values, if it has them.
    encoding: Option<(property::Handle, u64, u64)>,
    /// `COLOR_RANGE`'s handle and its limited and full values, if it has them.
    range: Option<(property::Handle, u64, u64)>,
}

/// What the plane was last told to show, in the mode's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    buffer: u64,
    dest: (i32, i32, u32, u32),
    src: (u32, u32, u32, u32),
}

/// A surface buffer imported into DRM as a framebuffer.
struct Imported {
    buffer: Weak<SharedBuffer>,
    fb: framebuffer::Handle,
    gem: GemHandle,
}

/// A buffer of the display's own, for the frames apps draw.
struct Copied {
    /// The frame in it.
    frame: u64,
    buffer: DumbBuffer,
    fb: framebuffer::Handle,
}

impl Copied {
    fn new(card: &Card, size: (u32, u32)) -> Result<Copied, String> {
        let buffer = card
            .create_dumb_buffer(size, DrmFourcc::Xbgr8888, 32)
            .map_err(|e| format!("a {}x{} buffer for an app's frame: {e}", size.0, size.1))?;
        match card.add_planar_framebuffer(&Rgbx(&buffer), FbCmd2Flags::empty()) {
            Ok(fb) => Ok(Copied { frame: 0, buffer, fb }),
            Err(e) => {
                let _ = card.destroy_dumb_buffer(buffer);
                Err(format!("a framebuffer for an app's frame: {e}"))
            }
        }
    }

    fn write(&mut self, card: &Card, frame: u64, image: &Image) -> Result<(), String> {
        let (row, pitch) = (image.width as usize * 4, self.buffer.pitch() as usize);
        let mut map =
            card.map_dumb_buffer(&mut self.buffer).map_err(|e| format!("map an app's frame: {e}"))?;
        for (to, from) in map.as_mut().chunks_mut(pitch).zip(image.rgba.chunks_exact(row)) {
            to[..row].copy_from_slice(from);
        }
        self.frame = frame;
        Ok(())
    }

    fn free(self, card: &Card) {
        let _ = card.destroy_framebuffer(self.fb);
        let _ = card.destroy_dumb_buffer(self.buffer);
    }
}

/// What a test commit said about one way of placing a frame: the plane's scaler
/// has limits, which only the driver knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shape {
    /// An app's frame, not video.
    drawn: bool,
    /// In columns, and 10-bit; or neither.
    columns: Option<bool>,
    /// In Intel's tiles.
    tiled: bool,
    /// 10-bit, and not in columns.
    ten: bool,
    size: (u32, u32),
    dest: (i32, i32, u32, u32),
    src: (u32, u32, u32, u32),
}

impl Shape {
    fn of(p: &Placement, s: Shown) -> Shape {
        let format = match &p.frame {
            Frame::Video(buffer) => Some(buffer.format),
            Frame::Drawn { .. } => None,
        };
        let columns = match format {
            Some(SharedFormat::Columns(c)) => Some(c.ten),
            _ => None,
        };
        let (tiled, ten) = match format {
            Some(SharedFormat::Nv12 { tiled, ten, .. }) => (tiled, ten),
            _ => (false, false),
        };
        Shape { drawn: format.is_none(), columns, tiled, ten, size: p.frame.size(), dest: s.dest, src: s.src }
    }
}

/// The overlay plane video frames go on.
pub struct VideoPlane {
    plane: plane::Handle,
    crtc: crtc::Handle,
    props: VideoProps,
    /// What the latest commit put on it, and the commit before (still on screen
    /// until the latest one's flip).
    committed: Option<Shown>,
    /// The last commit took it off or left it so, and it can stay out of the next ([`take_off`]).
    off: bool,
    previous: Option<Shown>,
    fbs: HashMap<u64, Imported>,
    /// Frames apps drew: the one on screen, the one going there, and one to copy into.
    copied: Vec<Copied>,
    tested: HashMap<Shape, bool>,
}

impl VideoPlane {
    /// The first overlay plane `crtc` can use that reads NV12, if there is one.
    fn find(card: &Card, crtc: crtc::Handle, planes: &[plane::Handle]) -> Result<Option<VideoPlane>, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        for &plane in planes {
            let info = card.get_plane(plane).map_err(|e| format!("get plane: {e}"))?;
            if !res.filter_crtcs(info.possible_crtcs()).contains(&crtc)
                || !info.formats().contains(&(DrmFourcc::Nv12 as u32))
            {
                continue;
            }
            let p = Props::of(card, plane)?;
            // Every plane's `type` offers Overlay; this one has to be one.
            if !p.is("type", "Overlay") {
                continue;
            }
            let pair = |name: &str, a: &str, b: &str| {
                let (h, a) = p.choice(name, a)?;
                Some((h, a, p.choice(name, b)?.1))
            };
            let props = VideoProps {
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
                encoding: pair("COLOR_ENCODING", "ITU-R BT.601 YCbCr", "ITU-R BT.709 YCbCr"),
                range: pair("COLOR_RANGE", "YCbCr limited range", "YCbCr full range"),
            };
            log::info!("kms: video goes on overlay plane {}", u32::from(plane));
            return Ok(Some(VideoPlane {
                plane,
                crtc,
                props,
                committed: None,
                off: false,
                previous: None,
                fbs: HashMap::new(),
                copied: Vec::new(),
                tested: HashMap::new(),
            }));
        }
        Ok(None)
    }

    /// `p` in the mode's pixels, frames being `scale` times smaller than the mode.
    fn shown(p: &Placement, scale: (f64, f64)) -> Shown {
        let (x, y, w, h) = p.dest;
        let sx = |v: f64| (v * scale.0).round();
        let sy = |v: f64| (v * scale.1).round();
        let (x0, y0) = (sx(f64::from(x)), sy(f64::from(y)));
        let (x1, y1) = (sx(f64::from(x) + f64::from(w)), sy(f64::from(y) + f64::from(h)));
        Shown {
            buffer: p.frame.id(),
            dest: (x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32),
            src: p.src,
        }
    }

    /// Whether the latest commit had a video on the plane.
    pub fn is_on(&self) -> bool {
        self.committed.is_some()
    }

    /// `p` as the display controller sees it, for what it costs ([`crate::plane_load`]).
    pub fn cost(p: &Placement, scale: (f64, f64)) -> crate::plane_load::Shown {
        let s = Self::shown(p, scale);
        crate::plane_load::Shown {
            src: (s.src.2, s.src.3),
            dest: (s.dest.2, s.dest.3),
            video: matches!(p.frame, Frame::Video(_)),
        }
    }

    /// Whether showing `p` (or nothing) would change what the plane shows.
    pub fn changes(&self, p: Option<&Placement>, scale: (f64, f64)) -> bool {
        self.committed != p.map(|p| Self::shown(p, scale))
    }

    /// Whether the driver takes `p` on this plane, asked once for each way of
    /// placing a frame (a test commit).
    pub fn fits(&mut self, card: &Card, p: &Placement, scale: (f64, f64)) -> bool {
        let s = Self::shown(p, scale);
        let shape = Shape::of(p, s);
        if let Some(&ok) = self.tested.get(&shape) {
            return ok;
        }
        let ok = match self.request(card, Some(p), scale) {
            Ok(req) => match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, req) {
                Ok(()) => true,
                Err(e) => {
                    log::info!("kms: the video plane can't show {:?} at {:?}: {e}", s.src, s.dest);
                    false
                }
            },
            Err(e) => {
                log::warn!("kms: {e}; video is drawn on the GPU");
                false
            }
        };
        if self.tested.len() > 64 {
            self.tested.clear();
        }
        self.tested.insert(shape, ok);
        ok
    }

    /// Say that `p` doesn't fit after all (a real commit with it failed).
    pub fn refuse(&mut self, p: &Placement, scale: (f64, f64)) {
        let s = Self::shown(p, scale);
        self.tested.insert(Shape::of(p, s), false);
    }

    /// A request putting `p` on the plane, or taking what's there off.
    pub fn request(
        &mut self,
        card: &Card,
        p: Option<&Placement>,
        scale: (f64, f64),
    ) -> Result<AtomicModeReq, String> {
        let mut req = AtomicModeReq::new();
        self.add(card, &mut req, p, scale)?;
        Ok(req)
    }

    /// Add putting `p` on the plane (or taking what's there off) to `req`.
    pub fn add(
        &mut self,
        card: &Card,
        req: &mut AtomicModeReq,
        p: Option<&Placement>,
        scale: (f64, f64),
    ) -> Result<(), String> {
        let v = &self.props;
        let id = self.plane.into();
        let Some(p) = p else {
            take_off(req, self.plane, (v.fb, v.crtc), self.off);
            return Ok(());
        };
        let fb = match &p.frame {
            Frame::Video(buffer) => self.import(card, buffer)?,
            Frame::Drawn { id, image } => self.copy(card, *id, image)?,
        };
        let v = &self.props;
        let s = Self::shown(p, scale);
        req.add_raw_property(id, v.fb, u64::from(u32::from(fb)));
        req.add_raw_property(id, v.crtc, u64::from(u32::from(self.crtc)));
        // CRTC_X and _Y are signed; the plane is never off screen, so never negative.
        req.add_raw_property(id, v.crtc_x, s.dest.0 as u64);
        req.add_raw_property(id, v.crtc_y, s.dest.1 as u64);
        req.add_raw_property(id, v.crtc_w, u64::from(s.dest.2));
        req.add_raw_property(id, v.crtc_h, u64::from(s.dest.3));
        // The source is in 16.16 fixed point.
        req.add_raw_property(id, v.src_x, u64::from(s.src.0) << 16);
        req.add_raw_property(id, v.src_y, u64::from(s.src.1) << 16);
        req.add_raw_property(id, v.src_w, u64::from(s.src.2) << 16);
        req.add_raw_property(id, v.src_h, u64::from(s.src.3) << 16);
        if let Frame::Video(buffer) = &p.frame
            && let Some(colour) = buffer.format.colour()
        {
            if let Some((h, bt601, bt709)) = v.encoding {
                req.add_raw_property(id, h, if colour.matrix == Matrix::Bt601 { bt601 } else { bt709 });
            }
            if let Some((h, limited, full)) = v.range {
                req.add_raw_property(id, h, if colour.full_range { full } else { limited });
            }
        }
        Ok(())
    }

    /// A commit with `p` (or nothing) on the plane succeeded: remember it, and let
    /// go of framebuffers whose buffers are gone and that aren't on screen.
    pub fn committed(&mut self, card: &Card, p: Option<&Placement>, scale: (f64, f64)) {
        self.previous = self.committed;
        self.committed = p.map(|p| Self::shown(p, scale));
        self.off = p.is_none();
        let keep = [self.committed, self.previous].map(|s| s.map(|s| s.buffer));
        self.fbs.retain(|id, imp| {
            let keep = imp.buffer.strong_count() > 0 || keep.contains(&Some(*id));
            if !keep {
                let _ = card.destroy_framebuffer(imp.fb);
                let _ = card.close_buffer(imp.gem);
            }
            keep
        });
        // Between games there's nothing to keep them for.
        let shows = |c: &Copied| keep.contains(&Some(c.frame));
        if !self.copied.iter().any(shows) {
            self.copied.drain(..).for_each(|c| c.free(card));
        }
    }

    /// Frame `id`, `image`, as a framebuffer: copied, the first time, into a buffer that
    /// isn't on screen or about to be.
    fn copy(&mut self, card: &Card, id: u64, image: &Image) -> Result<framebuffer::Handle, String> {
        if let Some(c) = self.copied.iter().find(|c| c.frame == id) {
            return Ok(c.fb);
        }
        let shown = [self.committed, self.previous].map(|s| s.map(|s| s.buffer));
        let size = (image.width, image.height);
        let mut c = match self.copied.iter().position(|c| !shown.contains(&Some(c.frame))) {
            Some(i) => self.copied.swap_remove(i),
            None => Copied::new(card, size)?,
        };
        if c.buffer.size() != size {
            c.free(card);
            c = Copied::new(card, size)?;
        }
        if let Err(e) = c.write(card, id, image) {
            c.free(card);
            return Err(e);
        }
        let fb = c.fb;
        self.copied.push(c);
        Ok(fb)
    }

    /// `buffer` as a framebuffer, imported the first time.
    fn import(&mut self, card: &Card, buffer: &Arc<SharedBuffer>) -> Result<framebuffer::Handle, String> {
        if let Some(imp) = self.fbs.get(&buffer.id) {
            return Ok(imp.fb);
        }
        if buffer.format.colour().is_none() {
            return Err("only video frames go on the video plane".into());
        }
        let gem =
            card.prime_fd_to_buffer(buffer.fd.as_fd()).map_err(|e| format!("import a video frame: {e}"))?;
        let size = (buffer.width, buffer.height);
        let fb = match buffer.format {
            SharedFormat::Columns(c) => columns_framebuffer(card, size, c, gem),
            SharedFormat::Nv12 { chroma_offset, tiled, ten, .. } => {
                let offsets = [buffer.offset, chroma_offset];
                let planar = Nv12 { size, stride: buffer.stride, offsets, gem, tiled, ten };
                let flags = if tiled { FbCmd2Flags::MODIFIERS } else { FbCmd2Flags::empty() };
                card.add_planar_framebuffer(&planar, flags)
            }
            SharedFormat::Rgba => unreachable!("checked above"),
        };
        let fb = match fb {
            Ok(fb) => fb,
            Err(e) => {
                let _ = card.close_buffer(gem);
                return Err(format!("a framebuffer for a video frame: {e}"));
            }
        };
        self.fbs.insert(buffer.id, Imported { buffer: Arc::downgrade(buffer), fb, gem });
        Ok(fb)
    }

    /// Let go of every framebuffer (the display is closing).
    pub fn close(&mut self, card: &Card) {
        for (_, imp) in self.fbs.drain() {
            let _ = card.destroy_framebuffer(imp.fb);
            let _ = card.close_buffer(imp.gem);
        }
        self.copied.drain(..).for_each(|c| c.free(card));
    }
}

/// `drm_mode_fb_cmd2`.
#[repr(C)]
#[derive(Default)]
struct FbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifiers: [u64; 4],
}

const _: () = assert!(std::mem::size_of::<FbCmd2>() == 104);

/// A framebuffer of a frame `size` in columns laid out as `c`, in the buffer `gem`. By
/// hand, since the drm crate's list of formats has no P030.
pub fn columns_framebuffer(
    card: &Card,
    size: (u32, u32),
    c: Columns,
    gem: GemHandle,
) -> std::io::Result<framebuffer::Handle> {
    /// `DRM_IOCTL_MODE_ADDFB2`: `_IOWR('d', 0xb8, struct drm_mode_fb_cmd2)`.
    const ADDFB2: u32 = 0xc068_64b8;
    /// `DRM_MODE_FB_MODIFIERS`.
    const MODIFIERS: u32 = 2;
    let modifier = columns_modifier(c.rows);
    let (handle, pitch) = (u32::from(gem), c.count(size.0) * COLUMN);
    let mut cmd = FbCmd2 {
        width: size.0,
        height: size.1,
        pixel_format: if c.ten { DRM_FORMAT_P030 } else { DRM_FORMAT_NV12 },
        flags: MODIFIERS,
        handles: [handle, handle, 0, 0],
        pitches: [pitch, pitch, 0, 0],
        offsets: [0, c.chroma_offset, 0, 0],
        modifiers: [modifier, modifier, 0, 0],
        ..Default::default()
    };
    // SAFETY: the ioctl's own structure, on an open DRM device.
    if unsafe { libc::ioctl(card.as_fd().as_raw_fd(), ADDFB2 as _, &mut cmd) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let id = std::num::NonZeroU32::new(cmd.fb_id);
    id.map(framebuffer::Handle::from).ok_or_else(|| std::io::Error::other("framebuffer 0"))
}

/// A dumb buffer of an app's pixels: R, G, B and a byte that's nothing, in that order.
struct Rgbx<'a>(&'a DumbBuffer);

impl PlanarBuffer for Rgbx<'_> {
    fn size(&self) -> (u32, u32) {
        self.0.size()
    }
    fn format(&self) -> DrmFourcc {
        DrmFourcc::Xbgr8888
    }
    fn modifier(&self) -> Option<DrmModifier> {
        None
    }
    fn pitches(&self) -> [u32; 4] {
        [self.0.pitch(), 0, 0, 0]
    }
    fn handles(&self) -> [Option<GemHandle>; 4] {
        [Some(self.0.handle()), None, None, None]
    }
    fn offsets(&self) -> [u32; 4] {
        [0; 4]
    }
}

/// An NV12 frame in one buffer, as DRM sees it: luma at one offset, chroma at
/// another, both `stride` bytes a row, linear or in Intel's Y tiles. P010 if `ten`.
struct Nv12 {
    size: (u32, u32),
    stride: u32,
    offsets: [u32; 2],
    gem: GemHandle,
    tiled: bool,
    ten: bool,
}

impl PlanarBuffer for Nv12 {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> DrmFourcc {
        if self.ten { DrmFourcc::P010 } else { DrmFourcc::Nv12 }
    }
    fn modifier(&self) -> Option<DrmModifier> {
        self.tiled.then_some(DrmModifier::I915_y_tiled)
    }
    fn pitches(&self) -> [u32; 4] {
        [self.stride, self.stride, 0, 0]
    }
    fn handles(&self) -> [Option<GemHandle>; 4] {
        [Some(self.gem), Some(self.gem), None, None]
    }
    fn offsets(&self) -> [u32; 4] {
        [self.offsets[0], self.offsets[1], 0, 0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failing(code: i32) -> std::io::Result<()> {
        Err(std::io::Error::from_raw_os_error(code))
    }

    #[test]
    fn a_flip_waits_out_a_busy_kernel() {
        let mut calls = 0;
        let result = while_busy(Duration::from_secs(10), || {
            calls += 1;
            if calls < 4 { failing(libc::EBUSY) } else { Ok(()) }
        });
        assert!(result.is_ok());
        assert_eq!(calls, 4);
    }

    #[test]
    fn a_kernel_that_stays_busy_is_an_error() {
        let started = Instant::now();
        let result = while_busy(Duration::from_millis(5), || failing(libc::EBUSY));
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EBUSY));
        assert!(started.elapsed() >= Duration::from_millis(5));
    }

    #[test]
    fn other_errors_are_not_retried() {
        let mut calls = 0;
        let result = while_busy(Duration::from_secs(10), || {
            calls += 1;
            failing(libc::EINVAL)
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EINVAL));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_plane_thats_off_stays_out_of_the_commit() {
        let handle = |n| std::num::NonZeroU32::new(n).unwrap();
        let (plane, props) = (handle(1).into(), (handle(2).into(), handle(3).into()));
        let empty = format!("{:?}", AtomicModeReq::new());
        let mut req = AtomicModeReq::new();
        take_off(&mut req, plane, props, true);
        assert_eq!(format!("{req:?}"), empty);
        take_off(&mut req, plane, props, false);
        assert_ne!(format!("{req:?}"), empty);
    }
}
