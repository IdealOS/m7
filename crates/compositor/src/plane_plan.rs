//! Which plane shows what: every choice of what leaves a frame for a display plane
//! of its own (a video, the background, a window, a canvas or a scroll view) is
//! made here, in one place, in the order they compete for the hardware's planes.
//!
//! The hardware is behind [`Hardware`], which only answers "does this fit?" and
//! "is it ready?", so the choices run and are tested without a display: the KMS
//! backend answers for a real one, the tests with a fake.

use std::time::{Duration, Instant};

use crate::backend::Options;
use crate::damage::DamageTracker;
use crate::desktop::Desktop;
use crate::gpu_work;
use crate::overlay::{Area, Lifted, Placement};
use crate::scene::{DrawList, Layer, Rect};

/// What the planner asks of the display: whether a thing fits a plane, and to get
/// a plane's buffer ready. `Window` and `Canvas` are how the display shows a
/// window and a canvas on their planes, handed back to it with the frame.
pub trait Hardware {
    type Window: Copy;
    type Canvas;
    /// Whether a frame is still on its way to the screen.
    fn flip_pending(&self) -> bool;
    fn refresh_hz(&self) -> u32;
    fn set_full_screen(&mut self, on: bool, black: bool);
    fn video_fits(&mut self, video: &Placement) -> bool;
    fn video_fits_under(&mut self, video: &Placement, area: Area) -> bool;
    fn make_room(&mut self, video: bool, over: Option<Area>);
    fn desktop_changes(&self) -> bool;
    fn want_background_plane(&mut self, on: bool);
    fn prepare_background(&mut self, bg: Option<&crate::bg_plane::PlaneBackground>, scale: f32) -> bool;
    fn has_window_plane(&self) -> bool;
    fn prepare_window(&mut self, lifted: &Lifted, scale: f32) -> Result<(Self::Window, bool), String>;
    fn window_fits(&mut self, show: &Self::Window) -> bool;
    fn prepare_ahead(&mut self, lifted: &Lifted, scale: f32) -> Result<bool, String>;
    fn has_canvas_plane(&self) -> bool;
    fn prepare_canvas(
        &mut self,
        lift: &crate::canvas_plane::Lift,
        scale: f32,
    ) -> Result<Option<(Self::Canvas, bool)>, String>;
    /// Keep these layers' pictures uploaded while frames leave them out.
    fn hold(&mut self, layers: Vec<Layer>);
    fn transparent_backdrop(&self) -> bool;
    fn set_transparent_backdrop(&mut self, on: bool);
}

/// What a frame needs once its planes are planned: what's left to draw, what goes
/// on planes of its own, and what planning cost, for the slow-frame line.
pub struct Planned<W, C> {
    /// What's shown, less what the planes took.
    pub list: DrawList,
    /// A video on its own plane.
    pub video: Option<crate::overlay::Placement>,
    /// A window on its own plane, and whether it was drawn into the plane's buffer.
    pub lifted: Option<(W, bool)>,
    pub window: Option<W>,
    /// A canvas or a scroll view on its own plane.
    pub canvas: Option<C>,
    /// Where the scroll view's plane covers the frame.
    pub cover: Option<Rect>,
    /// The scroll view lifted, to get more of it ready once the frame is queued.
    pub scrolling: Option<crate::canvas_plane::Lift>,
    pub started: Instant,
    pub after_flip: bool,
    pub listed: Duration,
    pub work_listed: gpu_work::GpuWork,
    pub canvas_started: Instant,
    pub work_planes: gpu_work::GpuWork,
    pub canvas_time: Duration,
    pub work_canvas: gpu_work::GpuWork,
}

/// What planning remembers between frames.
pub struct Planner {
    /// The background on its plane, when snow falls there: it steps without the scene.
    pub plane_snow: Option<crate::bg_plane::PlaneBackground>,
    /// Why scrolling is drawn on the GPU, as last logged.
    scroll_why: Option<&'static str>,
    /// Why a big canvas is drawn on the GPU, as last logged.
    canvas_why: Option<&'static str>,
}

impl Default for Planner {
    fn default() -> Self {
        Planner { plane_snow: None, scroll_why: Some("nothing scrolled yet"), canvas_why: None }
    }
}

impl Planner {
    /// List what's shown and move what can go there onto planes of their own (a
    /// video, the background, a window, a canvas or scroll view): the first half
    /// of the draw stage. `planes` is whether anything may go on a plane.
    pub fn plan<H: Hardware>(
        &mut self,
        opts: &Options,
        planes: bool,
        (w, h): (u32, u32),
        desktop: &mut Desktop,
        damage: &mut DamageTracker,
        hw: &mut H,
    ) -> Planned<H::Window, H::Canvas> {
        let started = Instant::now();
        let after_flip = hw.flip_pending();
        let mut list = desktop.draw_list();
        let listed = started.elapsed();
        let work_listed = gpu_work::so_far();
        // In full screen, a video with only black round it needs none of the desktop.
        let full = desktop.is_full_screen();
        let black = full && crate::overlay::only_black(&list, (w as f32, h as f32));
        hw.set_full_screen(full, black);
        // A video nothing covers goes on its own plane and out of what's drawn. So does
        // an animation an app draws on a surface, such as a game.
        // Not while sharing, which sends what's drawn: the plane isn't in it.
        // In full screen it also may with its player's controls over it: the frame
        // then has only them, and goes over it.
        let on_plane = opts.video_plane && planes;
        let under = if on_plane && full && !black {
            crate::overlay::take_under(&mut list, 1.0, (w, h), |p, area| hw.video_fits_under(p, area))
        } else {
            None
        };
        let (video, over) = match under {
            Some((video, area)) => (Some(video), Some(area)),
            None if on_plane => {
                let drawn = desktop.moving_surfaces();
                (crate::overlay::take(&mut list, 1.0, (w, h), &drawn, |p| hw.video_fits(p)), None)
            }
            None => (None, None),
        };
        // Where that leaves the display controller too much to show, the frame
        // draws the background meanwhile.
        hw.make_room(video.is_some(), over);
        if hw.desktop_changes() {
            damage.invalidate();
        }
        // The window being dragged, or one opening or closing, goes on a plane of
        // its own while nothing covers it: drawn into the plane's buffer (once,
        // unless it changes), and out of what's drawn. One the plane can't show is
        // put back. Not with video on a plane (it may be in the window) or sharing.
        // The background on a plane under the frame (#108), drawn into its own
        // buffers at its own rate (snow too, at half size: #716) and left out
        // of the frame.
        hw.want_background_plane(desktop.background_plane());
        let photo = desktop.background_photo();
        let plane_bg =
            planes.then(|| crate::bg_plane::PlaneBackground::of(&list, (w, h), 1.0, photo)).flatten();
        let elsewhere = hw.prepare_background(plane_bg.as_ref(), 1.0);
        if elsewhere {
            crate::bg_plane::leave_out(&mut list, photo);
        }
        // Snow on its plane is cheap enough to fall at its own rate, also while
        // a window is moved, and steps without the scene (plane_snow below).
        let on_plane = plane_bg.filter(|_| elsewhere);
        // Its pictures stay uploaded while frames leave them out.
        hw.hold(on_plane.as_ref().map(|b| b.list().layers).unwrap_or_default());
        desktop.set_background_on_plane(on_plane.as_ref().map(|b| b.scale(1.0)));
        self.plane_snow = on_plane.filter(|b| b.particles.is_some());
        // So is the black round a video under the frame.
        let clear = elsewhere || over.is_some();
        if clear != hw.transparent_backdrop() {
            hw.set_transparent_backdrop(clear);
            // Each buffer redrawn whole: one cleared to transparent shows black
            // on the primary plane, one with the background hides the plane's.
            damage.invalidate();
            log::info!("kms: frames {} the background", if clear { "leave out" } else { "draw" });
        }
        let (dragged, may) = (desktop.wm.dragged(), |id| desktop.scene.animates_on_plane(id));
        let window_plane = opts.overlay_windows && video.is_none() && planes && hw.has_window_plane();
        let lifted = if window_plane {
            crate::overlay::take_window(&mut list, dragged, may, 1.0).and_then(|lifted| {
                let show = match hw.prepare_window(&lifted, 1.0) {
                    Ok((show, drawn)) if hw.window_fits(&show) => {
                        return Some((show, drawn));
                    }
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
                match hw.prepare_ahead(&ahead, 1.0) {
                    Ok(true) => {
                        let refresh = Duration::from_secs_f64(1.0 / f64::from(hw.refresh_hz().max(1)));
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
        let free = video.is_none() && planes && hw.has_canvas_plane();
        // The scroll view scrolled last goes there instead, drawn as a picture
        // taller than its view (#1240). It stays in the list: the plane covers
        // it, so nothing under it is drawn until it goes.
        let mut cover = None;
        let mut scrolling = None;
        let scrolled = desktop.scene.scrolled().filter(|_| free).and_then(|(node, scene_why)| {
            let lift = crate::canvas_plane::lift_scroll(&list, node);
            let why = lift.as_ref().err().map(|why| why.or(scene_why).unwrap_or("it isn't shown"));
            if why != self.scroll_why {
                match why {
                    Some(why) => log::info!("kms: scrolling is drawn on the GPU: {why}"),
                    None => log::info!("kms: scrolling moves a plane"),
                }
                self.scroll_why = why;
            }
            let lift = scrolling.insert(lift.ok()?);
            match hw.prepare_canvas(lift, 1.0) {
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
            if why != self.canvas_why {
                if let Some(why) = why {
                    log::info!("kms: a big canvas is drawn on the GPU: {why}");
                }
                self.canvas_why = why;
            }
            taken.ok().and_then(|lift| {
                match hw.prepare_canvas(&lift, 1.0) {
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
        Planned {
            list,
            video,
            lifted,
            window,
            canvas,
            cover,
            scrolling,
            started,
            after_flip,
            listed,
            work_listed,
            canvas_started,
            work_planes,
            canvas_time,
            work_canvas,
        }
    }
}
