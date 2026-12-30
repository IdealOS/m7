//! Which plane shows what (see [`crate::plane_plan`]): the planner's choices for a
//! set of scenes, with a display that only says what it has and what fits.

use super::canvas_plane::big_canvas;
use super::scroll_plane::{big_window, tiles, wheel};
use super::*;
use crate::backend::Options;
use crate::damage::DamageTracker;
use crate::overlay::{Area, Lifted, Placement};
use crate::plane_plan::{Hardware, Planned, Planner};
use crate::scene::Layer;

const SCREEN: (u32, u32) = (1280, 800);

/// A display with a window plane and a canvas plane that show whatever they're given.
struct Fake {
    window_plane: bool,
    canvas_plane: bool,
    /// Whether the window plane can show the window it's asked to.
    window_fits: bool,
    /// Whether the canvas plane's picture gets ready.
    canvas_ready: bool,
    /// Whether the background goes on its plane.
    background: bool,
    backdrop: bool,
    /// What it was asked to get ready, in order.
    asked: Vec<&'static str>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            window_plane: true,
            canvas_plane: true,
            window_fits: true,
            canvas_ready: true,
            background: false,
            backdrop: false,
            asked: Vec::new(),
        }
    }
}

impl Hardware for Fake {
    /// Where the window shows.
    type Window = Rect;
    /// Where the canvas or scroll view shows.
    type Canvas = Rect;
    fn flip_pending(&self) -> bool {
        false
    }
    fn refresh_hz(&self) -> u32 {
        60
    }
    fn set_full_screen(&mut self, _: bool, _: bool) {}
    fn video_fits(&mut self, _: &Placement) -> bool {
        true
    }
    fn video_fits_under(&mut self, _: &Placement, _: Area) -> bool {
        true
    }
    fn make_room(&mut self, _: bool, _: Option<Area>) {}
    fn desktop_changes(&self) -> bool {
        false
    }
    fn want_background_plane(&mut self, _: bool) {}
    fn prepare_background(&mut self, bg: Option<&crate::bg_plane::PlaneBackground>, _: f32) -> bool {
        self.background && bg.is_some()
    }
    fn has_window_plane(&self) -> bool {
        self.window_plane
    }
    fn prepare_window(&mut self, lifted: &Lifted, _: f32) -> Result<(Rect, bool), String> {
        self.asked.push("window");
        Ok((lifted.dest, true))
    }
    fn window_fits(&mut self, _: &Rect) -> bool {
        self.window_fits
    }
    fn prepare_ahead(&mut self, _: &Lifted, _: f32) -> Result<bool, String> {
        self.asked.push("ahead");
        Ok(true)
    }
    fn has_canvas_plane(&self) -> bool {
        self.canvas_plane
    }
    fn prepare_canvas(
        &mut self,
        lift: &crate::canvas_plane::Lift,
        _: f32,
    ) -> Result<Option<(Rect, bool)>, String> {
        self.asked.push(if lift.whole { "scroll" } else { "canvas" });
        Ok(self.canvas_ready.then_some((lift.inner, true)))
    }
    fn hold(&mut self, _: Vec<Layer>) {}
    fn transparent_backdrop(&self) -> bool {
        self.backdrop
    }
    fn set_transparent_backdrop(&mut self, on: bool) {
        self.backdrop = on;
    }
}

/// One frame planned for `d` on `hw`: `planes` is false while sharing.
fn plan(d: &mut Desktop, hw: &mut Fake, planes: bool) -> Planned<Rect, Rect> {
    d.relayout();
    let mut damage = DamageTracker::new(1);
    Planner::default().plan(&Options::default(), planes, SCREEN, d, &mut damage, hw)
}

/// What the frame draws when nothing is on a plane.
fn all(d: &mut Desktop) -> usize {
    d.relayout();
    d.draw_list().layers.len()
}

/// Take hold of `window`'s title bar and move it a little: it's being dragged.
fn hold_title(d: &mut Desktop, window: u64) {
    let frame = d.apps.frame_of(window).unwrap();
    d.relayout();
    let r = d.scene.screen_rects()[&frame].0;
    press_at(d, (r.x + r.w / 2.0, r.y + 10.0));
    move_to(d, (r.x + r.w / 2.0 + 20.0, r.y + 30.0));
    assert_eq!(d.wm.dragged(), Some(frame), "the title bar took the drag");
}

#[test]
fn a_still_desktop_puts_nothing_on_a_plane() {
    let mut d = desk();
    open(&mut d, 7, json!([]));
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    let p = plan(&mut d, &mut hw, true);
    assert!(p.video.is_none() && p.window.is_none() && p.canvas.is_none() && p.cover.is_none());
    assert_eq!(p.list.layers.len(), whole, "the frame draws everything");
    assert_eq!(hw.asked, Vec::<&str>::new());
}

#[test]
fn a_dragged_window_goes_on_the_window_plane_and_out_of_the_frame() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    hold_title(&mut d, w);
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    let p = plan(&mut d, &mut hw, true);
    assert!(p.window.is_some(), "on its plane");
    assert_eq!(p.lifted.map(|(show, drawn)| (Some(show), drawn)), Some((p.window, true)));
    assert!(p.list.layers.len() < whole, "and not drawn in the frame");
    assert_eq!(hw.asked, ["window"]);
}

#[test]
fn nothing_goes_on_a_plane_while_sharing_or_without_the_plane() {
    for (planes, window_plane) in [(false, true), (true, false)] {
        let mut d = desk();
        let w = open(&mut d, 7, json!([]));
        hold_title(&mut d, w);
        let (mut hw, whole) = (Fake::new(), all(&mut d));
        hw.window_plane = window_plane;
        let p = plan(&mut d, &mut hw, planes);
        assert!(p.window.is_none() && p.lifted.is_none(), "planes {planes}, a window plane {window_plane}");
        assert_eq!(p.list.layers.len(), whole);
        assert_eq!(hw.asked, Vec::<&str>::new());
    }
}

#[test]
fn a_window_the_plane_cant_show_is_put_back_in_the_frame() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    hold_title(&mut d, w);
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    hw.window_fits = false;
    let p = plan(&mut d, &mut hw, true);
    assert!(p.window.is_none());
    assert_eq!(p.list.layers.len(), whole, "drawn where it was");
    d.relayout();
    assert_eq!(p.list, d.draw_list(), "and as it was");
}

#[test]
fn a_scrolled_view_goes_on_the_canvas_plane_and_stays_in_the_frame_under_it() {
    let mut d = desk();
    let (_, view) = big_window(&mut d, tiles(60));
    wheel(&mut d, 40.0);
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    let p = plan(&mut d, &mut hw, true);
    assert!(p.canvas.is_some(), "on the plane");
    assert_eq!(p.cover, p.canvas, "which covers where it shows");
    assert_eq!(p.scrolling.as_ref().map(|l| l.node), Some(view));
    assert_eq!(p.list.layers.len(), whole, "it stays in the list: the plane covers it");
    assert_eq!(hw.asked, ["scroll"]);
}

#[test]
fn a_scrolled_view_whose_picture_isnt_ready_is_drawn_in_the_frame() {
    let mut d = desk();
    big_window(&mut d, tiles(60));
    wheel(&mut d, 40.0);
    let mut hw = Fake::new();
    hw.canvas_ready = false;
    let p = plan(&mut d, &mut hw, true);
    assert!(p.canvas.is_none() && p.cover.is_none());
    // A big canvas isn't tried in its place: there is none.
    assert_eq!(hw.asked, ["scroll", "canvas"][..1]);
}

#[test]
fn a_big_canvas_goes_on_the_canvas_plane_and_out_of_the_frame() {
    let mut d = desk();
    big_canvas(&mut d);
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    let p = plan(&mut d, &mut hw, true);
    assert!(p.canvas.is_some(), "on the plane");
    assert!(p.cover.is_none() && p.scrolling.is_none(), "not as a scroll view");
    d.relayout();
    assert_ne!(p.list, d.draw_list(), "and out of the frame, where a ring stands in for it");
    assert_eq!(hw.asked, ["canvas"]);
    // One the plane can't show is put back.
    let mut hw = Fake::new();
    hw.canvas_ready = false;
    let p = plan(&mut d, &mut hw, true);
    assert!(p.canvas.is_none());
    assert_eq!(p.list.layers.len(), whole);
    assert_eq!(p.list, d.draw_list(), "as it was");
}

/// The combination that broke before: a canvas while its window is dragged. The
/// canvas stays on its plane, which moves with the window, and the window (its
/// canvas a hole in it) is drawn in the frame: the window plane isn't asked.
#[test]
fn dragging_a_canvass_window_keeps_the_canvas_on_its_plane_and_the_window_in_the_frame() {
    let mut d = desk();
    let (w, ..) = big_canvas(&mut d);
    hold_title(&mut d, w);
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, true);
    assert_eq!((p.window.is_some(), p.canvas.is_some(), hw.asked.clone()), (false, true, vec!["canvas"]));
}

/// A scroll beside a drag: the scrolled view keeps the canvas plane while another
/// window is dragged on the window plane.
#[test]
fn a_scrolled_view_keeps_its_plane_while_another_window_is_dragged() {
    let mut d = desk();
    big_window(&mut d, tiles(60));
    wheel(&mut d, 40.0);
    let other = open(&mut d, 20, json!([]));
    let frame = d.apps.frame_of(other).unwrap();
    place(&mut d, frame, 960.0, 420.0, 300.0);
    hold_title(&mut d, other);
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, true);
    assert_eq!(
        (p.window.is_some(), p.canvas.is_some(), hw.asked.clone()),
        (true, true, vec!["window", "scroll"])
    );
}
