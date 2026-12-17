//! Closing windows and quitting apps: the app is asked first, and has
//! [`Desktop::close_grace`] to say what it's doing about it. One that says nothing
//! (it's hung, say) has its window closed, and is ended if that was its last.

use super::*;
use protocol::scene::{AnswerCloseParams, CloseAnswer};

/// A window whose app was asked to close it and hasn't answered.
pub(super) struct Closing {
    until: Instant,
    /// The whole app was asked to quit.
    quit: bool,
}

impl Desktop {
    /// Close the top window, or put it away if it's a floating one. False if
    /// there's none.
    pub(super) fn close_top(&mut self) -> bool {
        let Some(frame) = self.top_window() else { return false };
        if self.apps.is_floating(frame) {
            self.hide_floating(frame);
            return true;
        }
        let Some(window) = self.apps.window_of(frame) else { return false };
        self.ask_to_close(window, false);
        true
    }

    /// Quit the top window's app: every window it has is asked to close, and an
    /// app ends once it has none.
    pub(super) fn quit_top(&mut self) -> bool {
        let Some(frame) = self.top_window() else { return false };
        if self.apps.is_floating(frame) {
            self.hide_floating(frame);
            return true;
        }
        let Some(window) = self.apps.window_of(frame) else { return false };
        for w in self.apps.windows_with(window) {
            self.ask_to_close(w, true);
        }
        true
    }

    /// Ask window `window`'s app to close it. Asked again before it has answered,
    /// it has no longer than it had.
    pub(super) fn ask_to_close(&mut self, window: u64, quit: bool) {
        if let Some(c) = self.closing.get_mut(&window) {
            if c.quit || !quit {
                return;
            }
            c.quit = true;
        } else {
            self.closing.insert(window, Closing { until: Instant::now() + self.close_grace, quit });
        }
        let reply = self.apps.close_event(window, quit);
        self.send(reply);
    }

    /// An app's answer: it's seeing to it (or won't), so its time no longer runs out.
    /// What it asks the user about, the user has to see.
    pub(super) fn close_answered(&mut self, from: &Sender, p: AnswerCloseParams) -> Result<(), String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        if self.closing.remove(&p.window).is_some()
            && p.answer == CloseAnswer::Holding
            && let Some(frame) = self.apps.frame_of(p.window)
            && self.top_window() != Some(frame)
        {
            self.bring_forward(frame);
        }
        Ok(())
    }

    /// Close the windows whose apps ran out of time at `now`.
    pub(super) fn close_overdue(&mut self, now: Instant) {
        let due: Vec<u64> = self.closing.iter().filter(|(_, c)| now >= c.until).map(|(w, _)| *w).collect();
        for window in due {
            self.closing.remove(&window);
            let Some(request) = self.apps.request_of(window) else { continue };
            let app = self.apps.session_app(window);
            log::warn!(
                "apps: {} didn't answer, so window {window} is closed",
                app.as_deref().unwrap_or("an app")
            );
            self.outbox.push(Out::Respond { id: request, result: Ok(Value::Null) });
            self.window_ended(request);
            if let Some(app) = app
                && self.apps.frame_of_app(&app).is_none()
            {
                log::warn!("apps: {app} has no window left, so it's ended");
                self.request(
                    None,
                    protocol::session::SERVICE,
                    protocol::session::method::STOP,
                    json!({"app": app}),
                );
            }
        }
    }

    /// When [`Desktop::close_overdue`] next has something to do.
    pub(super) fn next_overdue(&self) -> Option<Instant> {
        self.closing.values().map(|c| c.until).min()
    }

    /// App request `request` ended, and with it the window it opened, if any.
    pub(super) fn window_ended(&mut self, request: u64) {
        // A window shown leaves a ghost that fades and shrinks away, its
        // app gone or not (it crashed, or was killed).
        let frame = self.apps.frame_of_request(request);
        let ghost = frame.is_some_and(|f| wm::is_window(&self.scene, f) && self.scene.ghost(f));
        if !self.apps.close_request(&mut self.scene, request) {
            return;
        }
        log::info!("apps: closed a window (request {request} ended)");
        if let Some(f) = frame {
            self.revealing.remove(&f);
            self.spill_snow_cap(f);
            if ghost {
                let a = crate::winanim::close(self.scene.reduce_motion());
                self.scene.animate_window(f, a);
            }
        }
        let apps = &self.apps;
        self.closing.retain(|w, _| apps.frame_of(*w).is_some());
        self.forget_gone();
        self.inspect_chosen();
        self.mark_active();
    }
}
