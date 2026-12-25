//! The desktop frame on an overlay plane, and the background on the primary plane
//! under it (#108, step 1: #714): on by default; the `display.background_plane`
//! setting, or `--background-plane off`, turns it off.
//!
//! On vc4 the primary plane's `zpos` is fixed at 0, the bottom, so the background
//! goes there and the frame (windows, panels, menus) moves up to a full-screen
//! overlay, its scanout buffers read as premultiplied ARGB8888 through a second
//! framebuffer on the same memory. Above it the video plane and then the window
//! plane, as without it; the cursor stays on top.
//!
//! The background ([`crate::bg_plane`]: the desktop's full-screen first quad, the
//! photo over it, and snow) is drawn into one of two buffers of its own whenever it
//! changes, the other staying on screen meanwhile. The frame then leaves it out,
//! clearing to transparent where the desktop shows (#715), and the HVS blends the
//! frame over it. A commit the driver refuses turns it off, said once.
//!
//! The background is drawn at its own rate (#716): a draw is submitted to the GPU
//! and not waited for, and the buffer goes on screen with the first commit after
//! it's done, the frame's or one of its own. Snow is drawn at half size and the HVS
//! scales it up (the primary plane's source and destination sizes). Until a buffer
//! is done the one on screen stays, so a frame never waits for the background.
//!
//! In full screen the plane has another use (#1403): over the video plane, cropped to
//! what's drawn over the video, a player's controls ([`FramePlane::add_over`]). The
//! frame then has nothing else in it, and the primary plane is off.

use drm::buffer::DrmFourcc;
use drm::control::atomic::AtomicModeReq;
use drm::control::{Device as ControlDevice, crtc, framebuffer, plane, property};

use std::os::fd::BorrowedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::display::Card;
use super::plane::{IN_FENCE, Props, add_fence};
use super::window_plane::{PlaneBuffer, free, make};
use crate::bg_plane::PlaneBackground;
use crate::headless::Offscreen;
use crate::overlay::Area;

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
    /// `IN_FENCE_FD`, if it has one.
    fence: Option<property::Handle>,
}

/// A background buffer's framebuffer, and its size.
pub type Background = (framebuffer::Handle, (u32, u32));

/// What a background buffer holds: the background, at a scale.
type Drawn = (PlaneBackground, f32);

/// How often the background's draws are reported, while it's drawn.
const REPORT: Duration = Duration::from_secs(10);

/// The zpos the frame plane takes: just above the primary.
const FRAME_ZPOS: u64 = 1;

pub struct FramePlane {
    plane: plane::Handle,
    crtc: crtc::Handle,
    props: FrameProps,
    /// The video plane, its `zpos` property and its own value: moved to just above
    /// the frame while the frame is on its plane, and back after.
    video: Option<(plane::Handle, property::Handle, u64)>,
    /// The background's two buffers for the primary plane, made when first drawn,
    /// and what each holds once the GPU has drawn it.
    backgrounds: [Option<(PlaneBuffer, Option<Drawn>)>; 2],
    /// The background buffer the next commit shows, the one on screen, and the one
    /// on screen before the latest commit (until that flips, it still is).
    next: Option<usize>,
    showing: Option<usize>,
    previous: Option<usize>,
    /// The commit (by number, as the display counts flips) that took `previous`
    /// off screen: once that many have flipped, it's free to draw into.
    previous_until: u64,
    /// The buffer most recently drawn, once the GPU is done with it.
    latest: Option<usize>,
    /// A buffer the GPU is drawing into: which, what, whether it's done, and when
    /// it was submitted.
    drawing: Option<(usize, Drawn, Arc<AtomicBool>, Instant)>,
    /// A snow step to draw once this iteration has committed: what, at what
    /// scale, in buffers of what size.
    deferred: Option<(PlaneBackground, f32, (u32, u32))>,
    /// Draws seen done since the last report, and how long after submitting each.
    report: (Instant, Vec<f64>),
    /// Each scanout buffer's ARGB8888 framebuffer, by index, made as they're shown.
    alpha_fbs: Vec<Option<framebuffer::Handle>>,
    /// Wanted on (the setting), and on in the latest commit.
    pub wanted: bool,
    committed: bool,
    /// The latest commit had the frame over the video, cropped ([`FramePlane::add_over`]).
    over: bool,
    /// Kept off for now, to leave the display controller room for a video
    /// ([`crate::plane_load::room`]): the frame draws the background.
    aside: bool,
    /// A commit with it failed: off until the setting is turned off and on again.
    refused: bool,
    /// The background and frame framebuffers the next commit shows, once
    /// [`FramePlane::set_ready`] has said so; and pairs a test commit has passed.
    ready: Option<(Background, framebuffer::Handle)>,
    tested: std::collections::HashSet<(framebuffer::Handle, framebuffer::Handle)>,
    /// The first frame on the plane has had its alpha looked at.
    pub alpha_checked: bool,
}

impl FramePlane {
    /// The bytes of the background's buffers. The frame's are the screen's.
    pub fn buffer_bytes(&self) -> u64 {
        self.backgrounds.iter().flatten().map(|(b, _)| b.bytes()).sum()
    }

    /// The plane.
    pub fn plane(&self) -> plane::Handle {
        self.plane
    }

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
                fence: p.handle(IN_FENCE).ok(),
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
                backgrounds: [None, None],
                next: None,
                showing: None,
                previous: None,
                previous_until: 0,
                latest: None,
                drawing: None,
                deferred: None,
                report: (Instant::now(), Vec::new()),
                alpha_fbs: Vec::new(),
                wanted: false,
                committed: false,
                over: false,
                aside: false,
                refused: false,
                alpha_checked: false,
                ready: None,
                tested: std::collections::HashSet::new(),
            }
        }))
    }

    /// Whether a commit can be told to wait for the frame's fence.
    pub fn takes_fences(&self) -> bool {
        self.props.fence.is_some()
    }

    /// Have `req`, which puts the frame on its plane, wait for `fence` first.
    pub fn fence(&self, req: &mut AtomicModeReq, fence: Option<BorrowedFd<'_>>) {
        add_fence(req, self.plane, self.props.fence, fence);
    }

    /// Whether the latest commit had the frame on its plane, over the background or a
    /// video.
    pub fn is_committed(&self) -> bool {
        self.committed || self.over
    }

    /// The next commit shows no background, unless [`FramePlane::prepare`] says so.
    pub fn unprepare(&mut self) {
        self.next = None;
        self.deferred = None;
        self.ready = None;
    }

    /// The background and frame framebuffers the next commit shows, if it shows
    /// the frame on its plane.
    pub fn ready(&self) -> Option<(Background, framebuffer::Handle)> {
        self.ready.filter(|_| self.on())
    }

    /// The next commit shows frame `alpha` over background `bg`.
    pub fn set_ready(&mut self, bg: Background, alpha: framebuffer::Handle) {
        self.ready = Some((bg, alpha));
    }

    /// Whether a test commit has passed with frame `alpha` over background `bg`.
    pub fn tested(&self, bg: framebuffer::Handle, alpha: framebuffer::Handle) -> bool {
        self.tested.contains(&(bg, alpha))
    }

    /// One did.
    pub fn passed(&mut self, bg: framebuffer::Handle, alpha: framebuffer::Handle) {
        self.tested.insert((bg, alpha));
    }

    /// Whether the next commit puts the frame on its plane.
    pub fn on(&self) -> bool {
        self.usable() && !self.aside
    }

    /// Whether it would, but for a video that needs the room.
    pub fn usable(&self) -> bool {
        self.wanted && !self.refused
    }

    /// Leave the room to a video from the next commit, or take it back.
    pub fn set_aside(&mut self, aside: bool) {
        self.aside = aside;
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
        self.ready = None;
    }

    /// A buffer the GPU has drawn `bg` at `scale` into, the one on screen first.
    fn holding(&self, bg: &PlaneBackground, scale: f32) -> Option<usize> {
        [self.showing, self.latest].into_iter().flatten().find(|&i| {
            self.backgrounds[i]
                .as_ref()
                .is_some_and(|(_, d)| d.as_ref().is_some_and(|(b, s)| *s == scale && b.same(bg)))
        })
    }

    /// Take in a draw the GPU has finished: the newest background, from now on.
    fn collect(&mut self, target: &Offscreen) {
        let Some((_, _, done, _)) = &self.drawing else { return };
        if !done.load(Ordering::Acquire) {
            target.poll();
            if !done.load(Ordering::Acquire) {
                return;
            }
        }
        let (i, drawn, _, at) = self.drawing.take().expect("drawing");
        if let Some((_, d)) = self.backgrounds[i].as_mut() {
            *d = Some(drawn);
            self.latest = Some(i);
        }
        self.note_drawn(at.elapsed());
    }

    /// A background was drawn, `took` after it was submitted (as seen: up to a
    /// poll late). Every [`REPORT`] that any were, a line says how many and how long.
    fn note_drawn(&mut self, took: Duration) {
        let (since, times) = &mut self.report;
        times.push(took.as_secs_f64() * 1000.0);
        if since.elapsed() >= REPORT {
            let p50 = crate::stats::percentile(times, 0.5);
            let fps = times.len() as f64 / since.elapsed().as_secs_f64();
            log::info!(
                "kms: background plane: {} drawn in {:.0} s ({fps:.1} a second), done p50 {p50:.1} ms after submitting",
                times.len(),
                since.elapsed().as_secs_f64()
            );
            *since = Instant::now();
            times.clear();
        }
    }

    /// Whether the GPU is drawing a background, or one waits to be drawn, that a commit
    /// is to show. (While it's off nothing takes a finished one in, so nobody waits.)
    pub fn drawing(&self) -> bool {
        self.on() && (self.drawing.is_some() || self.deferred.is_some())
    }

    /// The buffer a new background is drawn into: the one not on screen. Also
    /// whether a commit not yet flipped (with `flips_done` flipped so far) took it
    /// off screen, so it's still showing until then.
    fn draw_target(&self, flips_done: u64) -> (usize, bool) {
        let i = match (self.showing, self.previous) {
            (Some(s), _) => 1 - s,
            (None, Some(p)) => 1 - p,
            (None, None) => 0,
        };
        (i, self.previous == Some(i) && flips_done < self.previous_until)
    }

    /// Whether drawing `bg` at `scale` needs a buffer a commit not yet flipped
    /// took off screen: if so, the caller waits for that flip first.
    pub fn needs_flip_for(&self, bg: &PlaneBackground, scale: f32, flips_done: u64) -> bool {
        self.drawing.is_none() && self.holding(bg, scale).is_none() && self.draw_target(flips_done).1
    }

    /// The buffer on screen changes with commit number `flip`.
    fn show_next(&mut self, next: Option<usize>, flip: u64) {
        if next != self.showing {
            self.previous = self.showing;
            self.previous_until = flip;
            self.showing = next;
        }
    }

    /// Get the background `bg` (at `scale`, in buffers of `size`) ready for the
    /// next commit: the newest drawn, and `bg` itself submitted to the GPU to draw
    /// into the buffer not on screen, unless a buffer holds it or another draw is
    /// under way. `flips_done`: commits flipped so far. Returns whether a
    /// buffer is ready (a background, if not yet `bg`, to show).
    pub fn prepare(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        bg: &PlaneBackground,
        scale: f32,
        size: (u32, u32),
        flips_done: u64,
    ) -> Result<bool, String> {
        self.collect(target);
        if let Some(i) = self.holding(bg, scale) {
            self.next = Some(i);
            return Ok(true);
        }
        let (i, still_showing) = self.draw_target(flips_done);
        if self.drawing.is_none() && !still_showing {
            if !bg.animated() {
                // A still one is waited for, drawn once: nothing else may come to
                // show it.
                self.start_draw(card, target, bg, scale, size, i)?;
                target.wait_all()?;
                self.collect(target);
            } else {
                // Snow, or the globe's next step, comes again soon enough: drawn
                // after this iteration's commit (FramePlane::draw_deferred), so it
                // doesn't delay it.
                self.deferred = Some((bg.clone(), scale, size));
            }
        }
        self.next = self.holding(bg, scale).or(self.latest);
        Ok(self.next.is_some())
    }

    /// Submit `bg` at `scale` to the GPU to draw into buffer `i` (made `size`).
    fn start_draw(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        bg: &PlaneBackground,
        scale: f32,
        size: (u32, u32),
        i: usize,
    ) -> Result<(), String> {
        if self.latest == Some(i) {
            self.latest = self.showing;
        }
        if self.backgrounds[i].as_ref().is_some_and(|(b, _)| b.size != size)
            && let Some((old, _)) = self.backgrounds[i].take()
        {
            free(card, old);
        }
        if self.backgrounds[i].is_none() {
            self.backgrounds[i] = Some((make(card, target, size)?, None));
        }
        let (b, drawn) = self.backgrounds[i].as_mut().expect("made");
        *drawn = None;
        // The background itself, so not left out as the frame leaves it out.
        let was = target.transparent_backdrop();
        target.set_transparent_backdrop(false);
        let (_, done) = target.submit_aside(&b.view, b.size, &bg.list(), scale, bg.quad.color);
        target.set_transparent_backdrop(was);
        self.drawing = Some((i, (bg.clone(), scale), done, Instant::now()));
        Ok(())
    }

    /// Submit the draw [`FramePlane::prepare`] put off until after the commit, if
    /// it's still wanted and its buffer is free (`flips_done` commits flipped).
    pub fn draw_deferred(
        &mut self,
        card: &Card,
        target: &mut Offscreen,
        flips_done: u64,
    ) -> Result<(), String> {
        let Some((bg, scale, size)) = self.deferred.take() else { return Ok(()) };
        let (i, still_showing) = self.draw_target(flips_done);
        if !self.on() || self.holding(&bg, scale).is_some() {
            return Ok(());
        }
        if self.drawing.is_some() || still_showing {
            // Once the GPU or the flip is done: looked at again next time round.
            self.deferred = Some((bg, scale, size));
            return Ok(());
        }
        self.start_draw(card, target, &bg, scale, size, i)
    }

    /// The framebuffer the next commit shows the background in, if one's ready,
    /// and its size.
    pub fn background(&self) -> Option<Background> {
        self.backgrounds[self.next?].as_ref().map(|(b, _)| (b.fb, b.size))
    }

    /// Whether a newer background than the one on screen is ready, the frame being
    /// on its plane: a commit of the primary plane alone can show it.
    pub fn background_changes(&self) -> bool {
        self.on() && self.committed && self.next.is_some() && self.next != self.showing
    }

    /// Take in a finished draw, and say which background a commit of the primary
    /// plane alone would show, if it'd be a change: the newest, the frame being
    /// on its plane.
    pub fn newer(&mut self, target: &Offscreen) -> Option<Background> {
        if !(self.on() && self.committed) {
            return None;
        }
        self.collect(target);
        if self.latest.is_some() && self.latest != self.showing {
            self.next = self.latest;
            return self.background();
        }
        None
    }

    /// Commit number `flip`, of the primary plane alone, showed the next background.
    pub fn background_committed(&mut self, flip: u64) {
        self.show_next(self.next, flip);
    }

    /// Commit number `flip`, showing the frame over the background (`on`) or
    /// without it, succeeded.
    pub fn committed(&mut self, on: bool, flip: u64) {
        self.over = false;
        self.committed = on;
        self.show_next(if on { self.next } else { None }, flip);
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
        self.place(req, fb, (0, 0, frame.0, frame.1), (0, 0, mode.0, mode.1), FRAME_ZPOS);
        if let Some((plane, zpos, own)) = self.video {
            req.add_raw_property(plane.into(), zpos, own.max(FRAME_ZPOS + 1));
        }
    }

    /// Whether the frame can go over the video plane: there is one, and it can be moved.
    pub fn goes_over(&self) -> bool {
        self.video.is_some()
    }

    /// Add the frame plane's state to `req`: showing the `area` of `fb`, a frame of the
    /// mode's size, where it is on screen, over the video plane.
    pub fn add_over(&self, req: &mut AtomicModeReq, fb: framebuffer::Handle, area: Area) {
        let Some((video, zpos, own)) = self.video else { return };
        let under = own.max(FRAME_ZPOS);
        req.add_raw_property(video.into(), zpos, under);
        self.place(req, fb, area, area, under + 1);
    }

    /// The commit just made had the frame over the video.
    pub fn committed_over(&mut self) {
        self.over = true;
    }

    /// Add to `req` the `src` of `fb` shown at `dest`, blended over what's under `z`.
    fn place(&self, req: &mut AtomicModeReq, fb: framebuffer::Handle, src: Area, dest: Area, z: u64) {
        let v = &self.props;
        let id = self.plane.into();
        req.add_raw_property(id, v.fb, u64::from(u32::from(fb)));
        req.add_raw_property(id, v.crtc, u64::from(u32::from(self.crtc)));
        req.add_raw_property(id, v.crtc_x, u64::from(dest.0));
        req.add_raw_property(id, v.crtc_y, u64::from(dest.1));
        req.add_raw_property(id, v.crtc_w, u64::from(dest.2));
        req.add_raw_property(id, v.crtc_h, u64::from(dest.3));
        // The source is in 16.16 fixed point.
        req.add_raw_property(id, v.src_x, u64::from(src.0) << 16);
        req.add_raw_property(id, v.src_y, u64::from(src.1) << 16);
        req.add_raw_property(id, v.src_w, u64::from(src.2) << 16);
        req.add_raw_property(id, v.src_h, u64::from(src.3) << 16);
        req.add_raw_property(id, v.zpos, z);
        req.add_raw_property(id, v.blend.0, v.blend.1);
    }

    /// Let go of the background buffer and the ARGB framebuffers (the display is
    /// closing; the plane is off screen).
    pub fn close(&mut self, card: &Card) {
        self.drawing = None;
        for fb in self.alpha_fbs.drain(..).flatten() {
            let _ = card.destroy_framebuffer(fb);
        }
        for (b, _) in self.backgrounds.iter_mut().filter_map(Option::take) {
            free(card, b);
        }
    }
}
