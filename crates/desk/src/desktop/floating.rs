//! Floating windows and the launch key.
//!
//! A floating window (`OpenWindowParams::floating`) has no title bar and lives
//! hidden until it's shown: the assistant's is shown by the launch key
//! (Command-Space, or Ctrl-Alt-Space where the host keeps Command-Space, as a
//! Mac does for Spotlight), centred near the top with its first text field
//! focused. Escape, the launch key again, or a press anywhere else hides it.
//!
//! Hidden, it's minimized as far as the window manager goes (out of hit testing
//! and the focus order) but has no entry in the top bar and isn't visited by
//! the window switcher, and showing or hiding it doesn't animate: it has to be
//! there the moment the key is pressed. The app keeps running, so showing it
//! costs no start-up; only the first press, before the app is running, launches
//! it.

use super::*;
use protocol::scene::ASSISTANT_APP;

impl Desktop {
    /// The launch key: show the assistant, or hide it if it's shown. Launches it
    /// first if it isn't running.
    pub(super) fn launch_key(&mut self) {
        match self.apps.floating_frame_of_app(ASSISTANT_APP) {
            Some(frame) if self.wm.is_minimized(frame) => self.show_floating(frame),
            Some(frame) => self.hide_floating(frame),
            None => {
                self.summon_pending = true;
                self.request(None, "session", "launch", json!({"app": ASSISTANT_APP}));
            }
        }
    }

    /// Floating window `frame` has just opened: shown if the launch key asked
    /// for it, hidden otherwise (an app that started on its own).
    pub(super) fn floating_opened(&mut self, frame: NodeId) {
        let ours = self.apps.floating_frame_of_app(ASSISTANT_APP) == Some(frame);
        if ours && std::mem::take(&mut self.summon_pending) {
            self.place_floating(frame);
            log::info!("assistant: shown as it opened");
        } else {
            self.hide_floating(frame);
        }
    }

    /// Show hidden floating window `frame` on this workspace, raised, centred
    /// near the top, with its first text field focused.
    pub(super) fn show_floating(&mut self, frame: NodeId) {
        if !self.wm.is_minimized(frame) {
            return;
        }
        let ws = self.workspace;
        self.set(frame, json!({"workspace": ws}));
        self.place_floating(frame);
        self.wm.restore(&mut self.scene, frame);
        self.close_menu();
        self.restack();
        self.focus_first_field(frame);
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, true);
            self.send(reply);
        }
    }

    /// Hide floating window `frame`, giving the focus back.
    pub(super) fn hide_floating(&mut self, frame: NodeId) {
        // One hidden before its first frame came is shown at once when it's next
        // asked for, without the opening animation.
        if self.scene.is_held(frame) {
            self.revealing.remove(&frame);
            self.scene.reveal(frame);
        }
        if !self.wm.minimize(&mut self.scene, frame) {
            return;
        }
        if self.focus.is_some_and(|f| self.scene.is_within(f, frame)) {
            self.set_focus(None);
        }
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, false);
            self.send(reply);
        }
    }

    /// Hide the floating window shown, if there is one and (`x`, `y`) isn't on it.
    pub(super) fn hide_floating_unless_at(&mut self, x: f32, y: f32) {
        let Some(frame) = self.shown_floating() else { return };
        if !self.scene.local_rect(frame).is_some_and(|r| r.contains(x, y)) {
            self.hide_floating(frame);
        }
    }

    /// The assistant's floating window, if it's shown.
    pub(super) fn shown_floating(&self) -> Option<NodeId> {
        self.apps.floating_frame_of_app(ASSISTANT_APP).filter(|&f| !self.wm.is_minimized(f))
    }

    /// Show window `frame` above the others, restored if it was minimized, on
    /// the workspace it's in.
    pub(super) fn bring_forward(&mut self, frame: NodeId) {
        if self.wm.is_minimized(frame) {
            return self.restore(frame);
        }
        let ws = self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
        if ws != self.workspace {
            self.switch_workspace(ws);
        }
        self.scene.raise(frame);
        self.restack();
        self.mark_active();
    }

    /// `activate`, from the assistant: bring app `app`'s topmost window forward,
    /// or launch the app if it has none; then hide the assistant.
    pub(super) fn activate(&mut self, app: &str) {
        match self.apps.frame_of_app(app).filter(|&f| !self.apps.is_floating(f)) {
            Some(frame) => self.bring_forward(frame),
            None => self.request(None, "session", "launch", json!({"app": app})),
        }
        if let Some(frame) = self.shown_floating() {
            self.hide_floating(frame);
        }
    }

    /// Show every hidden floating window, as the launch key would: for tools
    /// that picture an app on its own (app-shot), where the app isn't the
    /// assistant to the broker.
    pub fn show_floating_windows(&mut self) {
        for frame in self.apps.floating_frames() {
            self.show_floating(frame);
        }
    }

    fn place_floating(&mut self, frame: NodeId) {
        if let Some((x, y)) = self.apps.floating_spot(frame, self.seat.bounds()) {
            self.set(frame, json!({"x": x, "y": y}));
        }
    }

    /// Focus the first text field in floating window `frame`, if it has one yet.
    pub(super) fn focus_first_field(&mut self, frame: NodeId) {
        let field = self.focusable(frame).into_iter().find(|&n| self.kind(n) == Some(NodeKind::TextField));
        if field.is_some() {
            self.set_focus(field);
        }
    }
}
