//! Windows coming back after a restart.
//!
//! session keeps the windows that were open (see `protocol::session`): the desktop
//! tells it where they are as they change ([`Desktop::report_windows`]), and a
//! desktop that has just started gets the last report back ([`Desktop::bring_back`])
//! while session starts their apps again. As one of those apps opens its window,
//! the window takes the size, place, workspace and state it had, and its turn in
//! the stack.
//!
//! An app's windows are told apart only by the order they open in. An app that
//! opens fewer than it had leaves places over: they're forgotten once one of its
//! windows closes, or after [`WAIT`], so quitting it doesn't bring it back.

use super::*;
use protocol::scene::{KeepWindowParams, MAX_KEPT};
use protocol::session::{self, WindowLayout, WindowPlace};

/// Least time between reports, and how long after a change one is sent.
const REPORT_EVERY: Duration = Duration::from_secs(1);

/// How long places wait for their windows. Long, because on a device's first start
/// after an update the apps are installed (and the database may be indexed) first.
const WAIT: Duration = Duration::from_secs(600);

/// How much of a window's title bar stays on a screen smaller than the one it was on.
const REACHABLE: f32 = 80.0;

#[derive(Default)]
pub(super) struct Returning {
    /// session has said what was open: until then, reporting would overwrite it.
    asked: bool,
    /// Places whose windows haven't opened yet, with their turn in the stack.
    waiting: Vec<(usize, WindowPlace)>,
    until: Option<Instant>,
    /// How many windows each app has opened, while places wait.
    opened: HashMap<String, u32>,
    /// The turns in the stack of the windows put back, by frame.
    turns: HashMap<NodeId, usize>,
    reported: Option<WindowLayout>,
    looked: Option<Instant>,
    due: Option<Instant>,
}

impl Returning {
    /// When [`Desktop::report_windows`] next has something to do.
    pub fn next_report(&self) -> Option<Instant> {
        self.due
    }

    /// One of app `app`'s windows closed: the places it left over are forgotten.
    pub fn closed(&mut self, app: &str) {
        if self.opened.contains_key(app) {
            self.waiting.retain(|(_, p)| p.app != app);
        }
    }

    fn forget(&mut self) {
        self.waiting.clear();
        self.opened.clear();
        self.turns.clear();
        self.until = None;
    }
}

impl Desktop {
    /// session's answer: these windows were open, and their apps are on their way.
    pub(super) fn bring_back(&mut self, layout: WindowLayout) {
        self.returning.asked = true;
        if layout.windows.is_empty() {
            return;
        }
        log::info!("wm: {} windows from before the restart to put back", layout.windows.len());
        self.returning.until = Some(Instant::now() + WAIT);
        self.returning.waiting = layout.windows.into_iter().enumerate().collect();
        if self.apps.is_empty() {
            self.switch_workspace(layout.workspace);
        }
    }

    /// The place kept for the window `from` is opening with `p`, if one is; `p`
    /// then asks for the size it had.
    pub(super) fn returning_window(
        &mut self,
        from: &Sender,
        p: &mut OpenWindowParams,
    ) -> Option<(usize, WindowPlace)> {
        let Sender::App { app, .. } = from else { return None };
        if self.returning.waiting.is_empty() || p.floating || p.widget {
            return None;
        }
        let count = self.returning.opened.entry(app.clone()).or_default();
        let nth = *count;
        *count += 1;
        let at = self.returning.waiting.iter().position(|(_, w)| w.app == *app && w.nth == nth)?;
        let (turn, place) = self.returning.waiting.remove(at);
        (p.width, p.height) = (Some(place.width), Some(place.height));
        Some((turn, place))
    }

    /// Put window `window`, just opened, where it was before the restart.
    pub(super) fn put_back(&mut self, window: u64, (turn, place): (usize, WindowPlace)) {
        let Some(frame) = self.apps.frame_of(window) else { return };
        // Until its app says what it shows now: another restart may come first.
        self.apps.keep(window, place.state);
        // Its title bar stays within reach if the screen is smaller now.
        let (sw, sh) = self.seat.bounds();
        let width = self.scene.local_rect(frame).map_or(0.0, |r| r.w);
        let x = place.x.max(REACHABLE - width).min(sw - REACHABLE);
        let y = place.y.min(sh - wm::title_height(&self.scene, frame)).max(BAR_HEIGHT);
        self.set(frame, json!({"x": x, "y": y}));
        if place.maximized {
            let reply = self.apps.toggle_maximize(&mut self.scene, window);
            self.send(reply);
        }
        // Under the windows that were over it, and those opened since the restart.
        let above = self.scene.top_level().iter().copied().find(|&f| {
            f != frame
                && self.apps.window_of(f).is_some()
                && !wm::is_desktop_widget(&self.scene, f)
                && self.returning.turns.get(&f).is_none_or(|&t| t > turn)
        });
        if let Some(above) = above {
            self.scene.lower(frame, above);
        }
        self.returning.turns.insert(frame, turn);
        let elsewhere = place.workspace.clamp(1, WORKSPACES) != self.workspace;
        if place.minimized {
            // As it was: no ghost shrinking into the top bar.
            self.revealing.remove(&frame);
            self.scene.reveal(frame);
            self.wm.minimize(&mut self.scene, frame);
        }
        if elsewhere {
            self.set(frame, json!({"workspace": place.workspace.clamp(1, WORKSPACES), "hidden": true}));
        }
        if place.minimized {
            self.show_minimized();
            let reply = self.apps.visibility(window, false);
            self.send(reply);
        }
        self.restack();
        self.mark_active();
        log::info!("wm: put window {frame} of {} back at ({x}, {y})", place.app);
    }

    /// `keep_window`: what one of the asking app's windows is showing, kept with its
    /// place.
    pub(super) fn keep_window(&mut self, from: &Sender, p: KeepWindowParams) -> Result<(), String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        let fits = p.state.as_ref().is_none_or(|s| s.len() <= MAX_KEPT);
        self.apps.keep(p.window, p.state.filter(|_| fits));
        if fits { Ok(()) } else { Err(format!("a window keeps at most {MAX_KEPT} bytes")) }
    }

    /// Tell session where the windows are, if that changed: at most once every
    /// [`REPORT_EVERY`], and not in the middle of a drag.
    pub(super) fn report_windows(&mut self, now: Instant) {
        if !self.returning.asked {
            return;
        }
        if let Some(at) = self.returning.looked.map(|t| t + REPORT_EVERY).filter(|&t| now < t) {
            self.returning.due = Some(at);
            return;
        }
        self.returning.looked = Some(now);
        self.returning.due = None;
        if self.wm.is_dragging() || matches!(self.drag, Some(Drag::Resize { .. })) {
            self.returning.due = Some(now + REPORT_EVERY);
            return;
        }
        if self.returning.until.is_some_and(|t| now >= t) {
            self.returning.forget();
        }
        let layout = self.window_layout();
        if self.returning.reported.as_ref() != Some(&layout) {
            self.request(None, session::SERVICE, session::method::WINDOWS, json!(layout));
            self.returning.reported = Some(layout);
        }
    }

    /// The apps' windows now, and those still to come back.
    fn window_layout(&self) -> WindowLayout {
        // The places still waiting are at the bottom: their windows go there anyway.
        let mut windows: Vec<WindowPlace> = self.returning.waiting.iter().map(|(_, p)| p.clone()).collect();
        let mut open: Vec<(u64, WindowPlace)> = Vec::new();
        for &frame in self.scene.top_level() {
            let Some(window) = self.apps.window_of(frame) else { continue };
            if self.apps.is_floating(frame) || wm::is_desktop_widget(&self.scene, frame) {
                continue;
            }
            // A tool's window, or one of an app run by hand, isn't session's to start.
            let Some(app) = self.apps.session_app(window) else { continue };
            let Some((x, y, width, height)) = self.apps.unmaximized(&self.scene, window) else { continue };
            let place = WindowPlace {
                app,
                nth: 0,
                x,
                y,
                width,
                height,
                workspace: self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32,
                maximized: self.apps.is_maximized(window),
                minimized: self.wm.is_minimized(frame),
                state: self.apps.kept(window),
            };
            open.push((window, place));
        }
        // Window ids count up, so they give the order an app opened its windows in.
        let ids: Vec<(u64, String)> = open.iter().map(|(w, p)| (*w, p.app.clone())).collect();
        for (window, mut place) in open {
            place.nth = ids.iter().filter(|(w, app)| *w < window && *app == place.app).count() as u32;
            windows.push(place);
        }
        WindowLayout { workspace: self.workspace, windows }
    }
}
