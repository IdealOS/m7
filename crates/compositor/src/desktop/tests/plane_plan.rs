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
    /// Whether the video plane can show a video placed as asked.
    video_fits: bool,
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
            video_fits: true,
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
        self.asked.push("video");
        self.video_fits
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

/// What a list draws, layer by layer: whose it is, and how many quads, texts,
/// images and paths. (Two lists made a moment apart aren't equal item for item.)
fn shape(list: &crate::scene::DrawList) -> Vec<((NodeId, u32), [usize; 4])> {
    list.layers
        .iter()
        .map(|l| (l.key, [l.quads.len(), l.texts.len(), l.images.len(), l.paths.len()]))
        .collect()
}

/// What the frame draws when nothing is on a plane.
fn all(d: &mut Desktop) -> Vec<((NodeId, u32), [usize; 4])> {
    d.relayout();
    shape(&d.draw_list())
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
    assert_eq!(shape(&p.list), whole, "the frame draws everything");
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
    assert!(p.list.layers.len() < whole.len(), "and not drawn in the frame");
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
        assert_eq!(shape(&p.list), whole);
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
    assert_eq!(shape(&p.list), whole, "drawn where it was, as it was");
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
    assert_eq!(shape(&p.list), whole, "it stays in the list: the plane covers it");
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
    assert_ne!(shape(&p.list), whole, "and out of the frame, where a ring stands in for it");
    assert_eq!(hw.asked, ["canvas"]);
    // One the plane can't show is put back.
    let mut hw = Fake::new();
    hw.canvas_ready = false;
    let p = plan(&mut d, &mut hw, true);
    assert!(p.canvas.is_none());
    assert_eq!(shape(&p.list), whole, "as it was");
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

/// A 600 by 400 window showing a video: a surface with a dma-buf frame (a plain
/// file stands in). Returns the window.
fn video_window(d: &mut Desktop) -> u64 {
    use std::io::Write;
    d.set_dmabuf_import(true);
    let out =
        d.call(request(40, "open_window", json!({"title": "Video", "width": 600, "height": 400}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = d.call(request(41, "commit", json!({"window": window, "ops": ops}), false));
    let node = out
        .iter()
        .find_map(|o| match o {
            Out::AttachSurface { node, .. } => Some(*node),
            _ => None,
        })
        .expect("attaches");
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    let file = || -> std::os::fd::OwnedFd {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plane-plan-{}-{n}", std::process::id()));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        f.write_all(&[0; 64 * 48]).unwrap();
        f.into()
    };
    let layout =
        json!({"fourcc": protocol::surface::DRM_FORMAT_NV12, "modifier": 0, "chroma_offset": 64 * 32});
    let part =
        json!({"part": "buffers", "width": 64, "height": 32, "stride": 64, "count": 1, "dmabuf": layout});
    d.call(Call::SurfacePart { node, part, fds: vec![file()] });
    d.call(Call::SurfacePart { node, part: json!({"part": "frame", "buffer": 0, "seq": 1}), fds: vec![] });
    window
}

#[test]
fn a_video_nothing_covers_goes_on_the_video_plane_and_out_of_the_frame() {
    let mut d = desk();
    video_window(&mut d);
    let (mut hw, whole) = (Fake::new(), all(&mut d));
    let p = plan(&mut d, &mut hw, true);
    assert!(p.video.is_some(), "on its plane");
    assert_eq!(hw.asked, ["video"]);
    let images = |s: &[((NodeId, u32), [usize; 4])]| s.iter().map(|(_, n)| n[2]).sum::<usize>();
    assert_eq!(images(&shape(&p.list)) + 1, images(&whole), "and not drawn in the frame");
    // One the plane can't show is drawn, and so is every video while sharing,
    // which isn't even asked about.
    let mut hw = Fake::new();
    hw.video_fits = false;
    let p = plan(&mut d, &mut hw, true);
    assert!(p.video.is_none());
    assert_eq!((shape(&p.list) == whole, hw.asked.clone()), (true, vec!["video"]));
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, false);
    assert_eq!((p.video.is_some(), hw.asked.clone()), (false, vec![]));
}

/// With a video on its plane, no window goes on the window plane: not the
/// video's own (the video is in it), nor another beside it.
#[test]
fn a_video_on_its_plane_keeps_dragged_windows_in_the_frame() {
    let mut d = desk();
    let v = video_window(&mut d);
    hold_title(&mut d, v);
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, true);
    assert_eq!((p.video.is_some(), p.window.is_some(), hw.asked.clone()), (true, false, vec!["video"]));
    d.input(Input::Button { pressed: false });
    let other = open(&mut d, 20, json!([]));
    let frame = d.apps.frame_of(other).unwrap();
    place(&mut d, frame, 800.0, 440.0, 300.0);
    hold_title(&mut d, other);
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, true);
    assert_eq!((p.video.is_some(), p.window.is_some(), hw.asked.clone()), (true, false, vec!["video"]));
    // If the video plane can't show the video, the dragged window takes its plane.
    let mut hw = Fake::new();
    hw.video_fits = false;
    let p = plan(&mut d, &mut hw, true);
    assert_eq!(
        (p.video.is_some(), p.window.is_some(), hw.asked.clone()),
        (false, true, vec!["video", "window"])
    );
}

/// The combination that broke before: a video under a dragged window. The video
/// is covered, so it's drawn in the frame (the plane isn't asked), and the
/// dragged window takes the window plane over it.
#[test]
fn a_video_under_a_dragged_window_is_drawn_and_the_window_takes_its_plane() {
    let mut d = desk();
    let v = video_window(&mut d);
    let other = open(&mut d, 20, json!([]));
    let (under, over) = (d.apps.frame_of(v).unwrap(), d.apps.frame_of(other).unwrap());
    d.relayout();
    let r = d.scene.screen_rects()[&under].0;
    place(&mut d, over, r.x + 100.0, r.y + 100.0, 300.0);
    hold_title(&mut d, other);
    let mut hw = Fake::new();
    let p = plan(&mut d, &mut hw, true);
    assert_eq!((p.video.is_some(), p.window.is_some(), hw.asked.clone()), (false, true, vec!["window"]));
}

/// `window`, placed at `x`, `y`, midway through opening.
fn opening(d: &mut Desktop, window: u64, (x, y): (f32, f32)) {
    let frame = d.apps.frame_of(window).unwrap();
    place(d, frame, x, y, 300.0);
    d.scene.animate_window(frame, crate::winanim::open(false));
    let t0 = Instant::now();
    d.tick(t0 + Duration::from_secs(2));
    d.tick(t0 + Duration::from_secs(2) + Duration::from_millis(40));
    assert!(d.scene.windows_animating());
}

/// The combination that broke before: a scroll beside an animation. A window
/// opening goes on the window plane and the scrolled view keeps the canvas
/// plane, whether the window opens beside the view or over it (lifted out of the
/// frame, it no longer covers the view there: its plane is over the view's).
#[test]
fn a_scrolled_view_keeps_its_plane_while_a_window_opens_beside_or_over_it() {
    for over in [false, true] {
        let mut d = desk();
        let (w, _) = big_window(&mut d, tiles(60));
        wheel(&mut d, 40.0);
        let under = d.apps.frame_of(w).unwrap();
        d.relayout();
        let r = d.scene.screen_rects()[&under].0;
        let other = open(&mut d, 20, json!([]));
        opening(&mut d, other, if over { (r.x + 100.0, r.y + 100.0) } else { (960.0, 420.0) });
        let mut hw = Fake::new();
        let p = plan(&mut d, &mut hw, true);
        let got = (p.window.is_some(), p.canvas.is_some(), hw.asked.clone());
        assert_eq!(got, (true, true, vec!["window", "scroll"]), "over the view: {over}");
    }
}
