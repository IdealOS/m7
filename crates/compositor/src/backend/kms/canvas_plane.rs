//! A big canvas on an overlay plane of its own (#97, `--canvas-plane on`): its
//! items drawn into a buffer bigger than its view, which the display scans out
//! over the frame. A pan moves the plane's source rectangle and draws only the
//! strips coming into view; a pinch zooming in scales it up until the zoom
//! settles. What to draw, and when the GPU draws the canvas instead, is
//! [`crate::canvas_plane`]'s; this keeps the buffers, draws into them, and adds
//! the plane to the frame's commit (as [`super::window_plane`] does a window's).
//!
//! Three buffers, each holding its own picture: one is on screen, one may
//! still be until a pending flip happens, and the newest of the others is
//! brought up to date and shown next. So nothing is drawn into what's scanned
//! out, and nothing waits for a flip to draw. (A scroll view's strip goes into the
//! buffer on screen, past the part of it scanned out, and the others hold the
//! pictures before and after it: [`crate::pictures`].) Strips are drawn through aliases of the buffer ([`crate::alias`]), so a
//! 10 px strip of a 5,000 px buffer costs the GPU a 10 px strip.
//!
//! The buffers are XRGB8888 (the picture is opaque: drawn over its window's
//! fill), on the overlay with the lowest `zpos` after the planes the frame,
//! video and windows take, put at `zpos` 2: over the frame (0, or 1 on its own
//! plane), under a window on its plane and the cursor. A canvas goes on it only
//! while nothing is drawn over it ([`crate::canvas_plane::take`]).

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::atomic::AtomicModeReq;
use drm::control::{AtomicCommitFlags, Device as ControlDevice, crtc, framebuffer, plane, property};
use protocol::NodeId;

use super::aliases::Aliases;
use super::display::Card;
use super::plane::{Props, take_off};
use super::window_plane::{PlaneBuffer, free, make};
use crate::alias::{self, PxRect};
use crate::canvas_plane::{Lift, Picture, Plan, drawn, show};
use crate::headless::Offscreen;
use crate::pictures::{Buffers, Choice, choose, free as free_buffers, next};
use crate::render::{Alias, FrameStats};

/// How many buffers it draws into, in turn.
const BUFFERS: usize = 3;

/// The zpos the plane takes: over the frame (on the primary at 0, or its own
/// plane at 1), under the window plane.
const CANVAS_ZPOS: u64 = 2;
/// A picture is this much bigger than the canvas's view each way, so a pan
/// draws strips for a while before the picture is drawn again round the view.
const AHEAD: f32 = 2.0;
/// A scroll view's is this much taller than its view, and no wider: at 3440x1440,
/// three buffers of about 30 MB.
const SCROLL_AHEAD: f32 = 1.6;
/// Buffer sides are multiples of this (so rows stay aligned for aliases), and
/// no wider than [`MAX_W`]: vc4 refuses framebuffers much wider (#97: 6,624
/// taken, 8,280 refused).
const STEP: u32 = 64;
const MAX_W: u32 = 6400;
const MAX_H: u32 = 4096;

/// Buffers unused this long are freed: a scroll view's are 90 MB on a big screen.
const IDLE: Duration = Duration::from_secs(60);

/// The plane's properties.
struct CanvasProps {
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
}

/// What the plane shows, in the mode's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasShow {
    fb: framebuffer::Handle,
    /// The source rectangle in the buffer, 16.16 fixed point.
    src: [u64; 4],
    /// Where on screen.
    dest: (i32, i32, u32, u32),
}

impl CanvasShow {
    /// As the display controller sees it, for what it costs ([`crate::plane_load`]).
    pub fn cost(&self) -> crate::plane_load::Shown {
        let [_, _, w, h] = self.pixels();
        crate::plane_load::Shown::rgb((w, h), (self.dest.2, self.dest.3))
    }

    /// The part of the buffer it shows, on whole pixels.
    fn pixels(&self) -> PxRect {
        let [x, y, w, h] = self.src;
        let (x0, y0) = ((x >> 16) as u32, (y >> 16) as u32);
        let end = |at: u64, len: u64| (at + len).div_ceil(1 << 16) as u32;
        [x0, y0, end(x, w) - x0, end(y, h) - y0]
    }
}

/// A test commit's answer is the same for the same buffer, source size and place.
type Shape = (framebuffer::Handle, (u64, u64), (i32, i32, u32, u32));

/// One of the plane's buffers: memory the GPU draws into, an opaque framebuffer
/// on it, and the picture it holds.
struct Buffer {
    memory: PlaneBuffer,
    fb: framebuffer::Handle,
    picture: Option<Picture>,
}

pub struct CanvasPlane {
    plane: plane::Handle,
    crtc: crtc::Handle,
    props: CanvasProps,
    /// Opaque framebuffers if the plane takes XRGB8888, else premultiplied ARGB
    /// ones (the picture is opaque either way).
    format: (u32, u32),
    buffers: [Option<Buffer>; BUFFERS],
    size: (u32, u32),
    aliases: Option<Aliases>,
    /// The canvas the pictures are of.
    node: Option<NodeId>,
    showing: Option<usize>,
    /// The buffer on screen before `showing`: still on screen while the commit
    /// that replaced it hasn't flipped.
    previous: Option<usize>,
    committed: Option<CanvasShow>,
    /// The last commit took it off or left it so, and it can stay out of the next ([`take_off`]).
    off: bool,
    /// What the commit before that showed: still on screen until the last flips.
    before: Option<CanvasShow>,
    tested: HashMap<Shape, bool>,
    /// The scroll view last shown, and how far down it was.
    last: Option<(NodeId, f32)>,
    /// When what it shows last changed, or something was drawn into it.
    used: Instant,
    /// What drawing into it has cost since the last [`CanvasPlane::report`]:
    /// draws, pixels drawn, encode and GPU ms, of strips and changes, then of
    /// whole pictures.
    drawn: [(u32, u64, f64, f64); 2],
}

impl CanvasPlane {
    pub fn buffer_bytes(&self) -> u64 {
        self.buffers.iter().flatten().map(|b| b.memory.bytes()).sum()
    }

    pub(super) fn aliases(&self) -> Option<&Aliases> {
        self.aliases.as_ref()
    }

    /// The overlay plane `crtc` can use with the lowest `zpos` that takes
    /// ARGB8888 and a `zpos` it can set, other than those in `not`.
    pub fn find(
        card: &Card,
        crtc: crtc::Handle,
        planes: &[plane::Handle],
        not: &[plane::Handle],
    ) -> Result<Option<CanvasPlane>, String> {
        let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let mut best: Option<(u64, plane::Handle, CanvasProps, bool)> = None;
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
            let Ok(zpos) = p.handle("zpos") else { continue };
            let z = p.value("zpos").unwrap_or(u64::MAX);
            if best.as_ref().is_some_and(|(bz, ..)| *bz <= z) {
                continue;
            }
            let props = CanvasProps {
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
            };
            let opaque = info.formats().contains(&(DrmFourcc::Xrgb8888 as u32));
            best = Some((z, plane, props, opaque));
        }
        Ok(best.map(|(_, plane, props, opaque)| {
            log::info!("kms: a big canvas can go on overlay plane {} (zpos {CANVAS_ZPOS})", u32::from(plane));
            CanvasPlane {
                plane,
                crtc,
                props,
                format: if opaque { (24, 32) } else { (32, 32) },
                buffers: [None, None, None],
                size: (0, 0),
                aliases: None,
                node: None,
                showing: None,
                previous: None,
                committed: None,
                off: false,
                before: None,
                tested: HashMap::new(),
                last: None,
                used: Instant::now(),
                drawn: [(0, 0, 0.0, 0.0); 2],
            }
        }))
    }

    /// The plane.
    pub fn plane(&self) -> plane::Handle {
        self.plane
    }

    /// The buffer size for `lift` drawn at `scale`: [`AHEAD`] times its view
    /// ([`SCROLL_AHEAD`] down, for a scroll view),
    /// and never smaller than the buffers it has.
    fn size_for(&self, lift: &Lift, scale: f32) -> (u32, u32) {
        let side = |v: f32, ahead: f32, max: u32| {
            ((v * scale * ahead).ceil() as u32).next_multiple_of(STEP).min(max)
        };
        let ahead = if lift.whole { (1.0, SCROLL_AHEAD) } else { (AHEAD, AHEAD) };
        let (w, h) = (side(lift.inner.w, ahead.0, MAX_W), side(lift.inner.h, ahead.1, MAX_H));
        (w.max(self.size.0), h.max(self.size.1))
    }

    /// What to do for `lift` (drawn at `scale`, frames `mode` times smaller than
    /// the display's mode): show the buffer on screen as it is, bring the other up
    /// to date and show that, or draw it on the GPU. `pending`: a commit hasn't
    /// flipped yet, so the buffer it replaced is still on screen.
    pub fn choose(&mut self, lift: &Lift, scale: f32, mode: (f64, f64), pending: bool) -> Choice {
        // A mode smaller than the frames would scale the picture down.
        if mode.0 < 1.0 || mode.1 < 1.0 {
            return Choice::Fallback;
        }
        if self.node != Some(lift.node) {
            for b in self.buffers.iter_mut().flatten() {
                b.picture = None;
            }
            self.node = Some(lift.node);
        }
        let size = self.size_for(lift, scale);
        // A scroll view's buffers take about 50 ms to make: after this frame, which the
        // GPU draws ([`CanvasPlane::get_ready`]).
        if lift.whole && !self.made(size) {
            return Choice::Fallback;
        }
        self.with_buffers(size, pending, |b| choose(b, lift, scale))
    }

    /// Draw the pictures again though nothing in them changed: how they're drawn did.
    /// [`CanvasPlane::choose`] lets go of them, as another canvas's.
    pub fn forget(&mut self) {
        self.node = None;
    }

    fn made(&self, size: (u32, u32)) -> bool {
        self.size == size && self.buffers.iter().all(Option::is_some)
    }

    /// Ask `f` about the buffers, as [`crate::pictures`] sees them.
    fn with_buffers<T>(&self, size: (u32, u32), pending: bool, f: impl FnOnce(&Buffers) -> T) -> T {
        let pictures: Vec<Option<&Picture>> = self
            .buffers
            .iter()
            .map(|b| b.as_ref().filter(|_| self.size == size).and_then(|b| b.picture.as_ref()))
            .collect();
        // On screen until the pending commit flips.
        let leaving = self
            .before
            .filter(|_| pending)
            .and_then(|s| self.buffers.iter().position(|b| b.as_ref().is_some_and(|b| b.fb == s.fb)));
        let free = free_buffers(BUFFERS, self.showing, self.previous, leaving);
        let ours = self.showing.and_then(|i| self.buffers[i].as_ref()).map(|b| b.fb);
        let seen: Vec<PxRect> = [self.committed, self.before.filter(|_| pending)]
            .into_iter()
            .flatten()
            .filter(|s| Some(s.fb) == ours)
            .map(|s| s.pixels())
            .collect();
        f(&Buffers {
            pictures: &pictures,
            showing: self.showing,
            free: &free,
            seen: &seen,
            aliased: self.aliases.is_some(),
            size,
        })
    }

    /// Get ready for the steps after this one, whose frame has just been handed over:
    /// make a scroll view's buffers if it has none, or draw a piece of its next
    /// picture. `pending`: that frame hasn't flipped yet.
    pub fn get_ready(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        lift: &Lift,
        scale: f32,
        pending: bool,
    ) -> Result<(), String> {
        let (size, y) = (self.size_for(lift, scale), lift.shown().y);
        let last = self.last.replace((lift.node, y));
        if !self.made(size) {
            // Not while one of the old ones is on screen.
            if self.committed.is_none() && (self.before.is_none() || !pending) {
                self.remake(card, target, size)?;
            }
            return Ok(());
        }
        let moved = last.filter(|(node, _)| *node == lift.node).map_or(0.0, |(_, was)| y - was);
        match self.with_buffers(size, pending, |b| next(b, lift, moved)) {
            Some((i, plan)) => self.draw(card, target, i, &plan, lift, scale),
            None => Ok(()),
        }
    }

    /// Whether it has buffers that nothing has moved or drawn into for [`IDLE`].
    pub fn idle(&self) -> bool {
        self.size != (0, 0) && self.used.elapsed() >= IDLE
    }

    /// Let go of the buffers if they're idle and off screen.
    pub fn free_idle(&mut self, card: &Card, pending: bool) {
        if self.idle() && self.committed.is_none() && (self.before.is_none() || !pending) {
            log::info!("kms: canvas plane buffers freed, {} MB", self.buffer_bytes() / 1_000_000);
            self.close(card);
        }
    }

    /// Draw `plan` for `lift` into buffer `i` ([`CanvasPlane::choose`]), making
    /// the buffers first if they're missing or too small.
    pub fn draw(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        i: usize,
        plan: &Plan,
        lift: &Lift,
        scale: f32,
    ) -> Result<(), String> {
        let Plan::Draw { origin, zoom, fresh, rects, .. } = plan else { return Ok(()) };
        self.used = Instant::now();
        let size = self.size_for(lift, scale);
        if size != self.size || self.buffers.iter().any(Option::is_none) {
            self.remake(card, target, size)?;
        }
        let b = self.buffers[i].as_ref().expect("made");
        let at = match (&b.picture, fresh) {
            (Some(p), false) => p.clone(),
            _ => Picture::blank(lift, size, *origin, *zoom),
        };
        let (list, parts) = at.drawing(&lift.layers, rects, self.aliases.is_some());
        if parts.as_ref().is_none_or(|p| !p.is_empty()) {
            let view = &self.buffers[i].as_ref().expect("made").memory.view;
            draw_picture(target, view, &mut self.aliases, i, size, &list, lift.fill, parts.as_deref())?;
            let t = target.aside_timing;
            let whole = [[0, 0, size.0, size.1]];
            let drawn = parts.as_deref().unwrap_or(&whole);
            let px: u64 = drawn.iter().map(|r| u64::from(r[2]) * u64::from(r[3])).sum();
            let d = &mut self.drawn[usize::from(*fresh)];
            d.0 += 1;
            d.1 += px;
            d.2 += t.encode.as_secs_f64() * 1000.0;
            d.3 += t.gpu.as_secs_f64() * 1000.0;
        }
        let b = self.buffers[i].as_mut().expect("made");
        b.picture = drawn(b.picture.take(), plan, lift, size);
        Ok(())
    }

    /// How the plane shows buffer `i` for `lift` (drawn at `scale`, frames `mode`
    /// times smaller than the display's mode). `None` if it holds no picture.
    pub fn show(&self, i: usize, lift: &Lift, scale: f32, mode: (f64, f64)) -> Option<CanvasShow> {
        let b = self.buffers[i].as_ref()?;
        let p = b.picture.as_ref()?;
        let (src, dest) = show(p, lift, scale);
        let fixed = |v: f32| (f64::from(v.max(0.0)) * 65536.0).round() as u64;
        let (x0, y0) = ((f64::from(dest[0]) * mode.0).round(), (f64::from(dest[1]) * mode.1).round());
        let x1 = (f64::from(dest[0] + dest[2]) * mode.0).round();
        let y1 = (f64::from(dest[1] + dest[3]) * mode.1).round();
        // The source within the buffer, as the driver insists.
        let (bw, bh) = (p.size.0 as f32, p.size.1 as f32);
        let (sx, sy) = (src[0].clamp(0.0, bw), src[1].clamp(0.0, bh));
        let (sw, sh) = (src[2].min(bw - sx), src[3].min(bh - sy));
        if sw < 1.0 || sh < 1.0 {
            return None;
        }
        Some(CanvasShow {
            fb: b.fb,
            src: [fixed(sx), fixed(sy), fixed(sw), fixed(sh)],
            dest: (x0 as i32, y0 as i32, (x1 - x0).max(1.0) as u32, (y1 - y0).max(1.0) as u32),
        })
    }

    fn remake(&mut self, card: &Card, target: &Offscreen, size: (u32, u32)) -> Result<(), String> {
        self.close(card);
        self.used = Instant::now();
        let mut fds: Vec<OwnedFd> = Vec::new();
        let mut pitch = 0;
        for slot in &mut self.buffers {
            let memory = make(card, target, size)?;
            let fb = match card.add_framebuffer(&memory.buffer, self.format.0, self.format.1) {
                Ok(fb) => fb,
                Err(e) => {
                    free(card, memory);
                    return Err(format!("a framebuffer for the canvas plane: {e}"));
                }
            };
            pitch = memory.buffer.pitch();
            if let Ok(fd) = card.buffer_to_prime_fd(memory.buffer.handle(), drm::CLOEXEC | drm::RDWR) {
                fds.push(fd);
            }
            *slot = Some(Buffer { memory, fb, picture: None });
        }
        self.size = size;
        self.aliases = if fds.len() == BUFFERS {
            Aliases::new(fds, pitch, size.1, alias::CANVAS_CLAIM)
                .map_err(|e| log::info!("kms: canvas pictures drawn with scissors ({e})"))
                .ok()
        } else {
            None
        };
        log::info!("kms: canvas plane buffers {}x{}", size.0, size.1);
        Ok(())
    }

    /// Whether the driver takes `show` on the plane: asked with a test commit, once
    /// for each buffer, source size and place.
    pub fn fits(&mut self, card: &Card, show: &CanvasShow) -> bool {
        let shape = (show.fb, (show.src[2], show.src[3]), show.dest);
        if let Some(&ok) = self.tested.get(&shape) {
            return ok;
        }
        let mut req = AtomicModeReq::new();
        self.add(&mut req, Some(show));
        let ok = match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, req) {
            Ok(()) => true,
            Err(e) => {
                log::info!("kms: the canvas plane can't show {:?} at {:?}: {e}", show.src, show.dest);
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
    pub fn refuse(&mut self, show: &CanvasShow) {
        self.tested.insert((show.fb, (show.src[2], show.src[3]), show.dest), false);
    }

    /// Whether the latest commit had anything on the plane.
    pub fn is_on(&self) -> bool {
        self.committed.is_some()
    }

    /// Whether showing `show` (or nothing) changes what the plane shows.
    pub fn changes(&self, show: Option<&CanvasShow>) -> bool {
        self.committed.as_ref() != show
    }

    /// Add putting `show` on the plane (or taking what's there off) to `req`.
    pub fn add(&self, req: &mut AtomicModeReq, show: Option<&CanvasShow>) {
        let v = &self.props;
        let id = self.plane.into();
        let Some(s) = show else {
            take_off(req, self.plane, (v.fb, v.crtc), self.off);
            return;
        };
        req.add_raw_property(id, v.fb, u64::from(u32::from(s.fb)));
        req.add_raw_property(id, v.crtc, u64::from(u32::from(self.crtc)));
        req.add_raw_property(id, v.crtc_x, i64::from(s.dest.0) as u64);
        req.add_raw_property(id, v.crtc_y, i64::from(s.dest.1) as u64);
        req.add_raw_property(id, v.crtc_w, u64::from(s.dest.2));
        req.add_raw_property(id, v.crtc_h, u64::from(s.dest.3));
        req.add_raw_property(id, v.src_x, s.src[0]);
        req.add_raw_property(id, v.src_y, s.src[1]);
        req.add_raw_property(id, v.src_w, s.src[2]);
        req.add_raw_property(id, v.src_h, s.src[3]);
        req.add_raw_property(id, v.zpos, CANVAS_ZPOS);
    }

    /// A commit with `show` (or nothing) on the plane succeeded.
    pub fn committed(&mut self, show: Option<&CanvasShow>) {
        // (Taking it off isn't using it.)
        if show.is_some() && self.committed.as_ref() != show {
            self.used = Instant::now();
        }
        self.before = std::mem::replace(&mut self.committed, show.copied());
        self.off = show.is_none();
        let now =
            show.and_then(|s| self.buffers.iter().position(|b| b.as_ref().is_some_and(|b| b.fb == s.fb)));
        if now != self.showing {
            self.previous = self.showing;
            self.showing = now;
        }
    }

    /// A line on what drawing into it cost since the last report, if it drew.
    pub fn report(&mut self) -> Option<String> {
        let drawn = std::mem::replace(&mut self.drawn, [(0, 0, 0.0, 0.0); 2]);
        let part = |(n, px, encode, gpu): (u32, u64, f64, f64), what: &str| {
            let n_f = f64::from(n.max(1));
            format!(
                "{n} {what} (mean {:.0} kpx, encode {:.2} ms, gpu {:.2} ms)",
                px as f64 / n_f / 1000.0,
                encode / n_f,
                gpu / n_f
            )
        };
        (drawn[0].0 + drawn[1].0 > 0).then(|| {
            format!("canvas plane: {}, {}", part(drawn[0], "strip draws"), part(drawn[1], "whole pictures"))
        })
    }

    /// Let go of the buffers (the display is closing, or they're remade).
    pub fn close(&mut self, card: &Card) {
        self.aliases = None;
        for b in self.buffers.iter_mut().filter_map(Option::take) {
            let _ = card.destroy_framebuffer(b.fb);
            free(card, b.memory);
        }
        self.size = (0, 0);
        self.showing = None;
        self.previous = None;
        // Their handles may be given out again.
        self.tested.clear();
    }
}

/// Draw `list` into `parts` of buffer `buffer` (`view`, `size`; `None`, all of
/// it), each cleared first, as [`Picture::drawing`] says: through aliases where it
/// can.
#[allow(clippy::too_many_arguments)]
fn draw_picture(
    target: &mut Offscreen,
    view: &wgpu::TextureView,
    aliases: &mut Option<Aliases>,
    buffer: usize,
    size: (u32, u32),
    list: &crate::scene::DrawList,
    clear: crate::scene::Rgba,
    parts: Option<&[PxRect]>,
) -> Result<FrameStats, String> {
    let region: Option<Vec<crate::scene::Rect>> =
        parts.map(|parts| parts.iter().map(|&p| alias::logical(p, 1.0)).collect());
    let (Some(a), Some(rects)) = (aliases.as_mut(), parts) else {
        return target.render_aside_in(view, size, list, 1.0, clear, region.as_deref());
    };
    match a.views(target, buffer, rects) {
        Ok(views) => {
            let through: Vec<Alias> =
                rects.iter().zip(&views).map(|(&rect, view)| Alias { rect, view }).collect();
            target.render_aside_aliased(&through, size, list, 1.0, clear)
        }
        Err(e) => {
            if a.failed() {
                log::warn!("kms: {e}; canvas pictures drawn with scissors from now on");
                *aliases = None;
            }
            target.render_aside_in(view, size, list, 1.0, clear, region.as_deref())
        }
    }
}
