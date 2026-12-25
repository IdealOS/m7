//! Full screen: an app's window with nothing round it, over the whole screen.
//!
//! An app asks (`full_screen`), for a window the user is using: the one on top, just
//! after a key or press meant for it. The desktop has the rest. The window's frame goes
//! where its title bar and edges are off the screen, and the top bar is hidden. A
//! note says how to leave.
//!
//! It lasts while the window is on top and no prompt is up: whatever else comes to
//! the front (another window, the assistant), and the window closing or its app dying,
//! ends it ([`Desktop::check_full_screen`]). So does Escape, always: the app doesn't
//! hear it, and can't ask again until the user does something else.
//!
//! The pointer hides after [`REST`] without moving, and the app hears that and when
//! it's back, to have its controls come and go with it.

use protocol::scene::{FullScreenParams, WindowEvent};

use super::*;

/// How soon after the user's key or press an app may ask.
const GRACE: Duration = Duration::from_secs(3);
/// How long the pointer lies still before it hides.
pub(super) const REST: Duration = Duration::from_secs(3);
/// How long the note shows.
const NOTE: Duration = Duration::from_secs(3);
const HOW_TO_LEAVE: &str = "Press Esc to leave full screen";

/// The window that fills the screen.
pub(super) struct FullScreen {
    window: u64,
    frame: NodeId,
    /// When the pointer last did anything, and whether it has hidden since.
    moved: Instant,
    hidden: bool,
    /// The pointer hid in the last tick: the backend is to look at its shape.
    just_hid: bool,
}

impl Desktop {
    /// Whether an app's window fills the screen.
    pub fn is_full_screen(&self) -> bool {
        self.full_screen.is_some()
    }

    /// Whether the pointer is hidden, lying still over a full screen.
    pub(super) fn pointer_resting(&self) -> bool {
        self.full_screen.as_ref().is_some_and(|f| f.hidden)
    }

    /// `full_screen`: whether the window then fills the screen.
    pub(super) fn ask_full_screen(&mut self, from: &Sender, p: FullScreenParams) -> Result<bool, String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        let is = self.full_screen.as_ref().is_some_and(|f| f.window == p.window);
        if is == p.on {
            return Ok(is);
        }
        if !p.on {
            self.leave_full_screen();
            return Ok(false);
        }
        let Some(frame) = self.apps.frame_of(p.window) else { return Ok(false) };
        let asked = self.asked_of.is_some_and(|(of, at)| of == frame && at.elapsed() < GRACE);
        if !asked
            || self.top_window() != Some(frame)
            || self.apps.is_floating(frame)
            || !self.prompts.is_empty()
            || self.scene.is_held(frame)
        {
            return Ok(false);
        }
        self.enter_full_screen(p.window, frame);
        Ok(true)
    }

    fn enter_full_screen(&mut self, window: u64, frame: NodeId) {
        log::info!("wm: window {frame} fills the screen");
        self.full_screen =
            Some(FullScreen { window, frame, moved: Instant::now(), hidden: false, just_hid: false });
        self.tell(window, WindowEvent::FullScreen { on: true });
        self.set(TOP_BAR, json!({"hidden": true}));
        let screen = self.seat.bounds();
        self.zoom_to(window, |apps, scene| apps.fill_screen(scene, window, screen));
        self.show_note(HOW_TO_LEAVE);
        self.switcher_until = Some(Instant::now() + NOTE);
    }

    /// Put the window that fills the screen back where it was. Whether one did.
    pub(super) fn leave_full_screen(&mut self) -> bool {
        let Some(f) = self.full_screen.take() else { return false };
        // It takes another key or press to get back.
        self.asked_of = None;
        self.set(TOP_BAR, json!({"hidden": false}));
        if self.apps.frame_of(f.window).is_none() {
            return true;
        }
        log::info!("wm: window {} no longer fills the screen", f.frame);
        self.tell(f.window, WindowEvent::FullScreen { on: false });
        if wm::is_window(&self.scene, f.frame) {
            self.zoom_to(f.window, |apps, scene| apps.unfill_screen(scene, f.window));
        } else {
            // Minimized, or on another workspace: nothing to see.
            let reply = self.apps.unfill_screen(&mut self.scene, f.window);
            self.send(reply);
        }
        true
    }

    /// Leave full screen if anything else has come to the front, or the window went.
    pub(super) fn check_full_screen(&mut self) {
        let Some(f) = &self.full_screen else { return };
        let holds = self.apps.frame_of(f.window).is_some_and(|w| self.top_window() == Some(w))
            && self.prompts.is_empty();
        if !holds {
            self.leave_full_screen();
        }
    }

    /// Escape in full screen: leave it. Not while it has something of the user's to put
    /// away first: a menu, the shortcut sheet, or what's being dragged.
    pub(super) fn escape_full_screen(&mut self, key: Key) -> bool {
        key == Key::Escape
            && self.menu.is_none()
            && self.drag.is_none()
            && self.scene.node(shortcuts::SHORTCUTS).is_none()
            && self.leave_full_screen()
    }

    /// The user did something, with the keyboard or the pointer: what it was meant for
    /// may ask for full screen, and a hidden pointer is back.
    pub(super) fn note_asked(&mut self, input: &Input) {
        match input {
            Input::Key { .. } => self.asked_of = self.top_window().map(|w| (w, Instant::now())),
            Input::Button { pressed: true } => {
                let (x, y) = self.seat.cursor();
                self.asked_of = self.wm.window_at(&self.scene, x, y).map(|w| (w, Instant::now()));
            }
            _ => {}
        }
        let pointer = matches!(
            input,
            Input::Motion { .. }
                | Input::MotionTo { .. }
                | Input::Button { .. }
                | Input::Secondary { .. }
                | Input::Scroll { .. }
        );
        let Some(f) = self.full_screen.as_mut().filter(|_| pointer) else { return };
        f.moved = Instant::now();
        if std::mem::take(&mut f.hidden) {
            let window = f.window;
            self.tell(window, WindowEvent::Pointer { shown: true });
        }
    }

    /// Hide a pointer that has lain still for long enough.
    pub(super) fn rest_pointer(&mut self, now: Instant) {
        let busy = self.menu.is_some() || self.drag.is_some();
        let Some(f) = &mut self.full_screen else { return };
        f.just_hid = false;
        if f.hidden {
            return;
        }
        if busy {
            f.moved = now;
        } else if now.saturating_duration_since(f.moved) >= REST {
            (f.hidden, f.just_hid) = (true, true);
            let window = f.window;
            self.tell(window, WindowEvent::Pointer { shown: false });
        }
    }

    /// When [`Desktop::rest_pointer`] next has something to do.
    pub(super) fn pointer_rests_at(&self, now: Instant) -> Option<Instant> {
        let f = self.full_screen.as_ref()?;
        if f.hidden { f.just_hid.then_some(now) } else { Some(f.moved + REST) }
    }

    fn tell(&mut self, window: u64, event: WindowEvent) {
        let reply = self.apps.request_of(window).map(|request| Reply { request, event });
        self.send(reply);
    }
}
