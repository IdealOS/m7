//! The KMS backend's frame loop.
//!
//! One thread waits in `poll()` on the input ([`super::reader`] reads the devices, on a
//! thread of its own) and the DRM device (for page-flip events) until the frame-time
//! readout is due. Input is applied to the scene as it arrives; a frame is drawn only
//! when the scene changed. All pending input is read before drawing, so a fast drag
//! costs one frame, not one per event.
//! A stop signal ends the loop normally, so the console, cursor and buffers are put
//! back as their owners drop.
//!
//! Requests from apps arrive on the bus thread, which writes a byte to a socket
//! pair that's in the same `poll()`, so they're handled as promptly as input.
//!
//! The hardware cursor follows input at once, moved by the reader, except while the
//! pointer drags something: then it moves once a frame here, with what it drags
//! ([`crate::follow`]).
//! Each drag is measured from press to release and logged as one `drag (…):` line
//! ([`DragStats`]); so is a drag a tool injected (`--inject`), and so is each run of
//! window animations (`drag (window animation):`), from the first frame to the last.
//!
//! While the desktop sleeps ([`crate::sleep`]) the display is turned off and nothing
//! is drawn; input, the bus and sharing's devices are still served.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use super::aliases::Aliases;
use super::cec::Cec;
use super::console::{self, Console};
use super::display::{Display, RENDER_FORMAT};
use super::gpu_power::GpuPower;
use super::input::Devices;
use super::reader::Reader;
use super::share::Share;
use super::share::sink::SinkEvent;
use super::signals::Signals;
use crate::alias::{self, PxRect};
use crate::backend::{Options, Scanout, ShareOptions};
use crate::bus;
use crate::damage::DamageTracker;
use crate::desktop::Desktop;
use crate::follow::CursorFollow;
use crate::headless::Offscreen;
use crate::input::Effect;
use crate::pacing::Pacer;
use crate::render::{Alias, FrameStats, scissor};
use crate::scene::{DrawList, Rect, Rgba, Scene};
use crate::stats::{DragStats, FrameTimer, SlowFrame};
use crate::{cursor, demo, gpu_work};

/// Scanout buffers. Three let a frame render while the previous flip is pending.
const BUFFERS: usize = 3;

/// How often, at most, to log how aliases were imported and reused.
const ALIAS_REPORT: Duration = Duration::from_secs(30);

/// How often to look whether the GPU has finished drawing a background for its
/// plane (#716): a half-size snow frame takes the Pi 4 several milliseconds.
const BACKGROUND_POLL: Duration = Duration::from_millis(2);

/// Start or stop sharing to match what the user wants, tell the desktop of viewers
/// connecting (it asks the user) and leaving, and carry out the user's answers.
fn sync_share(share: &mut Option<Share>, desktop: &mut Desktop, display: &Display, opts: &ShareOptions) {
    match (desktop.share_wanted(), share.is_some()) {
        (true, false) => match Share::start(display, opts) {
            Ok(s) => {
                *share = Some(s);
                desktop.share_started(Ok(()));
            }
            Err(e) => desktop.share_started(Err(e)),
        },
        // Dropping it stops the video hardware and closes every viewer's socket.
        (false, true) => *share = None,
        _ => {}
    }
    let verdicts = desktop.take_share_verdicts();
    let Some(s) = share else { return };
    for e in s.take_events() {
        match e {
            SinkEvent::Joined { id, address } => {
                if !desktop.share_viewer_joined(id, &address) {
                    s.reject(id);
                }
            }
            SinkEvent::Left { id } => desktop.share_viewer_left(id),
        }
    }
    let now = Instant::now();
    for (id, allow) in verdicts {
        if !allow {
            s.reject(id);
        } else if let Err(e) = s.admit(id, now) {
            log::warn!("share: {e}; sharing stopped");
            *share = None;
            desktop.share_stopped(e);
            return;
        }
    }
}

pub fn run(opts: Options) -> Result<(), Box<dyn std::error::Error>> {
    // First, before wgpu starts any threads; see Signals::block.
    let signals = Signals::block()?;
    crate::memory::lock();
    let mut display = Display::open_mode(opts.card.as_deref(), BUFFERS, opts.mode)?;
    display.set_plane_limit(opts.plane_limit);
    let mode = display.size();
    let mut target = Offscreen::new(mode.0, mode.1, RENDER_FORMAT)?;
    // Render fewer pixels and let the display scale them up, if asked.
    let cpu = target.adapter.device_type == wgpu::DeviceType::Cpu;
    let want = opts.render_height.size(mode, cpu);
    if want != mode {
        match display.scale_from(want) {
            Ok(()) => target.resize(want.0, want.1),
            Err(e) => log::warn!("kms: {e}; rendering at {}x{}", mode.0, mode.1),
        }
    }
    let (w, h) = display.size();
    // Direct scanout: the GPU renders straight into the display's buffers, shared as
    // dma-bufs, with no readback or copy. Not for a CPU renderer, whose frames are in
    // ordinary memory anyway, and only where the driver can import the buffers.
    let mut scanout = None;
    // Partial frames through aliases of the scanout buffers (see crate::alias).
    let mut aliases: Option<Aliases> = None;
    if opts.scanout == Scanout::Direct || (opts.scanout == Scanout::Auto && !cpu) {
        let imported = display.export_buffers().and_then(|bufs| {
            bufs.into_iter()
                .map(|(fd, pitch)| {
                    let kept = fd.try_clone().map_err(|e| format!("dup scanout dma-buf: {e}"))?;
                    Ok((target.import_dmabuf(fd, w, h, pitch)?, kept, pitch))
                })
                .collect::<Result<Vec<_>, String>>()
        });
        match imported {
            Ok(buffers) => {
                // The offscreen texture and readback buffer go unused.
                target.resize(1, 1);
                let pitch = buffers.first().map_or(0, |b| b.2);
                let (views, fds): (Vec<_>, Vec<_>) = buffers.into_iter().map(|(v, fd, _)| (v, fd)).unzip();
                if opts.damage_alias {
                    match Aliases::new(fds, pitch, h, alias::SCREEN_CLAIM) {
                        Ok(a) => aliases = Some(a),
                        Err(e) => log::info!("kms: {e}; partial frames drawn with scissors"),
                    }
                }
                scanout = Some(views);
            }
            Err(e) if opts.scanout == Scanout::Direct => return Err(format!("direct scanout: {e}").into()),
            Err(e) => log::warn!("kms: direct scanout unavailable ({e}); copying frames instead"),
        }
    }
    let path = match (&scanout, &aliases) {
        (Some(_), Some(_)) => "direct (partial frames through aliases)",
        (Some(_), None) => "direct",
        (None, _) => "copy",
    };
    // tools/smoke-checks.ts reads the frame size from "at WxH @".
    let scaled = if (w, h) == mode { String::new() } else { format!(", scaled up to {}x{}", mode.0, mode.1) };
    log::info!(
        "kms: {} on {} at {w}x{h} @ {} Hz{scaled}; {path} scanout; adapter {} ({:?})",
        display.driver(),
        display.output_name(),
        display.refresh_hz(),
        target.adapter.name,
        target.adapter.backend,
    );
    // Screen sharing: off until the user turns it on (see `sync_share`).
    let mut share: Option<Share> = None;
    // The scanout buffer drawn last, which sharing hands to the video hardware.
    let mut front: Option<usize> = None;

    // Declared after the GPU, so it is dropped (and the console restored) before the
    // GPU is torn down: a driver that crashes in teardown (Venus under UTM did) must
    // not leave the console's keyboard off. The kernel releases the display and its
    // buffers when the process dies, whatever happens.
    let _console = match Console::mute(console::FOREGROUND) {
        Ok(c) => {
            log::info!("console: keyboard and text output off on {}", console::FOREGROUND);
            Some(c)
        }
        Err(e) => {
            log::warn!("console: {e}; keys typed into the desktop also reach the text console");
            None
        }
    };

    // Without input the desktop still draws; say why and carry on.
    let mut devices = match Devices::open("seat0") {
        Ok(devices) => Some(devices),
        Err(e) => {
            log::warn!("input: {e}; continuing without input");
            None
        }
    };
    let mut inputs = Vec::new();
    // The window keys go to, as last seen: a held key stops repeating when it changes.
    let mut key_window = None;
    if let Some(d) = &mut devices {
        d.read((w, h), &mut inputs)?; // logs the devices found at startup
    }

    // After Signals::block, so the bus thread inherits the blocked mask.
    let (mut woken, wake) = UnixStream::pair()?;
    woken.set_nonblocking(true)?;
    wake.set_nonblocking(true)?;
    let bridge = bus::connect(move || {
        // A full socket buffer already means "wake up"; nothing more to say.
        let _ = (&wake).write(&[1]);
    });

    let background = Rgba::parse(demo::BACKGROUND).expect("valid color");
    let mut desktop = Desktop::new(w as f32, h as f32);
    // Screenshots are read back from the display, where it can (writeback.rs).
    desktop.set_captures(true);
    let monitor = display.edid().as_deref().and_then(crate::monitor::Monitor::parse);
    match &monitor {
        Some(m) => log::info!("kms: {}", m.describe()),
        None => log::info!("kms: the monitor doesn't say what its colours are (no EDID)"),
    }
    desktop.set_monitor(monitor);
    desktop.set_strip_uploads(Some(crate::decode::STRIP_BYTES));
    // Surfaces drawn on the GPU (web pages) can then share their frames as dma-bufs.
    desktop.set_dmabuf_import(target.dmabuf_import);

    // A slow GPU (the Pi's) redraws an animated background less often on a big
    // screen, to leave itself time for everything else.
    let budget = crate::background::budget_for(&target.adapter.name);
    if let Some(b) = budget {
        log::info!("kms: animated backgrounds redraw at most {:.0} megapixels a second", b / 1e6);
    }
    desktop.set_animation_budget(budget);
    desktop.scene.set_dark(opts.dark);
    opts.start_buffering(&mut desktop);
    // Off unless asked for: a dev /data/session.conf adds --inject to drive the Pi
    // from tools (osctl inspect click, type, ...). The image's own session.conf never does.
    desktop.allow_injected_input(opts.inject);
    if opts.inject {
        log::warn!("inject: taking injected input from tools (--inject)");
    }
    desktop.scene.apply_all(demo::build(w as f32, h as f32, opts.windows));
    desktop.set_screen(w as f32, h as f32);
    // Sharing reads the scanout buffers, so it needs direct scanout.
    if scanout.is_some() {
        desktop.share_available(opts.share.port);
    } else {
        log::info!("share: unavailable without direct scanout");
    }
    // The cursor image on screen; it changes to resize arrows at window edges.
    let mut shown_cursor = cursor::Shape::Arrow;
    let mut timer = FrameTimer::default();
    let mut next_hud = Instant::now();
    // Only the copy path uses this; it grows to a frame's size on the first frame.
    let mut rows: Vec<u8> = Vec::new();
    // What changed since each buffer was drawn: the scanout buffers in turn, or on the
    // copy path the one offscreen texture, which always holds the last frame.
    let mut damage = DamageTracker::new(if scanout.is_some() { display.buffer_count() } else { 1 });
    let mut first = true;
    // The display is off because the desktop sleeps.
    let mut dark = false;
    // A TV on the HDMI port follows sleep over CEC (see super::cec).
    let cec = opts.cec.then(|| {
        let (card, connector) = display.connector_ids();
        Cec::start(card, connector)
    });
    // The GPU stays on while the display does (see super::gpu_power).
    let gpu_power = GpuPower::find(Path::new("/sys/class/drm"));
    let gpu_awake = |on: bool| {
        if let Some(Err(e)) = gpu_power.as_ref().map(|g| g.stay_awake(on)) {
            log::warn!("kms: {e}; the GPU sleeps between frames as it likes");
        }
    };
    gpu_awake(true);
    let mut follow = CursorFollow::new(opts.cursor_sync);
    // From here on the devices are read, and the cursor moved, on a thread of its own.
    let mut reader = Reader::start(devices, &display, desktop.seat.cursor())?;
    // When input was last read, the last page flip seen, and the drag being measured.
    let mut input_at = Instant::now();
    let mut wheel = WheelLag::default();
    let mut seen_vblank = display.last_vblank();
    let mut drag: Option<DragStats> = None;
    let mut next_alias_report = Instant::now() + ALIAS_REPORT;
    // Surfaces' dma-buf frames a newer one replaced, held until the flip that took
    // them off screen has happened (one on the video plane is read until then), as
    // (that flip's number, the frames).
    let mut held: Vec<(u64, Vec<crate::desktop::ReplacedFrame>)> = Vec::new();
    // Snow on the background plane, as last drawn there: stepped on its own.
    let mut plane_snow: Option<crate::bg_plane::PlaneBackground> = None;
    // Why a big canvas last stayed on the GPU, logged when it changes.
    let mut canvas_why: Option<&'static str> = None;
    // Why the scroll view scrolled last did, likewise.
    let mut scroll_why: Option<&'static str> = Some("nothing scrolled yet");
    // Whether scroll views may go on the canvas plane now.
    let mut scroll_plane = false;
    // Commits this second, those that drew a frame, and their costs' sum and
    // most (ms): see "busy second" below.
    let mut busy: (u32, u32, f64, f64) = (0, 0, 0.0, 0.0);
    // With late input: when the next frame is best started, the one waiting to be, and
    // when its input was read.
    let mut pacer = Pacer::new(display.refresh_hz());
    let mut start_at: Option<Instant> = None;
    let mut woke = Instant::now();
    // When the last frame drawn was handed to the display.
    let mut last_frame: Option<Instant> = None;

    loop {
        // Refresh the frame-time readout once a second; while nothing else changes
        // this is the only redraw.
        wheel.look(&display);
        let now = Instant::now();
        if now >= next_hud {
            let summary = timer.summary();
            if opts.continuous {
                log::info!("{summary}");
            }
            crate::stats::log_phases(&timer, opts.continuous);
            desktop.scene.apply(demo::hud(&summary));
            desktop.set_frame_stats(timer.stats());
            desktop.set_gpu_memory({
                let mut held = target.gpu_memory();
                held.display += display.buffer_bytes();
                for a in aliases.iter().chain(display.canvas_aliases()) {
                    let (count, claim) = a.claimed();
                    held.aliases += count;
                    held.aliases_claim += claim;
                }
                held
            });
            timer.reset_window();
            if now >= next_alias_report
                && let Some(line) = aliases.as_mut().and_then(Aliases::report)
            {
                log::info!("kms: {line}");
                next_alias_report = now + ALIAS_REPORT;
            }
            // A busy second (a pan, a drag): how many commits reached the display,
            // how many drew a frame, and what each cost from the draw list to the
            // commit, so the canvas plane compares with drawing on the GPU.
            if busy.0 >= 5 {
                log::info!(
                    "kms: busy second: {} commits ({} drew a frame), mean {:.1} ms, max {:.1} ms{}",
                    busy.0,
                    busy.1,
                    busy.2 / f64::from(busy.0),
                    busy.3,
                    wheel.take()
                );
            }
            busy = (0, 0, 0.0, 0.0);
            // A cursor that visibly trails the mouse is logged; the rest is for
            // timing it (RUST_LOG=compositor=debug).
            if let Some((line, seen)) = reader.take_lag() {
                log::log!(if seen { log::Level::Info } else { log::Level::Debug }, "kms: {line}");
            }
            // Its scroll view goes back into the frame, then its buffers go.
            if display.canvas_idle() {
                desktop.scene.rest_scroll();
            }
            if let Some(line) = display.canvas_report() {
                log::info!("kms: {line}");
            }
            next_hud = now + Duration::from_secs(1);
        }

        // Coasting scroll views, the window switcher's timeout, the clock; then
        // layout, which can change what's drawn.
        desktop.tick(display.next_vblank());
        // Big pictures go up a strip a frame, then show (#373).
        let before_uploads = gpu_work::so_far();
        let waiting = desktop.held_uploads();
        if !waiting.is_empty() {
            let done = target.upload_ahead(&waiting, crate::decode::STRIP_BYTES);
            desktop.uploaded(&done);
        }
        if let Some(b) = &bridge {
            b.send(desktop.take_outs());
        }
        let sent_ahead = gpu_work::so_far().since(before_uploads);
        desktop.relayout();
        // Drawing buffered or not (--buffered, then the setting) gives the same picture
        // but for rounding, so every scanout buffer is redrawn whole after a switch.
        // Overlapping (the display.gpu_overlap setting): a frame is handed over once
        // it's submitted, with a fence the kernel holds the flip for until the GPU has
        // drawn it (crate::frame_fence). Only where the driver makes one and the
        // display takes it: a flip without either could show it half drawn. Not while
        // a viewer watches: the video hardware reads the frame without that wait.
        // One is let in by `sync_share` below, so the wait here comes before the first
        // frame it's sent (`Share::service`).
        let watched = share.as_ref().is_some_and(Share::watched);
        let can = scanout.is_some() && target.fences_frames() && display.takes_fences();
        let overlap = desktop.gpu_overlap() && can && !watched;
        if target.skip_gpu_wait != overlap {
            target.skip_gpu_wait = overlap;
            if !overlap {
                target.wait_all()?;
            }
            log::info!(
                "kms: {}",
                if target.skip_gpu_wait {
                    "frames flip once submitted; the kernel waits for their fences"
                } else {
                    "frames flip once the GPU has drawn them"
                }
            );
        }
        if target.buffered() != desktop.buffered_windows() {
            let on = desktop.buffered_windows();
            target.set_buffered(on);
            damage.invalidate();
            log::info!(
                "kms: windows drawn {}",
                if on { "into buffers of their own" } else { "onto the screen" }
            );
        }
        target.set_buffering(desktop.buffering());
        // Text tinted by how it's drawn, or not: every buffer redrawn whole.
        if target.curve_overlay() != desktop.curve_overlay() {
            target.set_curve_overlay(desktop.curve_overlay());
            damage.invalidate();
        }
        // Night Shift's colours changed: every buffer redrawn whole, the cursor's
        // picture too, and nothing left on a plane that skips the shader (below).
        let tint = desktop.tint();
        if target.tint() != tint {
            if target.tint().is_some() != tint.is_some() {
                log::info!("kms: the screen is {}", if tint.is_some() { "tinted" } else { "not tinted" });
            }
            target.set_tint(tint);
            damage.invalidate();
            let image = cursor::bitmap(shown_cursor).tinted(tint.as_ref());
            if !first && let Err(e) = reader.show(&mut display, &image) {
                log::warn!("kms: {e}; the pointer keeps its colours");
            }
        }
        // Planes of their own: not while sharing, which sends the frame's buffer, nor
        // tinted, which the frame's shader does.
        let planes = share.is_none() && tint.is_none();
        // Asked each time: the display finds its planes with the first frame.
        let can_scroll = opts.scroll_plane && planes && display.has_canvas_plane();
        if can_scroll != scroll_plane {
            scroll_plane = can_scroll;
            desktop.scene.set_scroll_plane(can_scroll);
            log::info!(
                "kms: scroll views {} go on the canvas plane",
                if can_scroll { "can" } else { "can't" }
            );
        }
        // So is a new size for curve text (Type Lab's Curves and Atlas switch).
        if target.curve_threshold() != desktop.curve_threshold() {
            target.set_curve_threshold(desktop.curve_threshold());
            damage.invalidate();
        }
        // Asleep, the display is off and nothing is drawn (see crate::sleep). The
        // scene stays dirty meanwhile, so waking draws what changed.
        if desktop.asleep() != dark {
            dark = desktop.asleep();
            if dark {
                reader.set_off(true);
            }
            match display.set_power(!dark) {
                Ok(()) => log::info!("kms: display {}", if dark { "off" } else { "on" }),
                Err(e) => log::warn!("kms: {e}; drawing {} anyway", if dark { "stops" } else { "starts" }),
            }
            if !dark {
                reader.set_off(false);
            }
            gpu_awake(!dark);
            // A TV follows over HDMI-CEC: standby, or on and switched to us.
            if let Some(c) = &cec {
                if dark { c.standby() } else { c.wake() }
            }
        }
        follow_drag(measured(&desktop), &mut drag, display.refresh_hz());
        let mut drew = false;
        // Late input: something changed, but its frame would only wait for its vblank,
        // so it waits here first, where what happens meanwhile can still get into it.
        // Not the first frame, nor while sharing, which has a pace of its own.
        let paced = desktop.late_input() && !opts.continuous && !first && share.is_none();
        let had_waited = start_at.take().is_some();
        let vblank = paced
            .then(|| pacer.target(Instant::now(), display.last_vblank(), display.flip_pending()))
            .flatten();
        if !dark && desktop.scene.is_dirty() {
            start_at = vblank.and_then(|t| pacer.start(t)).filter(|&at| at > Instant::now());
        }
        if !dark && start_at.is_none() && (desktop.scene.is_dirty() || opts.continuous) {
            let started = Instant::now();
            let after_flip = display.flip_pending();
            let mut list = desktop.draw_list();
            let listed = started.elapsed();
            let work_listed = gpu_work::so_far();
            // In full screen, a video with only black round it needs none of the desktop.
            let full = desktop.is_full_screen();
            let black = full && crate::overlay::only_black(&list, (w as f32, h as f32));
            display.set_full_screen(full, black);
            // A video nothing covers goes on its own plane and out of what's drawn.
            // Not while sharing, which sends what's drawn: the plane isn't in it.
            // In full screen it also may with its player's controls over it: the frame
            // then has only them, and goes over it.
            let on_plane = opts.video_plane && planes;
            let under = if on_plane && full && !black {
                crate::overlay::take_under(&mut list, 1.0, (w, h), |p, area| {
                    display.video_fits_under(p, area)
                })
            } else {
                None
            };
            let (video, over) = match under {
                Some((video, area)) => (Some(video), Some(area)),
                None if on_plane => {
                    (crate::overlay::take(&mut list, 1.0, (w, h), |p| display.video_fits(p)), None)
                }
                None => (None, None),
            };
            // Where that leaves the display controller too much to show, the frame
            // draws the background meanwhile.
            display.make_room(video.is_some(), over);
            if display.desktop_changes() {
                damage.invalidate();
            }
            // The window being dragged, or one opening or closing, goes on a plane of
            // its own while nothing covers it: drawn into the plane's buffer (once,
            // unless it changes), and out of what's drawn. One the plane can't show is
            // put back. Not with video on a plane (it may be in the window) or sharing.
            // The background on a plane under the frame (#108), drawn into its own
            // buffers at its own rate (snow too, at half size: #716) and left out
            // of the frame.
            display.want_background_plane(desktop.background_plane());
            let photo = desktop.background_photo();
            let plane_bg =
                planes.then(|| crate::bg_plane::PlaneBackground::of(&list, (w, h), 1.0, photo)).flatten();
            let elsewhere = display.prepare_background(&mut target, plane_bg.as_ref(), 1.0);
            if elsewhere {
                crate::bg_plane::leave_out(&mut list, photo);
            }
            // Snow on its plane is cheap enough to fall at its own rate, also while
            // a window is moved, and steps without the scene (plane_snow below).
            let on_plane = plane_bg.filter(|_| elsewhere);
            // Its pictures stay uploaded while frames leave them out.
            target.hold(on_plane.as_ref().map(|b| b.list().layers).unwrap_or_default());
            desktop.set_background_on_plane(on_plane.as_ref().map(|b| b.scale(1.0)));
            plane_snow = on_plane.filter(|b| b.particles.is_some());
            // So is the black round a video under the frame.
            let clear = elsewhere || over.is_some();
            if clear != target.transparent_backdrop() {
                target.set_transparent_backdrop(clear);
                // Each buffer redrawn whole: one cleared to transparent shows black
                // on the primary plane, one with the background hides the plane's.
                damage.invalidate();
                log::info!("kms: frames {} the background", if clear { "leave out" } else { "draw" });
            }
            let (dragged, may) = (desktop.wm.dragged(), |id| desktop.scene.animates_on_plane(id));
            let window_plane =
                opts.overlay_windows && video.is_none() && planes && display.has_window_plane();
            let lifted = if window_plane {
                crate::overlay::take_window(&mut list, dragged, may, 1.0).and_then(|lifted| {
                    let show = match display.prepare_window(&mut target, &lifted, 1.0) {
                        Ok((show, drawn)) if display.window_fits(&show) => return Some((show, drawn)),
                        Ok(_) => None,
                        Err(e) => {
                            log::warn!("kms: {e}; the window is drawn on the GPU");
                            None
                        }
                    };
                    lifted.restore(&mut list);
                    show
                })
            } else {
                None
            };
            // With the plane free, a window about to open is drawn into its buffer now,
            // while it's invisible, and its animation goes on from there (#380). If
            // the plane won't have it, it opens as it would have.
            if lifted.is_none() && window_plane {
                let about = |id| desktop.scene.about_to_open(id);
                if let Some(ahead) = crate::overlay::take_ahead(&mut list, about, 1.0) {
                    match display.prepare_ahead(&mut target, &ahead, 1.0) {
                        Ok(true) => {
                            let refresh =
                                Duration::from_secs_f64(1.0 / f64::from(display.refresh_hz().max(1)));
                            desktop.scene.drawn_ahead(ahead.window, refresh, refresh);
                        }
                        Ok(false) => ahead.restore(&mut list),
                        Err(e) => {
                            log::warn!("kms: {e}; the window opens on the GPU");
                            ahead.restore(&mut list);
                        }
                    }
                }
            }
            let window = lifted.map(|(show, _)| show);
            // A canvas with many children nothing covers goes on a plane of its own:
            // drawn into a buffer bigger than its view, panned by moving the plane's
            // source and scaled up while a pinch zooms in, with only the strips
            // coming into view and children that changed drawn. Zooming out, or
            // one the plane can't show, is drawn on the GPU (#97). Not with video
            // on a plane, or sharing.
            let (canvas_started, work_planes) = (Instant::now(), gpu_work::so_far());
            let free = video.is_none() && planes && display.has_canvas_plane();
            // The scroll view scrolled last goes there instead, drawn as a picture
            // taller than its view (#1240). It stays in the list: the plane covers
            // it, so nothing under it is drawn until it goes.
            let mut cover = None;
            let mut scrolling = None;
            let scrolled = desktop.scene.scrolled().filter(|_| free).and_then(|(node, scene_why)| {
                let lift = crate::scroll_plane::lift(&list, node);
                let why = lift.as_ref().err().map(|why| why.or(scene_why).unwrap_or("it isn't shown"));
                if why != scroll_why {
                    match why {
                        Some(why) => log::info!("kms: scrolling is drawn on the GPU: {why}"),
                        None => log::info!("kms: scrolling moves a plane"),
                    }
                    scroll_why = why;
                }
                let lift = scrolling.insert(lift.ok()?);
                match display.prepare_canvas(&mut target, lift, 1.0) {
                    Ok(Some((show, _))) => {
                        cover = Some(lift.inner);
                        Some(show)
                    }
                    Ok(None) => None,
                    Err(e) => {
                        log::warn!("kms: {e}; scrolling is drawn on the GPU");
                        None
                    }
                }
            });
            let canvas = if scrolled.is_some() {
                scrolled
            } else if opts.canvas_plane && free {
                let taken = crate::canvas_plane::take_or_why(&mut list, 1.0);
                let why = taken.as_ref().err().copied().flatten();
                if why != canvas_why {
                    if let Some(why) = why {
                        log::info!("kms: a big canvas is drawn on the GPU: {why}");
                    }
                    canvas_why = why;
                }
                taken.ok().and_then(|lift| {
                    match display.prepare_canvas(&mut target, &lift, 1.0) {
                        Ok(Some((show, _))) => return Some(show),
                        Ok(None) => {}
                        Err(e) => log::warn!("kms: {e}; the canvas is drawn on the GPU"),
                    }
                    lift.restore(&mut list);
                    None
                })
            } else {
                None
            };
            let (canvas_time, work_canvas) = (canvas_started.elapsed(), gpu_work::so_far());
            // A different frame on the plane, for the readout.
            let new_video = video.is_some() && display.video_changes(video.as_ref());
            let screen = (w as f32, h as f32);
            let changed = damage.next_frame_under(&list, screen, cover);
            // A change that draws nothing different (an app re-setting a value) costs
            // no frame. --continuous measures full redraws, so it always draws them.
            if opts.continuous || !changed.as_ref().is_some_and(Vec::is_empty) {
                let buffer = if scanout.is_some() { display.back_index() } else { 0 };
                let region = if opts.continuous { None } else { damage.region_for(buffer, screen) };
                let region = region.as_deref();
                let screen_area = f64::from(screen.0 * screen.1);
                let redrawn = region.map_or(1.0, |rects| {
                    rects.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>().min(screen_area) / screen_area
                });
                // The video hardware may still be reading this buffer from an
                // earlier frame.
                if let Some(s) = &mut share
                    && let Err(e) = s.release(buffer)
                {
                    log::warn!("share: {e}; sharing stopped");
                    share = None;
                    desktop.share_stopped(e);
                }
                let stats = if let Some(views) = &scanout {
                    // Three buffers: the back one is never on screen or pending.
                    draw_direct(
                        &mut target,
                        &views[buffer],
                        &mut aliases,
                        buffer,
                        (w, h),
                        &list,
                        background,
                        region,
                    )?
                } else {
                    rows.clear();
                    let stats =
                        target.render(&list, 1.0, background, region, |r| rows.extend_from_slice(r))?;
                    display.copy_into_back(&rows)?;
                    stats
                };
                damage.drew(buffer);
                // The window's fence last: what waking the GPU takes went by while the
                // frame was encoded, or was spent getting the frame's.
                let fence_started = Instant::now();
                display.take_window_fence(&mut target)?;
                let window_fence = fence_started.elapsed();
                desktop.set_buffer_bytes(target.buffer_bytes_by_root());
                // Drawing, plus readback and copy on the copy path: a frame's cost.
                let cost = started.elapsed();
                let known = !after_flip || display.still_flipping();
                if cost >= SLOW {
                    let t = &target.timing;
                    let slow = SlowFrame {
                        cost,
                        during: measured(&desktop),
                        idle: last_frame.map(|at| started.saturating_duration_since(at)),
                        redrawn,
                        ahead: sent_ahead,
                        list: listed,
                        planes: canvas_started.duration_since(started).saturating_sub(listed),
                        planes_work: work_planes.since(work_listed),
                        canvas: canvas_time,
                        canvas_work: work_canvas.since(work_planes),
                        encode: t.encode,
                        shape: stats.shape,
                        glyphs: stats.glyphs,
                        work: t.work,
                        gpu: t.gpu + window_fence,
                        fence: t.fence + window_fence,
                    };
                    log::info!("kms: {slow}");
                }
                desktop.set_soft(stats.soft > 0);
                timer.record(cost, stats.quads, stats.texts);
                desktop.drew_frame(started, cost);
                // This waits for the last frame's flip first, so that one was shown.
                let fence = target.take_fence();
                display.flip_with_planes(video.as_ref(), window.as_ref(), canvas.as_ref(), fence)?;
                wheel.look(&display);
                wheel.queued(&display);
                last_frame = Some(Instant::now());
                let took = ms(started.elapsed());
                busy = (busy.0 + 1, busy.1 + 1, busy.2 + took, busy.3.max(took));
                if new_video {
                    timer.record_video_frame();
                }
                front = Some(buffer);
                if let Some(s) = &mut share {
                    s.drew();
                }
                note_vblank(&display, &mut seen_vblank, &mut drag, &mut pacer, &reader);
                // From when its input was read, which is laid out before it's drawn.
                let began = woke.min(started);
                pacer.queued(known.then(|| cost + (started - began)), vblank, had_waited);
                if let Some(d) = &mut drag {
                    if had_waited {
                        d.waited();
                    }
                    d.queued(cost, desktop.seat.cursor(), input_at);
                    let t = &target.timing;
                    d.drew(listed, t.encode, t.work.submits.time, t.gpu, redrawn);
                    if let Some((_, drawn)) = lifted {
                        d.on_plane(drawn);
                    }
                }
                drew = true;
            } else if display.window_changes(window.as_ref())
                || display.canvas_changes(canvas.as_ref())
                || display.background_changes()
            {
                // Only the planes changed: the window moved or faded on its plane,
                // a canvas panned on its own, or a newer background is ready on its
                // own, nothing to draw.
                // Its cost is getting the planes ready: the commit waits for the last flip.
                // So may testing what a plane can show, in the driver: then it isn't known.
                display.take_window_fence(&mut target)?;
                let cost = started.elapsed();
                let known = !after_flip || display.still_flipping();
                let committed = display.show_planes(video.as_ref(), window.as_ref(), canvas.as_ref())?;
                wheel.look(&display);
                if committed {
                    wheel.queued(&display);
                    let took = ms(started.elapsed());
                    busy = (busy.0 + 1, busy.1, busy.2 + took, busy.3.max(took));
                }
                if new_video {
                    timer.record_video_frame();
                }
                note_vblank(&display, &mut seen_vblank, &mut drag, &mut pacer, &reader);
                if committed {
                    let began = woke.min(started);
                    pacer.queued(known.then(|| cost + (started - began)), vblank, had_waited);
                }
                // A frame of the drag all the same: its cost is lifting the window.
                if let Some(d) = &mut drag {
                    if had_waited {
                        d.waited();
                    }
                    d.queued(started.elapsed(), desktop.seat.cursor(), input_at);
                    if let Some((_, drawn)) = lifted {
                        d.on_plane(drawn);
                    }
                }
            } else if display.show_video(video.as_ref())? && new_video {
                // Only the video changed: a new frame on its plane, nothing drawn.
                timer.record_video_frame();
            }
            // Now that this step is on its way to the screen, some of what later ones
            // need, so none of them has much to draw.
            if let Some(lift) = scrolling
                && let Err(e) = display.ready_canvas(&mut target, &lift, 1.0)
            {
                log::warn!("kms: {e}; scrolling is drawn on the GPU");
            }
            desktop.scene.clear_dirty();
            if first && drew {
                // tools/qemu-smoke.ts waits for this line before capturing the display.
                log::info!("kms: first frame on screen");
                first = false;
                // The cursor needs the CRTC that the first flip set up.
                match reader.show(&mut display, &cursor::bitmap(shown_cursor).tinted(tint.as_ref())) {
                    Ok(()) => {}
                    Err(e) => log::warn!("kms: {e}; the pointer will be invisible"),
                }
            }
        }
        // A snow step on its plane, with nothing else changed: drawn there alone,
        // no draw list or frame. Should the plane go, the frame draws it again.
        if !dark
            && !desktop.scene.is_dirty()
            && let Some(bg) = plane_snow.as_mut()
            && let Some(p) = desktop.plane_particles()
            && bg.particles != Some(p)
        {
            bg.particles = Some(p);
            display.want_background_plane(desktop.background_plane());
            if !display.prepare_background(&mut target, Some(bg), 1.0) {
                plane_snow = None;
                desktop.set_background_on_plane(None);
                desktop.scene.mark_dirty();
            }
        }
        // A background the GPU finished drawing since, shown on its own; then
        // the next snow step, put off until this iteration's commit was made.
        if !dark && !drew {
            let started = Instant::now();
            if display.show_background(&target)? {
                desktop.drew_frame(started, started.elapsed());
            }
        }
        display.draw_background(&mut target);
        // Screenshots asked for since, now what they show is on its way to the screen.
        // Where it can't be read back (or is off), they're drawn offscreen.
        // (A frame that waits to start isn't yet.)
        let shots = if start_at.is_none() { desktop.take_shots() } else { Vec::new() };
        for shot in shots {
            let image = if dark || first { Err("nothing is on screen".into()) } else { display.capture() };
            if let Err(e) = &image {
                log::info!("kms: the screenshot is drawn offscreen: {e}");
            }
            desktop.finish_shot(shot, image.ok());
        }
        // During a drag the cursor waited for this frame, which shows where the
        // pointer is now (or there was nothing new to draw).
        if !dark && start_at.is_none() && follow.frame() {
            reader.put(desktop.seat.cursor());
            reader.hand_over(desktop.seat.cursor(), !follow.waits(desktop.holding().is_some()));
        }
        // Hand the frame just drawn to the video hardware, and send on what it coded.
        if let Some(s) = &mut share
            && let Err(e) = s.service(front, Instant::now())
        {
            log::warn!("share: {e}; sharing stopped");
            share = None;
            desktop.share_stopped(e);
        }
        // Start or stop sharing as the user asked, and pass viewers to the prompt.
        if scanout.is_some() {
            sync_share(&mut share, &mut desktop, &display, &opts.share);
        }

        // What getting this frame ready cost on the CPU, drawn or not (input and
        // ticks lay out too), for the once-a-second phase line.
        timer.record_phases(desktop.take_phases());

        // A dma-buf a surface has replaced goes back once the last flip queued is done
        // (the GPU has then drawn every frame that read it): now, if it is, not after
        // the next wake, so the service can draw on.
        let (queued, done) = display.flips();
        held.push((queued, desktop.take_replaced()));
        let (free, kept): (Vec<_>, Vec<_>) = held.drain(..).partition(|(flip, _)| *flip <= done);
        held = kept;
        desktop.release_frames(free.into_iter().flat_map(|(_, frames)| frames).collect());
        if let Some(b) = &bridge {
            b.send(desktop.take_outs());
        }

        // Sleep until input, a page flip, the readout, the video hardware or a frame
        // due to be shared, unless there is more to draw.
        let timeout = if let Some(at) = start_at {
            // Nor is there anything else to do before then that a wake doesn't bring.
            at.saturating_duration_since(Instant::now())
        } else if !dark && (desktop.scene.is_dirty() || opts.continuous) {
            Duration::ZERO
        } else {
            let now = Instant::now();
            let mut wake = next_hud.min(desktop.next_wake(now));
            // A held key's next repeat.
            if let Some(at) = reader.with(|d| d.next_repeat()).flatten() {
                wake = wake.min(at);
            }
            if let Some(at) = share.as_ref().and_then(|s| s.next_wake(front, now)) {
                wake = wake.min(at);
            }
            // The GPU drawing a background: shown once it's done (a flip pending
            // wakes this anyway).
            if display.background_drawing() {
                wake = wake.min(now + BACKGROUND_POLL);
            }
            wake.saturating_duration_since(now)
        };
        let flip_fd = display.flip_pending().then(|| display.fd());
        let share_fds = share.as_ref().map(Share::poll_fds).unwrap_or_default();
        // While something is dragged the cursor moves with the frame, so its input can
        // wait with a frame that does: read all at once, not laid out move by move.
        let unread = start_at.filter(|_| desktop.holding().is_some());
        let mut ready = wait(
            unread.is_none().then_some(reader.fd()),
            flip_fd,
            signals.fd(),
            woken.as_fd(),
            share_fds,
            timeout,
        )?;
        woke = Instant::now();
        ready.input |= unread.is_some_and(|at| at <= woke);
        if ready.stop
            && let Some(name) = signals.take()
        {
            log::info!("kms: stopping on {name}");
            return Ok(());
        }
        if ready.display {
            display.dispatch_events()?;
            note_vblank(&display, &mut seen_vblank, &mut drag, &mut pacer, &reader);
        }
        let repeat_due = reader.with(|d| d.next_repeat()).flatten().is_some_and(|at| at <= Instant::now());
        if ready.input || repeat_due {
            // An app may have opened or closed a window since the last input.
            if desktop.key_window() != key_window {
                key_window = desktop.key_window();
                reader.with(Devices::stop_repeat);
            }
            if ready.input {
                reader.take(&mut inputs)?;
                if let Some(connected) = reader.with(Devices::take_connected).flatten() {
                    let outs = desktop.set_devices(connected);
                    if let Some(b) = &bridge {
                        b.send(outs);
                    }
                    reader.with(|d| d.set_pads(desktop.pads()));
                }
            }
            reader.with(|d| d.repeat(Instant::now(), &mut inputs));
            input_at = Instant::now();
            desktop.seat.coalesce(&mut inputs);
            crate::input::merge_scrolls(&mut inputs);
            if inputs.iter().any(|i| matches!(i, crate::input::Input::Scroll { .. })) {
                wheel.turned(input_at);
            }
            for input in inputs.drain(..) {
                let took = Instant::now();
                let (effect, outs) = desktop.input(input);
                slow("input", took);
                if let Some(b) = &bridge {
                    b.send(outs);
                }
                follow.input(effect.cursor_moved, desktop.holding().is_some());
                follow_drag(measured(&desktop), &mut drag, display.refresh_hz());
                report(&effect, &desktop.scene);
            }
            let holding = desktop.holding().is_some();
            reader.hand_over(desktop.seat.cursor(), !follow.waits(holding));
            reader.handled(holding);
            // A key opening, closing or raising a window, or a click on another,
            // ends the repeats: they'd go where the key wasn't pressed.
            let window = desktop.key_window();
            if window != key_window {
                key_window = window;
                reader.with(Devices::stop_repeat);
            }
            // Nor does a key repeat that's held for an action.
            if reader.with(|d| d.repeating()).flatten().is_some_and(|key| desktop.holds(key)) {
                reader.with(Devices::stop_repeat);
            }
        }
        if ready.wake {
            let mut sink = [0u8; 256];
            while matches!(woken.read(&mut sink), Ok(n) if n > 0) {}
            if let Some(b) = &bridge {
                let cursor = desktop.seat.cursor();
                // For a few milliseconds only, and then the rest after input and the
                // frame have had their turn: `drain` wakes this loop again (#1430).
                b.drain(crate::bus::CALL_BUDGET, |call| {
                    let took = Instant::now();
                    b.send(desktop.call(call));
                    slow("a call", took);
                });
                reader.with(|d| {
                    d.set_caps_lock_control(desktop.caps_lock_control());
                    let (delay, rate) = desktop.key_repeat();
                    d.set_key_repeat(delay, rate);
                    d.set_pointer_motion(desktop.pointer_motion());
                    d.set_pads(desktop.pads());
                });
                // Another computer in control moved the pointer, or a tool did (--inject):
                // shown and measured as input read here is.
                let moved = desktop.seat.cursor() != cursor;
                if moved {
                    input_at = Instant::now();
                }
                let holding = desktop.holding().is_some();
                follow.input(moved, holding);
                reader.hand_over(desktop.seat.cursor(), !follow.waits(holding));
                follow_drag(measured(&desktop), &mut drag, display.refresh_hz());
            }
        }
        // Input changes it, and so do calls, which move the pointer too.
        let shape = desktop.cursor_shape();
        if shape != shown_cursor && !first {
            if let Err(e) = reader.show(&mut display, &cursor::bitmap(shape).tinted(tint.as_ref())) {
                log::warn!("kms: {e}; keeping the old pointer image");
            }
            shown_cursor = shape;
        }
    }
}

/// A frame, input or call that took this long is logged, with where the time
/// went: one that stalls the screen this long is worth finding.
const SLOW: Duration = Duration::from_millis(50);

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Log handling `what` if it took [`SLOW`] or longer since `started`.
fn slow(what: &str, started: Instant) {
    let took = started.elapsed();
    if took >= SLOW {
        log::info!("kms: slow {what}, {:.0} ms", ms(took));
    }
}

/// What to measure as a drag: something held, or else a window opening, closing,
/// minimizing or restoring.
fn measured(desktop: &Desktop) -> Option<&'static str> {
    desktop.holding().or_else(|| desktop.scene.windows_animating().then_some("window animation"))
}

/// Start measuring a drag when something is held, and log how it looked on screen
/// when it's let go.
fn follow_drag(holding: Option<&'static str>, drag: &mut Option<DragStats>, refresh_hz: u32) {
    match (holding, &drag) {
        (Some(what), None) => *drag = Some(DragStats::new(what, refresh_hz)),
        (None, Some(_)) => {
            if let Some(line) = drag.take().and_then(|d| d.summary()) {
                log::info!("{line}");
            }
        }
        _ => {}
    }
}

/// Draw `list` into scanout buffer `buffer` (`view`), within `region` (`None` for a
/// whole frame). A partial frame goes through `aliases` of the buffer, if on, each
/// damaged rectangle rounded out to one that can be imported; if that leaves most of
/// the screen, it's a whole frame, which clears where a partial frame would load.
/// If an alias can't be imported, aliases go off (said once) and partial frames are
/// drawn with scissors on the whole buffer.
#[allow(clippy::too_many_arguments)]
fn draw_direct(
    target: &mut Offscreen,
    view: &wgpu::TextureView,
    aliases: &mut Option<Aliases>,
    buffer: usize,
    size: (u32, u32),
    list: &DrawList,
    background: Rgba,
    region: Option<&[Rect]>,
) -> Result<FrameStats, String> {
    let (Some(rects), Some(a)) = (region, aliases.as_mut()) else {
        return target.render_to(view, size, list, 1.0, background, region);
    };
    let scissors: Vec<PxRect> = rects.iter().filter_map(|r| scissor(*r, 1.0, size)).collect();
    let Some(rects) = alias::plan(&scissors, size) else {
        return target.render_to(view, size, list, 1.0, background, None);
    };
    match a.views(target, buffer, &rects) {
        Ok(views) => {
            let through: Vec<Alias> =
                rects.iter().zip(&views).map(|(&rect, view)| Alias { rect, view }).collect();
            target.render_aliased(&through, size, list, 1.0, background)
        }
        // One frame with scissors; aliases go off only if they keep failing.
        Err(e) => {
            if a.failed() {
                log::warn!("kms: {e}; partial frames drawn with scissors from now on");
                *aliases = None;
            } else {
                log::warn!("kms: {e}; this frame drawn with scissors");
            }
            target.render_to(view, size, list, 1.0, background, region)
        }
    }
}

/// How long after the wheel turned the screen showed it: until the flip of the first
/// commit after it, so the GPU's work counts whether or not the commit waited for it.
#[derive(Default)]
struct WheelLag {
    /// When it turned, if nothing has been committed since.
    turned: Option<Instant>,
    /// Those committed: the flip each waits for.
    waiting: Vec<(u64, Instant)>,
    /// This second's: how many, their sum and the most (ms).
    seen: (u32, f64, f64),
}

impl WheelLag {
    fn turned(&mut self, at: Instant) {
        self.turned.get_or_insert(at);
    }

    /// A commit was just queued.
    fn queued(&mut self, display: &Display) {
        self.waiting.extend(self.turned.take().map(|at| (display.flips().0, at)));
    }

    /// Time those whose flip has happened, before the next one can.
    fn look(&mut self, display: &Display) {
        let (done, Some(vblank)) = (display.flips().1, display.last_vblank()) else { return };
        let seen = &mut self.seen;
        self.waiting.retain(|&(flip, at)| {
            if flip <= done {
                let took = ms(vblank.saturating_duration_since(at));
                *seen = (seen.0 + 1, seen.1 + took, seen.2.max(took));
            }
            flip > done
        });
    }

    /// The end of the busy second's line, if the wheel turned in it.
    fn take(&mut self) -> String {
        let (n, sum, most) = std::mem::take(&mut self.seen);
        if n == 0 {
            return String::new();
        }
        format!("; {n} wheel steps on screen after mean {:.1} ms, max {most:.1} ms", sum / f64::from(n))
    }
}

/// If a page flip reached the screen since the last look, tell the pacer, and the drag
/// being measured, with the cursor where it was then.
fn note_vblank(
    display: &Display,
    seen: &mut Option<Instant>,
    drag: &mut Option<DragStats>,
    pacer: &mut Pacer,
    reader: &Reader,
) {
    let now = display.last_vblank();
    if now != *seen {
        *seen = now;
        let missed = now.is_some_and(|vblank| pacer.shown(vblank));
        if let (Some(d), Some(vblank)) = (drag.as_mut(), now) {
            d.shown(vblank, reader.shown());
            if missed {
                d.missed();
            }
        }
    }
}

/// Log the window actions one input finished.
fn report(effect: &Effect, scene: &Scene) {
    // One line per finished action, not per motion; tools/smoke-checks.ts reads these.
    if let Some(id) = effect.dropped
        && let Some(r) = scene.local_rect(id)
    {
        log::info!("wm: dropped window {id} at ({}, {})", r.x, r.y);
    }
    if let Some(id) = effect.raised {
        log::info!("wm: raised window {id} from the keyboard");
    }
}

struct Ready {
    input: bool,
    display: bool,
    stop: bool,
    wake: bool,
}

/// `poll()` the input and DRM fds (either may be absent), the stop-signal fd, the
/// bus thread's wake-up socket and screen sharing's fds for up to `timeout`.
/// Sharing looks at its own devices on every pass, so only waking for them matters.
fn wait(
    input: Option<BorrowedFd>,
    display: Option<BorrowedFd>,
    stop: BorrowedFd,
    wake: BorrowedFd,
    share: Vec<libc::pollfd>,
    timeout: Duration,
) -> Result<Ready, String> {
    // poll() skips entries with a negative fd.
    let entry = |fd: Option<BorrowedFd>| libc::pollfd {
        fd: fd.map_or(-1, |f| f.as_raw_fd()),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = vec![entry(input), entry(display), entry(Some(stop)), entry(Some(wake))];
    fds.extend(share);
    // Round up, so a wait shorter than a millisecond doesn't spin.
    let ms = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
    // SAFETY: `fds` is a valid array of pollfd structs for the whole call.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(Ready { input: false, display: false, stop: false, wake: false });
        }
        return Err(format!("poll: {e}"));
    }
    let readable = |p: &libc::pollfd| p.revents & libc::POLLIN != 0;
    Ok(Ready {
        input: readable(&fds[0]),
        display: readable(&fds[1]),
        stop: readable(&fds[2]),
        wake: readable(&fds[3]),
    })
}
